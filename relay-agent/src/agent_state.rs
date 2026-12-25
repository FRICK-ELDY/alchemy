use anyhow::{anyhow, Context, Result};
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::capacity::{AllocationCapacity, CapacityAcquire, CapacityError, CapacitySnapshot};
use crate::throughput::{SubjectThroughput, ThroughputError};

pub const ISSUER: &str = "alchemy-world";
pub const AUDIENCE: &str = "alchemy-relay";
pub const CERT_TTL_SECS: u64 = 300;
pub const JWKS_SOFT_TTL: Duration = Duration::from_secs(60);
pub const JWKS_HARD_TTL: Duration = Duration::from_secs(600);
pub const MAX_BODY_BYTES: usize = 16 * 1024;
pub const MAX_HEADER_BYTES: usize = 8 * 1024;
pub const MAX_IN_FLIGHT: usize = 8;
/// Cap on concurrent accepted connections (all methods; mitigates slowloris thread growth).
pub const MAX_CONNECTIONS: usize = 32;
pub const UNKNOWN_KID_COOLDOWN: Duration = Duration::from_secs(5);
pub const MAX_UNKNOWN_KID_ENTRIES: usize = 256;
pub const JTI_DEDUP_TTL: Duration = Duration::from_secs(300);
pub const CN_HOST: &str = "alchemy-host";
pub const CN_GUEST: &str = "alchemy-guest";

#[derive(Debug, Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Debug, Deserialize)]
struct Jwk {
    kid: Option<String>,
    kty: String,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AllocClaims {
    #[allow(dead_code)]
    pub sub: String,
    pub room_id: String,
    pub role: String,
    pub wire_cap: String,
    pub relay_id: String,
    pub jti: String,
    /// Room Token `jti` for cross-service log correlation (x007a).
    pub room_jti: String,
    #[allow(dead_code)]
    pub exp: i64,
}

#[derive(Debug, Serialize)]
pub struct AllocateResponse {
    pub role: String,
    pub room_id: String,
    pub wire_cap: String,
    pub cert_pem: String,
    pub ca_pem: String,
    pub expires_in: u64,
    pub cn: String,
}

pub(crate) struct KeyCache {
    pub(crate) keys: HashMap<String, DecodingKey>,
    pub(crate) fetched_at: Instant,
}

/// Short-lived jti set (FIFO eviction by insert time).
pub struct JtiDedupe {
    entries: VecDeque<(String, Instant)>,
}

impl JtiDedupe {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }

    fn purge(&mut self, now: Instant) {
        while let Some((_, at)) = self.entries.front() {
            if now.duration_since(*at) > JTI_DEDUP_TTL {
                self.entries.pop_front();
            } else {
                break;
            }
        }
    }

    /// Returns true if `jti` is new and recorded; false if already seen.
    pub fn try_insert(&mut self, jti: &str, now: Instant) -> bool {
        self.purge(now);
        if self.entries.iter().any(|(j, _)| j == jti) {
            return false;
        }
        self.entries.push_back((jti.to_string(), now));
        true
    }

    /// True if `jti` is currently reserved (after purge).
    pub fn contains(&mut self, jti: &str, now: Instant) -> bool {
        self.purge(now);
        self.entries.iter().any(|(j, _)| j == jti)
    }

    pub fn remove(&mut self, jti: &str) {
        self.entries.retain(|(j, _)| j != jti);
    }
}

impl Default for JtiDedupe {
    fn default() -> Self {
        Self::new()
    }
}

pub struct AgentState {
    pub jwks_url: String,
    pub relay_id: String,
    /// Configured Gateway URI; WT ticket `aud` must match after normalize (x0157).
    pub wt_endpoint: String,
    pub client_ca_cert: PathBuf,
    pub client_ca_key: PathBuf,
    pub work_dir: PathBuf,
    pub(crate) cache: RwLock<KeyCache>,
    pub openssl: PathBuf,
    pub(crate) cert_issue_lock: Mutex<()>,
    /// Arc so [`CounterGuard`] can outlive borrows into `thread::spawn`.
    pub(crate) in_flight: Arc<Mutex<usize>>,
    pub(crate) connections: Arc<Mutex<usize>>,
    pub(crate) jti_seen: Mutex<JtiDedupe>,
    /// Per-kid cooldown after unknown kid (avoids process-wide allocate DoS).
    pub(crate) unknown_kid_until: Mutex<HashMap<String, Instant>>,
    /// Verified sub + peer IP short/long windows (x0088 / P1-5).
    pub(crate) throughput: Mutex<SubjectThroughput>,
    /// Site-wide concurrent active allocation capacity tracker (s-1118).
    pub(crate) capacity: Mutex<AllocationCapacity>,
}

pub(crate) struct CounterGuard {
    slot: Arc<Mutex<usize>>,
}

impl CounterGuard {
    pub(crate) fn try_acquire(slot: &Arc<Mutex<usize>>, max: usize) -> Option<Self> {
        let mut n = slot.lock().ok()?;
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(Self {
            slot: Arc::clone(slot),
        })
    }
}

impl Drop for CounterGuard {
    fn drop(&mut self) {
        if let Ok(mut n) = self.slot.lock() {
            *n = n.saturating_sub(1);
        }
    }
}

impl AgentState {
    pub fn refresh_jwks(&self) -> Result<()> {
        let body: Jwks = ureq_get_json(&self.jwks_url)?;
        let mut map = HashMap::new();
        for jwk in body.keys {
            if jwk.kty != "RSA" {
                continue;
            }
            let (Some(kid), Some(n), Some(e)) = (jwk.kid, jwk.n, jwk.e) else {
                continue;
            };
            let key =
                DecodingKey::from_rsa_components(&n, &e).map_err(|e| anyhow!("jwk decode: {e}"))?;
            map.insert(kid, key);
        }
        if map.is_empty() {
            return Err(anyhow!("JWKS had no RSA keys"));
        }
        let mut cache = self
            .cache
            .write()
            .map_err(|_| anyhow!("jwks lock poisoned"))?;
        cache.keys = map;
        cache.fetched_at = Instant::now();
        Ok(())
    }

    /// Install JWKS keys for tests (bypasses HTTP).
    pub fn install_jwks_for_test(&self, keys: HashMap<String, DecodingKey>, fetched_at: Instant) {
        // Poison: recover inner so tests can still inject keys (x00d3).
        let mut cache = self
            .cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.keys = keys;
        cache.fetched_at = fetched_at;
    }

    pub fn jwks_age(&self) -> Duration {
        match self.cache.read() {
            Ok(cache) => cache.fetched_at.elapsed(),
            // Fail closed: treat poisoned lock as hard-stale so refresh is attempted.
            Err(_) => JWKS_HARD_TTL,
        }
    }

    /// Resolve RS256 decoding key for `token` (soft/hard JWKS + unknown-kid cooldown).
    pub(crate) fn decoding_key_for_jwt(&self, token: &str) -> Result<DecodingKey> {
        {
            let cache = self
                .cache
                .read()
                .map_err(|_| anyhow!("jwks lock poisoned"))?;
            if cache.fetched_at.elapsed() > JWKS_SOFT_TTL {
                drop(cache);
                if let Err(e) = self.refresh_jwks() {
                    let age = self.jwks_age();
                    if age > JWKS_HARD_TTL {
                        return Err(anyhow!("JWKS hard stale ({age:?}): {e:#}"));
                    }
                    log::warn!("JWKS soft refresh failed (age={age:?}): {e:#}");
                }
            }
        }

        let header = decode_header(token).map_err(|e| anyhow!("jwt header: {e}"))?;
        let kid = header.kid.ok_or_else(|| anyhow!("missing kid"))?;

        {
            let mut map = self
                .unknown_kid_until
                .lock()
                .map_err(|_| anyhow!("kid cooldown lock poisoned"))?;
            let now = Instant::now();
            map.retain(|_, until| *until > now);
            if map.get(&kid).is_some_and(|until| *until > now) {
                return Err(anyhow!("unknown kid cooldown kid={kid}"));
            }
        }

        let key_present = {
            let cache = self
                .cache
                .read()
                .map_err(|_| anyhow!("jwks lock poisoned"))?;
            cache.keys.contains_key(&kid)
        };
        if !key_present {
            let _ = self.refresh_jwks();
            let still_missing = {
                let cache = self
                    .cache
                    .read()
                    .map_err(|_| anyhow!("jwks lock poisoned"))?;
                !cache.keys.contains_key(&kid)
            };
            if still_missing {
                let mut map = self
                    .unknown_kid_until
                    .lock()
                    .map_err(|_| anyhow!("kid cooldown lock poisoned"))?;
                let now = Instant::now();
                map.retain(|_, until| *until > now);
                // Cap: FIFO by earliest `until` (equal TTL ⇒ oldest insert). Evict then insert
                // so the same unknown kid still gets a cooldown window.
                if map.len() >= MAX_UNKNOWN_KID_ENTRIES && !map.contains_key(&kid) {
                    if let Some(evict) = map
                        .iter()
                        .min_by_key(|(_, until)| *until)
                        .map(|(k, _)| k.clone())
                    {
                        map.remove(&evict);
                        log::warn!(
                            "unknown-kid cooldown map full; evicted earliest entry kid={evict}"
                        );
                    }
                }
                map.insert(kid.clone(), now + UNKNOWN_KID_COOLDOWN);
                return Err(anyhow!("unknown kid={kid}"));
            }
        }

        // Hard TTL: refuse if cache is too old even after soft attempts.
        {
            let age = self.jwks_age();
            if age > JWKS_HARD_TTL {
                if let Err(e) = self.refresh_jwks() {
                    return Err(anyhow!("JWKS hard stale ({age:?}): {e:#}"));
                }
                if self.jwks_age() > JWKS_HARD_TTL {
                    return Err(anyhow!("JWKS hard stale after refresh"));
                }
            }
        }

        let cache = self
            .cache
            .read()
            .map_err(|_| anyhow!("jwks lock poisoned"))?;
        cache
            .keys
            .get(&kid)
            .cloned()
            .ok_or_else(|| anyhow!("unknown kid={kid}"))
    }

    pub fn verify_allocation(&self, token: &str) -> Result<AllocClaims> {
        let key = self.decoding_key_for_jwt(token)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[AUDIENCE]);
        let data = decode::<AllocClaims>(token, &key, &validation)
            .map_err(|e| anyhow!("allocation verify: {e}"))?;
        if data.claims.relay_id != self.relay_id {
            return Err(anyhow!(
                "relay_id mismatch: token={} expected={}",
                data.claims.relay_id,
                self.relay_id
            ));
        }
        if data.claims.role != "host" && data.claims.role != "guest" {
            return Err(anyhow!("invalid role"));
        }
        if data.claims.room_jti.is_empty() || data.claims.room_jti.contains('/') {
            return Err(anyhow!("room_jti missing or contains '/'"));
        }
        Ok(data.claims)
    }

    /// Reserve `jti` before openssl; call [`release_jti`] if issue fails so retries work.
    pub fn try_reserve_jti(&self, jti: &str) -> Result<()> {
        let mut guard = self
            .jti_seen
            .lock()
            .map_err(|_| anyhow!("jti lock poisoned"))?;
        if !guard.try_insert(jti, Instant::now()) {
            return Err(anyhow!("jti reused"));
        }
        Ok(())
    }

    /// Lease renew (x015d): re-sign **only** when `jti` was already reserved by a prior
    /// (non-renew) allocate on this agent.
    ///
    /// Refreshes the jti TTL so renewals past the initial 300s dedupe window still work
    /// while ticket `renewable_until` holds (claim check is separate). Unknown / already-
    /// purged jtis are rejected so `lease_renew` cannot mint a first cert after `exp`.
    pub fn allow_jti_lease_renew(&self, jti: &str) -> Result<()> {
        let mut guard = self
            .jti_seen
            .lock()
            .map_err(|_| anyhow!("jti lock poisoned"))?;
        let now = Instant::now();
        if !guard.contains(jti, now) {
            return Err(anyhow!("jti not previously allocated"));
        }
        guard.remove(jti);
        if !guard.try_insert(jti, now) {
            return Err(anyhow!("jti reused"));
        }
        Ok(())
    }

    pub fn release_jti(&self, jti: &str) {
        if let Ok(mut guard) = self.jti_seen.lock() {
            guard.remove(jti);
        }
    }

    /// Consume one allocate hit on verified `sub` + peer IP short/long windows (x0088).
    pub fn hit_throughput(&self, sub: &str, peer_ip: IpAddr) -> Result<(), ThroughputError> {
        let mut guard = self
            .throughput
            .lock()
            .map_err(|_| ThroughputError::LockPoisoned)?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        guard
            .hit(sub, peer_ip, now_ms)
            .map_err(|(axis, retry_after_secs)| ThroughputError::Limited {
                axis,
                retry_after_secs,
            })
    }

    /// Reserve a site-wide active allocation capacity slot for `jti` (s-1118).
    pub fn try_acquire_capacity(&self, jti: &str) -> Result<CapacityAcquire, CapacityError> {
        let mut guard = self
            .capacity
            .lock()
            .map_err(|_| CapacityError::LockPoisoned)?;
        guard.try_acquire(jti, Instant::now())
    }

    /// Renew an active allocation capacity slot in place without double-counting (s-1118).
    pub fn renew_capacity(&self, jti: &str) -> Result<CapacityAcquire, CapacityError> {
        let mut guard = self
            .capacity
            .lock()
            .map_err(|_| CapacityError::LockPoisoned)?;
        guard.renew(jti, Instant::now())
    }

    /// Release an active allocation capacity slot on rollback/error and return the updated count.
    pub fn release_capacity(&self, jti: &str) -> usize {
        match self.capacity.lock() {
            Ok(mut guard) => guard.release(jti, Instant::now()),
            Err(_) => 0,
        }
    }

    /// Roll back a failed renewal to its prior expiration (or remove if newly re-acquired).
    pub fn rollback_renew_capacity(
        &self,
        jti: &str,
        acquired_expires_at: Instant,
        prior_expires_at: Option<Instant>,
    ) -> usize {
        match self.capacity.lock() {
            Ok(mut guard) => {
                guard.rollback_renew(jti, acquired_expires_at, prior_expires_at, Instant::now())
            }
            Err(_) => 0,
        }
    }

    /// Return a current snapshot of active allocation capacity (purging expired leases).
    pub fn capacity_snapshot(&self) -> Result<CapacitySnapshot, CapacityError> {
        let mut guard = self
            .capacity
            .lock()
            .map_err(|_| CapacityError::LockPoisoned)?;
        Ok(guard.snapshot(Instant::now()))
    }
}

fn ureq_get_json<T: for<'de> Deserialize<'de>>(url: &str) -> Result<T> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(5))
        .build();
    match agent.get(url).call() {
        Ok(resp) => resp.into_json().context("parse JWKS JSON"),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("JWKS HTTP {code}: {body}"))
        }
        Err(err) => Err(err).context("JWKS GET (ureq)"),
    }
}
