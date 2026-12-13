//! Alchemy Relay Agent (x004e / x0068 / x007a / x0088 / x0157 / P0-4 / P1-5).
//!
//! Guarantees: `POST /v1/allocate` verifies Allocation Token (`aud=alchemy-relay`) via world JWKS
//! (soft refresh + hard TTL), then **signs a client-supplied CSR** with forced CN
//! `alchemy-host` / `alchemy-guest` whose **NotAfter ≈ `expires_in` (300s)**. Response has
//! **no private key** (`key_pem` removed). Non-loopback cleartext bind is refused at startup.
//! Body size, in-flight concurrency, and `jti` reuse are bounded. After JWT verify, **sub + peer
//! IP** epoch short/long throughput (x0088; AlchemyRateLimit-shaped) rejects before OpenSSL.
//! Under loopback/tunnel, peer IP is often `127.0.0.1` so the IP axis is process-wide. Optional
//! loopback `/metrics` + `room_jti` log correlation (x007a).
//!
//! **x0157 / 案 A′:** `POST /v1/wt/allocate` verifies a world-issued **WT ticket** (claim contract
//! from [`alchemy_protocol::wt_ticket`], no local vector copy) + CSR, checks binding
//! `room_id`/`wire_cap`/`aud`/`role`, then signs a guest cert with site CA. Ticket-less CSR is
//! refused on this path; native Allocation allocate remains separate.
//!
//! JWKS fetch uses **ureq** (x00d3 / P2-7; no curl subprocess). OpenSSL remains for CSR signing
//! and must be **3.4+** (`x509 -not_before/-not_after`); startup refuses an older or unknown
//! binary with an explicit error (P1-5, see `openssl_version`).
//!
//! Non-guarantees: CCU/QoS, multi-relay discovery, L7 Zenoh proxy, TLS-terminated non-loopback,
//! distributed rate counters, `X-Forwarded-For`, Kick/revoke.

mod metrics;
mod openssl_version;
mod throughput;
mod wt_allocate;

use anyhow::{anyhow, Context, Result};
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use metrics::RelayMetrics;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use throughput::{SubjectThroughput, ThroughputError};

fn relay_metrics() -> &'static Arc<RelayMetrics> {
    static M: OnceLock<Arc<RelayMetrics>> = OnceLock::new();
    M.get_or_init(|| Arc::new(RelayMetrics::default()))
}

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

#[derive(Debug, Deserialize)]
struct AllocateRequest {
    allocation_token: String,
    /// Client-held keypair CSR (P0-4). Agent signs only; never returns a private key.
    /// Missing / `null` / blank → `csr_pem_required` (`Option` so JSON null is not `invalid_json`).
    #[serde(default)]
    csr_pem: Option<String>,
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
    keys: HashMap<String, DecodingKey>,
    fetched_at: Instant,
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
    cache: RwLock<KeyCache>,
    pub openssl: PathBuf,
    cert_issue_lock: Mutex<()>,
    /// Arc so [`CounterGuard`] can outlive borrows into `thread::spawn`.
    pub(crate) in_flight: Arc<Mutex<usize>>,
    connections: Arc<Mutex<usize>>,
    jti_seen: Mutex<JtiDedupe>,
    /// Per-kid cooldown after unknown kid (avoids process-wide allocate DoS).
    unknown_kid_until: Mutex<HashMap<String, Instant>>,
    /// Verified sub + peer IP short/long windows (x0088 / P1-5).
    throughput: Mutex<SubjectThroughput>,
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

/// UTC ASN.1 time `YYYYMMDDHHMMSSZ` for openssl `-not_after` / `-not_before`.
pub fn asn1_utc_from_unix(secs: u64) -> String {
    // Manual calendar (UTC) — avoid chrono dependency (guardrails: no new crates).
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let hour = tod / 3600;
    let min = (tod % 3600) / 60;
    let sec = tod % 60;

    // Civil from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!("{y:04}{m:02}{d:02}{hour:02}{min:02}{sec:02}Z")
}

pub fn content_length(buf: &[u8]) -> Option<usize> {
    let s = std::str::from_utf8(buf).ok()?;
    for line in s.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            return v.trim().parse().ok();
        }
        if line.is_empty() {
            break;
        }
    }
    None
}

pub fn find_body_start(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Reject when Content-Length exceeds cap (call as soon as headers are complete).
pub fn content_length_over_limit(buf: &[u8], limit: usize) -> bool {
    content_length(buf).is_some_and(|cl| cl > limit)
}

/// True when `RELAY_AGENT_LISTEN` is loopback-only (P0-4: refuse non-loopback cleartext).
pub fn is_loopback_listen(listen: &str) -> bool {
    let listen = listen.trim();
    if let Ok(addr) = listen.parse::<std::net::SocketAddr>() {
        return addr.ip().is_loopback();
    }
    // `localhost:7450` is not a SocketAddr literal.
    let Some((host, port)) = listen.rsplit_once(':') else {
        return false;
    };
    if port.parse::<u16>().is_err() {
        return false;
    }
    let host = host.trim().trim_matches(|c| c == '[' || c == ']');
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

/// Refuse serve when the OS-resolved bind address is not loopback (hosts remap of `localhost`).
pub fn ensure_bound_loopback(listener: &TcpListener) -> Result<()> {
    let addr = listener.local_addr().context("local_addr")?;
    if !addr.ip().is_loopback() {
        anyhow::bail!(
            "bound address {addr} is not loopback — refuse cleartext serve (P0-4); check RELAY_AGENT_LISTEN / hosts"
        );
    }
    Ok(())
}

pub fn run() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let listen = std::env::var("RELAY_AGENT_LISTEN").unwrap_or_else(|_| "127.0.0.1:7450".into());
    if !is_loopback_listen(&listen) {
        anyhow::bail!(
            "RELAY_AGENT_LISTEN={listen} is not loopback — refuse cleartext bind (P0-4). Use 127.0.0.1 / localhost / ::1, or terminate TLS in front and keep Agent on loopback"
        );
    }
    let jwks_url = std::env::var("WORLD_JWKS_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:4003/.well-known/jwks.json".into());
    let relay_id = std::env::var("RELAY_ID").unwrap_or_else(|_| "alchemy-official".into());
    let wt_endpoint = std::env::var("RELAY_AGENT_WT_ENDPOINT")
        .or_else(|_| std::env::var("WT_ENDPOINT"))
        .unwrap_or_else(|_| "https://gateway.example/wt".into());
    let tls_dir =
        PathBuf::from(std::env::var("RELAY_TLS_DIR").unwrap_or_else(|_| "/etc/alchemy/tls".into()));
    let work_dir = PathBuf::from(
        std::env::var("RELAY_AGENT_WORK_DIR").unwrap_or_else(|_| "/tmp/alchemy-relay-agent".into()),
    );
    fs::create_dir_all(&work_dir).context("create work dir")?;

    let state = Arc::new(AgentState {
        jwks_url,
        relay_id,
        wt_endpoint,
        client_ca_cert: tls_dir.join("client-ca-cert.pem"),
        client_ca_key: tls_dir.join("client-ca-key.pem"),
        work_dir,
        cache: RwLock::new(KeyCache {
            keys: HashMap::new(),
            fetched_at: Instant::now() - Duration::from_secs(3600),
        }),
        openssl: PathBuf::from(std::env::var("OPENSSL_BIN").unwrap_or_else(|_| "openssl".into())),
        cert_issue_lock: Mutex::new(()),
        in_flight: Arc::new(Mutex::new(0)),
        connections: Arc::new(Mutex::new(0)),
        jti_seen: Mutex::new(JtiDedupe::new()),
        unknown_kid_until: Mutex::new(HashMap::new()),
        throughput: Mutex::new(SubjectThroughput::from_env()),
    });

    // P1-5: fail before serving, not on the first Allocation (older OpenSSL rejects the flags).
    let openssl_version =
        openssl_version::ensure_supported(&state.openssl).context("OpenSSL requirement not met")?;
    log::info!("openssl {openssl_version} ({})", state.openssl.display());

    if !state.client_ca_cert.is_file() || !state.client_ca_key.is_file() {
        anyhow::bail!(
            "missing client CA at {:?} / {:?} (run gen-wan-dev-certs.sh)",
            state.client_ca_cert,
            state.client_ca_key
        );
    }

    state.refresh_jwks().context("initial JWKS fetch")?;
    metrics::maybe_spawn_from_env(Arc::clone(relay_metrics()));
    let listener = TcpListener::bind(&listen).with_context(|| format!("bind {listen}"))?;
    // String allow-list can be fooled by hosts remap of `localhost`; verify the bound IP.
    ensure_bound_loopback(&listener)?;
    let bound = listener.local_addr().context("local_addr after bind")?;
    log::info!(
        "relay-agent x0083/x0088/x0157 (CSR-only + WT ticket allocate + subject throughput) listening on http://{bound} (listen={listen}) relay_id={} jwks={} wt_endpoint={} cert_ttl_secs={CERT_TTL_SECS} max_body={MAX_BODY_BYTES} max_in_flight={MAX_IN_FLIGHT} max_connections={MAX_CONNECTIONS}",
        state.relay_id,
        state.jwks_url,
        state.wt_endpoint
    );

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                log::warn!("accept: {e}");
                continue;
            }
        };
        let state = Arc::clone(&state);
        let Some(conn_guard) = CounterGuard::try_acquire(&state.connections, MAX_CONNECTIONS)
        else {
            let mut s = stream;
            let _ = write_http(&mut s, 503, "{\"error\":\"too_many_connections\"}");
            continue;
        };
        thread::spawn(move || {
            let _conn = conn_guard;
            if let Err(e) = handle_client(stream, &state) {
                log::warn!("request failed: {e:#}");
            }
        });
    }
    Ok(())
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

    /// Sign `csr_pem` for an authorized role. CSR Subject is ignored (`-subj` forces CN).
    /// Returns `(cert_pem, ca_pem)` — never a client private key (P0-4).
    pub fn sign_csr(&self, csr_pem: &str, role: &str) -> Result<(String, String)> {
        let cn = if role == "host" { CN_HOST } else { CN_GUEST };
        self.sign_csr_with_subj(csr_pem, &format!("/CN={cn}"))
    }

    /// Sign CSR with an explicit OpenSSL `-subj` (WT path embeds UID / serialNumber).
    pub fn sign_csr_with_subj(&self, csr_pem: &str, subj: &str) -> Result<(String, String)> {
        let _guard = self
            .cert_issue_lock
            .lock()
            .map_err(|_| anyhow!("cert_issue_lock poisoned"))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let not_before = asn1_utc_from_unix(now.saturating_sub(60));
        let not_after = asn1_utc_from_unix(now + CERT_TTL_SECS);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        // OpenSSL -set_serial parses decimal unless 0x-prefixed (full nanos hex).
        let serial = format!("0x{stamp:x}");
        let prefix = self.work_dir.join(format!("ephemeral-{stamp}"));
        let csr_path = PathBuf::from(format!("{}.csr.pem", prefix.display()));
        let cert_path = PathBuf::from(format!("{}.cert.pem", prefix.display()));
        let ext_path = PathBuf::from(format!("{}.ext", prefix.display()));

        fs::write(&csr_path, csr_pem).context("write csr")?;
        fs::write(
            &ext_path,
            "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=clientAuth\n",
        )?;

        // -subj replaces CSR subject (do not trust client-supplied CN). Same as world MtlsIssuer.
        let sign_result = run_openssl(
            &self.openssl,
            &[
                "x509",
                "-req",
                "-in",
                csr_path.to_str().ok_or_else(|| anyhow!("csr path utf8"))?,
                "-CA",
                self.client_ca_cert
                    .to_str()
                    .ok_or_else(|| anyhow!("ca cert path utf8"))?,
                "-CAkey",
                self.client_ca_key
                    .to_str()
                    .ok_or_else(|| anyhow!("ca key path utf8"))?,
                "-set_serial",
                &serial,
                "-out",
                cert_path
                    .to_str()
                    .ok_or_else(|| anyhow!("cert path utf8"))?,
                "-not_before",
                &not_before,
                "-not_after",
                &not_after,
                "-subj",
                subj,
                "-extfile",
                ext_path.to_str().ok_or_else(|| anyhow!("ext path utf8"))?,
            ],
        );

        let result = sign_result.and_then(|_| {
            let cert_pem = fs::read_to_string(&cert_path)?;
            let ca_pem = fs::read_to_string(&self.client_ca_cert)?;
            Ok((cert_pem, ca_pem))
        });

        let _ = fs::remove_file(&csr_path);
        let _ = fs::remove_file(&cert_path);
        let _ = fs::remove_file(&ext_path);
        result
    }
}

pub(crate) fn run_openssl(bin: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("spawn openssl {:?}", args))?;
    if !out.status.success() {
        return Err(anyhow!(
            "openssl failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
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

pub fn handle_client(mut stream: TcpStream, state: &AgentState) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_HEADER_BYTES + MAX_BODY_BYTES {
            return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
        }
        if let Some(body_start) = find_body_start(&buf) {
            if body_start > MAX_HEADER_BYTES {
                return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
            }
            if content_length_over_limit(&buf, MAX_BODY_BYTES) {
                return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
            }
            if let Some(cl) = content_length(&buf) {
                while buf.len() < body_start + cl {
                    let n = stream.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > body_start + MAX_BODY_BYTES {
                        return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
                    }
                }
            } else {
                // No Content-Length: reject POST bodies larger than cap once headers done.
                if buf.len().saturating_sub(body_start) > MAX_BODY_BYTES {
                    return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
                }
            }
            break;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
        }
    }

    let req = String::from_utf8_lossy(&buf);
    let first = req.lines().next().unwrap_or("");
    if first.starts_with("GET /health") {
        return write_http(&mut stream, 200, "{\"ok\":true}");
    }
    let is_wt_allocate = first.starts_with("POST /v1/wt/allocate");
    let is_allocate = first.starts_with("POST /v1/allocate");
    if !is_wt_allocate && !is_allocate {
        return write_http(&mut stream, 404, "{\"error\":\"not_found\"}");
    }

    let _inflight = match CounterGuard::try_acquire(&state.in_flight, MAX_IN_FLIGHT) {
        Some(g) => g,
        None => {
            if is_wt_allocate {
                relay_metrics().inc_wt_allocate_err();
                return write_http(&mut stream, 503, "{\"error\":\"too_many_requests\"}");
            }
            return allocate_deny(&mut stream, 503, "{\"error\":\"too_many_requests\"}");
        }
    };

    let body = match find_body_start(&buf) {
        Some(i) => &buf[i..],
        None => {
            if is_wt_allocate {
                relay_metrics().inc_wt_allocate_err();
                return write_http(&mut stream, 400, "{\"error\":\"bad_request\"}");
            }
            return allocate_deny(&mut stream, 400, "{\"error\":\"bad_request\"}");
        }
    };
    // Size rejects stay on write_http (same as pre-path 413) — not allocate_errors_total.
    if body.len() > MAX_BODY_BYTES {
        return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
    }

    if is_wt_allocate {
        return wt_allocate::handle_wt_allocate(&mut stream, state, body, relay_metrics());
    }

    let req_json: AllocateRequest = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return allocate_deny(&mut stream, 400, "{\"error\":\"invalid_json\"}"),
    };
    let csr_pem = req_json.csr_pem.as_deref().unwrap_or("").trim();
    if csr_pem.is_empty() {
        return allocate_deny(&mut stream, 400, "{\"error\":\"csr_pem_required\"}");
    }
    if !csr_pem.contains("BEGIN CERTIFICATE REQUEST") {
        return allocate_deny(&mut stream, 400, "{\"error\":\"invalid_csr_pem\"}");
    }

    let claims = match state.verify_allocation(&req_json.allocation_token) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("allocate deny: {e:#}");
            return allocate_deny(&mut stream, 401, "{\"error\":\"invalid_allocation_token\"}");
        }
    };

    // x0088: verified sub + peer IP short/long windows — before openssl / jti burn.
    // No X-Forwarded-For: under loopback/SSH tunnel peer is usually 127.0.0.1 (IP ≈ process-wide).
    let peer_ip = match stream.peer_addr() {
        Ok(a) => a.ip(),
        Err(e) => {
            log::warn!("allocate deny: peer_addr unavailable: {e}");
            return allocate_deny(&mut stream, 503, "{\"error\":\"peer_unavailable\"}");
        }
    };
    match state.hit_throughput(&claims.sub, peer_ip) {
        Ok(()) => {}
        Err(ThroughputError::Limited {
            axis,
            retry_after_secs,
        }) => {
            // throttled_total is the specific series; errors_total also increments (same as other denies).
            relay_metrics().inc_allocate_throttled(axis);
            log::warn!(
                "allocate throttle axis={} sub_len={} retry_after={retry_after_secs}",
                axis.as_str(),
                claims.sub.len()
            );
            return allocate_deny_retry_after(
                &mut stream,
                429,
                "{\"error\":\"rate_limited\"}",
                retry_after_secs,
            );
        }
        Err(ThroughputError::LockPoisoned) => {
            log::error!("allocate deny: throughput lock poisoned");
            return allocate_deny(&mut stream, 503, "{\"error\":\"internal_error\"}");
        }
    }

    // Reserve jti before openssl so parallel same-jti cannot both issue; release on fail.
    if let Err(e) = state.try_reserve_jti(&claims.jti) {
        log::warn!("allocate deny: {e:#}");
        return allocate_deny(&mut stream, 401, "{\"error\":\"jti_reused\"}");
    }

    let (cert_pem, ca_pem) = match state.sign_csr(csr_pem, &claims.role) {
        Ok(v) => v,
        Err(e) => {
            state.release_jti(&claims.jti);
            log::error!("cert issue: {e:#}");
            return allocate_deny(&mut stream, 500, "{\"error\":\"cert_issue_failed\"}");
        }
    };

    let cn = if claims.role == "host" {
        CN_HOST
    } else {
        CN_GUEST
    };
    let room_jti = claims.room_jti.clone();
    let alloc_jti = claims.jti.clone();
    let resp = AllocateResponse {
        role: claims.role,
        room_id: claims.room_id,
        wire_cap: claims.wire_cap,
        cert_pem,
        ca_pem,
        expires_in: CERT_TTL_SECS,
        cn: cn.to_string(),
    };
    // Client never saw the body → release so the same jti can retry.
    let body = match serde_json::to_string(&resp) {
        Ok(b) => b,
        Err(e) => {
            state.release_jti(&claims.jti);
            relay_metrics().inc_allocate_err();
            return Err(e.into());
        }
    };
    match write_http(&mut stream, 200, &body) {
        Ok(()) => {
            relay_metrics().inc_allocate_ok();
            log::info!(
                "allocate ok room_jti={room_jti} alloc_jti={alloc_jti} room_id={} role={}",
                resp.room_id,
                resp.role
            );
            Ok(())
        }
        Err(e) => {
            state.release_jti(&claims.jti);
            relay_metrics().inc_allocate_err();
            Err(e)
        }
    }
}

fn allocate_deny(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    relay_metrics().inc_allocate_err();
    write_http(stream, status, body)
}

fn allocate_deny_retry_after(
    stream: &mut TcpStream,
    status: u16,
    body: &str,
    retry_after_secs: u64,
) -> Result<()> {
    relay_metrics().inc_allocate_err();
    write_http_retry_after(stream, status, body, retry_after_secs)
}

pub fn write_http(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    write_http_retry_after(stream, status, body, 0)
}

pub fn write_http_retry_after(
    stream: &mut TcpStream,
    status: u16,
    body: &str,
    retry_after_secs: u64,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let retry = if retry_after_secs > 0 {
        format!("Retry-After: {retry_after_secs}\r\n")
    } else {
        String::new()
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{retry}Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use throughput::ThroughputLimits;

    /// Resolve (and version-check) once per test process; each probe spawns a subprocess.
    fn openssl_bin() -> PathBuf {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(resolve_openssl_bin).clone()
    }

    fn resolve_openssl_bin() -> PathBuf {
        // P1-5: never skip — an unusable OpenSSL fails the run with the reason (found version,
        // requirement, OPENSSL_BIN), instead of an opaque `openssl failed` deep in a sign test.
        if let Ok(p) = std::env::var("OPENSSL_BIN") {
            let bin = PathBuf::from(p);
            if let Err(e) = openssl_version::ensure_supported(&bin) {
                panic!("OPENSSL_BIN is unusable for relay-agent tests: {e:#}");
            }
            return bin;
        }
        let mut tried = Vec::new();
        let mut cands = vec!["openssl"];
        if cfg!(windows) {
            cands.push(r"C:\Program Files\Git\usr\bin\openssl.exe");
            cands.push(r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe");
        }
        for cand in cands {
            match openssl_version::ensure_supported(Path::new(cand)) {
                Ok(_) => return PathBuf::from(cand),
                Err(e) => tried.push(format!("  {cand}: {e:#}")),
            }
        }
        panic!(
            "no usable OpenSSL {}+ found; set OPENSSL_BIN. Tried:\n{}",
            openssl_version::MIN_VERSION,
            tried.join("\n")
        );
    }

    #[test]
    fn asn1_utc_epoch() {
        assert_eq!(asn1_utc_from_unix(0), "19700101000000Z");
        // 2026-11-01 00:00:00 UTC
        assert_eq!(asn1_utc_from_unix(1_793_491_200), "20261101000000Z");
    }

    #[test]
    fn loopback_listen_accepts_only_loopback() {
        assert!(is_loopback_listen("127.0.0.1:7450"));
        assert!(is_loopback_listen("localhost:7450"));
        assert!(is_loopback_listen("[::1]:7450"));
        assert!(is_loopback_listen("::1:7450"));
        assert!(!is_loopback_listen("0.0.0.0:7450"));
        assert!(!is_loopback_listen("192.168.1.10:7450"));
        assert!(!is_loopback_listen("localhost.evil.example:7450"));
    }

    #[test]
    fn content_length_over_limit_detects() {
        let headers = b"POST /v1/allocate HTTP/1.1\r\nContent-Length: 20000\r\n\r\n";
        assert!(content_length_over_limit(headers, MAX_BODY_BYTES));
        let ok = b"POST /v1/allocate HTTP/1.1\r\nContent-Length: 100\r\n\r\n";
        assert!(!content_length_over_limit(ok, MAX_BODY_BYTES));
    }

    #[test]
    fn jti_dedupe_rejects_reuse() {
        let mut d = JtiDedupe::new();
        let now = Instant::now();
        assert!(d.try_insert("a", now));
        assert!(!d.try_insert("a", now));
        assert!(d.try_insert("b", now));
    }

    #[test]
    fn jwks_hard_stale_rejects_when_refresh_fails() {
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-jwks-hard-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        // Empty CA paths unused for this test.
        let state = AgentState {
            jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
            relay_id: "alchemy-official".into(),
            wt_endpoint: "https://gateway.example/wt".into(),
            client_ca_cert: work.join("missing-ca.pem"),
            client_ca_key: work.join("missing-key.pem"),
            work_dir: work.join("w"),
            cache: RwLock::new(KeyCache {
                keys: HashMap::new(),
                fetched_at: Instant::now() - JWKS_HARD_TTL - Duration::from_secs(1),
            }),
            openssl,
            cert_issue_lock: Mutex::new(()),
            in_flight: Arc::new(Mutex::new(0)),
            connections: Arc::new(Mutex::new(0)),
            jti_seen: Mutex::new(JtiDedupe::new()),
            unknown_kid_until: Mutex::new(HashMap::new()),
            throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        };
        // Minimal unsigned JWT header.kid present — verify fails on hard stale before decode.
        let token = "eyJhbGciOiJSUzI1NiIsImtpZCI6InRlc3QifQ.e30.e30";
        let err = state.verify_allocation(token).unwrap_err().to_string();
        assert!(
            err.contains("hard stale") || err.contains("JWKS"),
            "unexpected err={err}"
        );
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_health_ok_without_inflight_slot() {
        let state = test_state_minimal();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_client(stream, &st).unwrap();
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    }

    #[test]
    fn http_oversize_content_length_is_413() {
        let state = test_state_minimal();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = handle_client(stream, &st);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 413"), "{resp}");
    }

    fn test_state_minimal() -> AgentState {
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-http-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        AgentState {
            jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
            relay_id: "alchemy-official".into(),
            wt_endpoint: "https://gateway.example/wt".into(),
            client_ca_cert: work.join("missing-ca.pem"),
            client_ca_key: work.join("missing-key.pem"),
            work_dir: work.join("w"),
            cache: RwLock::new(KeyCache {
                keys: HashMap::new(),
                fetched_at: Instant::now(),
            }),
            openssl,
            cert_issue_lock: Mutex::new(()),
            in_flight: Arc::new(Mutex::new(0)),
            connections: Arc::new(Mutex::new(0)),
            jti_seen: Mutex::new(JtiDedupe::new()),
            unknown_kid_until: Mutex::new(HashMap::new()),
            throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        }
    }

    #[test]
    fn http_allocate_503_when_inflight_full() {
        let state = test_state_minimal();
        *state.in_flight.lock().unwrap() = MAX_IN_FLIGHT;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = handle_client(stream, &st);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        let body = br#"{"allocation_token":"x"}"#;
        let req = format!(
            "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        client.write_all(req.as_bytes()).unwrap();
        client.write_all(body).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 503"), "{resp}");
        assert!(resp.contains("too_many_requests"), "{resp}");
    }

    #[test]
    fn jti_lease_renew_requires_prior_reserve() {
        let state = test_state_minimal();
        assert!(
            state.allow_jti_lease_renew("never-seen").is_err(),
            "lease_renew must not mint first cert"
        );
        state.try_reserve_jti("j-renew").unwrap();
        state.allow_jti_lease_renew("j-renew").unwrap();
        // Still reserved after refresh — a plain try_reserve must fail.
        assert!(state.try_reserve_jti("j-renew").is_err());
        // Second renew OK while still in the table.
        state.allow_jti_lease_renew("j-renew").unwrap();
    }

    #[test]
    fn jti_reserve_release_roundtrip() {
        let state = test_state_minimal();
        state.try_reserve_jti("j1").unwrap();
        assert!(state.try_reserve_jti("j1").is_err());
        state.release_jti("j1");
        state.try_reserve_jti("j1").unwrap();
    }

    fn room_jti_verify_fixture() -> (AgentState, jsonwebtoken::EncodingKey, PathBuf) {
        use jsonwebtoken::{DecodingKey, EncodingKey};

        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-room-jti-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let priv_pem = work.join("jwt.key.pem");
        let pub_pem = work.join("jwt.pub.pem");
        run_openssl(
            &openssl,
            &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
        )
        .unwrap();
        run_openssl(
            &openssl,
            &[
                "rsa",
                "-in",
                priv_pem.to_str().unwrap(),
                "-pubout",
                "-out",
                pub_pem.to_str().unwrap(),
            ],
        )
        .unwrap();

        let mut state = test_state_minimal();
        state.openssl = openssl;
        let decoding =
            DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).expect("DecodingKey");
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());
        let encoding =
            EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).expect("EncodingKey");
        (state, encoding, work)
    }

    fn encode_alloc_claims(encoding: &jsonwebtoken::EncodingKey, room_jti: &str) -> String {
        use jsonwebtoken::{encode, Algorithm, Header};
        use serde::Serialize;

        #[derive(Serialize)]
        struct Claims<'a> {
            sub: &'a str,
            room_id: &'a str,
            role: &'a str,
            wire_cap: &'a str,
            relay_id: &'a str,
            jti: &'a str,
            room_jti: &'a str,
            exp: i64,
            iss: &'a str,
            aud: &'a str,
        }

        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-kid".into());
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600;
        encode(
            &header,
            &Claims {
                sub: "u1",
                room_id: "r1",
                role: "guest",
                wire_cap: "wire-a",
                relay_id: "alchemy-official",
                jti: "alloc-1",
                room_jti,
                exp,
                iss: ISSUER,
                aud: AUDIENCE,
            },
            encoding,
        )
        .unwrap()
    }

    #[test]
    fn room_jti_empty_rejected_after_decode() {
        let (state, encoding, work) = room_jti_verify_fixture();
        let token = encode_alloc_claims(&encoding, "");
        let err = state.verify_allocation(&token).unwrap_err();
        assert!(
            err.to_string().contains("room_jti"),
            "expected room_jti error, got {err:#}"
        );
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn room_jti_slash_rejected_after_decode() {
        let (state, encoding, work) = room_jti_verify_fixture();
        let token = encode_alloc_claims(&encoding, "bad/jti");
        let err = state.verify_allocation(&token).unwrap_err();
        assert!(
            err.to_string().contains("room_jti"),
            "expected room_jti error, got {err:#}"
        );
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn room_jti_claim_missing_rejected() {
        use jsonwebtoken::{encode, Algorithm, Header};
        use serde::Serialize;

        #[derive(Serialize)]
        struct ClaimsNoRoomJti<'a> {
            sub: &'a str,
            room_id: &'a str,
            role: &'a str,
            wire_cap: &'a str,
            relay_id: &'a str,
            jti: &'a str,
            exp: i64,
            iss: &'a str,
            aud: &'a str,
        }

        let (state, encoding, work) = room_jti_verify_fixture();
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-kid".into());
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600;
        let token = encode(
            &header,
            &ClaimsNoRoomJti {
                sub: "u1",
                room_id: "r1",
                role: "guest",
                wire_cap: "wire-a",
                relay_id: "alchemy-official",
                jti: "alloc-1",
                exp,
                iss: ISSUER,
                aud: AUDIENCE,
            },
            &encoding,
        )
        .unwrap();
        let err = state.verify_allocation(&token).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("allocation verify")
                || msg.contains("room_jti")
                || msg.contains("missing"),
            "expected missing room_jti decode failure, got {err:#}"
        );
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_allocate_401_jti_reused() {
        use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
        use serde::Serialize;

        #[derive(Serialize)]
        struct Claims<'a> {
            sub: &'a str,
            room_id: &'a str,
            role: &'a str,
            wire_cap: &'a str,
            relay_id: &'a str,
            jti: &'a str,
            room_jti: &'a str,
            exp: i64,
            iss: &'a str,
            aud: &'a str,
        }

        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-jti-http-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let priv_pem = work.join("jwt.key.pem");
        let pub_pem = work.join("jwt.pub.pem");
        run_openssl(
            &openssl,
            &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
        )
        .unwrap();
        run_openssl(
            &openssl,
            &[
                "rsa",
                "-in",
                priv_pem.to_str().unwrap(),
                "-pubout",
                "-out",
                pub_pem.to_str().unwrap(),
            ],
        )
        .unwrap();

        let mut state = test_state_minimal();
        state.openssl = openssl;
        let decoding =
            DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).expect("DecodingKey");
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());

        let encoding =
            EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).expect("EncodingKey");
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-kid".into());
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600;
        let token = encode(
            &header,
            &Claims {
                sub: "u1",
                room_id: "r1",
                role: "guest",
                wire_cap: "wire-a",
                relay_id: "alchemy-official",
                jti: "reuse-me",
                room_jti: "room-jti-1",
                exp,
                iss: ISSUER,
                aud: AUDIENCE,
            },
            &encoding,
        )
        .unwrap();

        state.try_reserve_jti("reuse-me").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = handle_client(stream, &st);
        });
        let body = serde_json::json!({
            "allocation_token": token,
            "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n"
        })
        .to_string();
        let mut client = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
        assert!(resp.contains("jti_reused"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    fn throughput_http_fixture(
        limits: ThroughputLimits,
    ) -> (AgentState, jsonwebtoken::EncodingKey, PathBuf) {
        use jsonwebtoken::{DecodingKey, EncodingKey};

        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-throughput-http-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let priv_pem = work.join("jwt.key.pem");
        let pub_pem = work.join("jwt.pub.pem");
        run_openssl(
            &openssl,
            &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
        )
        .unwrap();
        run_openssl(
            &openssl,
            &[
                "rsa",
                "-in",
                priv_pem.to_str().unwrap(),
                "-pubout",
                "-out",
                pub_pem.to_str().unwrap(),
            ],
        )
        .unwrap();

        let mut state = test_state_minimal();
        state.openssl = openssl;
        *state.throughput.lock().unwrap() = SubjectThroughput::new(limits);
        let decoding =
            DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).expect("DecodingKey");
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());
        let encoding =
            EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).expect("EncodingKey");
        (state, encoding, work)
    }

    fn encode_throughput_claims(
        encoding: &jsonwebtoken::EncodingKey,
        sub: &str,
        jti: &str,
    ) -> String {
        use jsonwebtoken::{encode, Algorithm, Header};
        use serde::Serialize;

        #[derive(Serialize)]
        struct Claims<'a> {
            sub: &'a str,
            room_id: &'a str,
            role: &'a str,
            wire_cap: &'a str,
            relay_id: &'a str,
            jti: &'a str,
            room_jti: &'a str,
            exp: i64,
            iss: &'a str,
            aud: &'a str,
        }

        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-kid".into());
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600;
        encode(
            &header,
            &Claims {
                sub,
                room_id: "r1",
                role: "guest",
                wire_cap: "wire-a",
                relay_id: "alchemy-official",
                jti,
                room_jti: "room-jti-1",
                exp,
                iss: ISSUER,
                aud: AUDIENCE,
            },
            encoding,
        )
        .unwrap()
    }

    fn post_allocate_with_state(state: AgentState, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = handle_client(stream, &st);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        resp
    }

    fn stub_csr_allocate_body(token: &str) -> String {
        serde_json::json!({
            "allocation_token": token,
            "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n"
        })
        .to_string()
    }

    #[test]
    fn http_allocate_429_when_sub_throughput_exceeded() {
        let (state, encoding, work) = throughput_http_fixture(ThroughputLimits {
            short_window: Duration::from_secs(10),
            long_window: Duration::from_secs(60),
            sub_short: 1,
            sub_long: 100,
            ip_short: 100,
            ip_long: 100,
        });
        state
            .hit_throughput("u1", IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
            .unwrap();
        let token = encode_throughput_claims(&encoding, "u1", "throughput-1");
        let resp = post_allocate_with_state(state, &stub_csr_allocate_body(&token));
        assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
        assert!(resp.contains("rate_limited"), "{resp}");
        assert!(resp.to_ascii_lowercase().contains("retry-after:"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_allocate_other_sub_not_blocked_by_peer_sub_limit() {
        let (state, encoding, work) = throughput_http_fixture(ThroughputLimits {
            short_window: Duration::from_secs(10),
            long_window: Duration::from_secs(60),
            sub_short: 1,
            sub_long: 100,
            ip_short: 100,
            ip_long: 100,
        });
        state
            .hit_throughput("u1", IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
            .unwrap();
        let token = encode_throughput_claims(&encoding, "u2", "throughput-other");
        let resp = post_allocate_with_state(state, &stub_csr_allocate_body(&token));
        // Wired path must not 429 for a different sub (openssl may still fail on stub CSR).
        assert!(!resp.starts_with("HTTP/1.1 429"), "{resp}");
        assert!(!resp.contains("rate_limited"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_allocate_429_when_ip_throughput_exceeded() {
        let (state, encoding, work) = throughput_http_fixture(ThroughputLimits {
            short_window: Duration::from_secs(10),
            long_window: Duration::from_secs(60),
            sub_short: 100,
            sub_long: 100,
            ip_short: 1,
            ip_long: 100,
        });
        // Fill loopback IP bucket; HTTP peer is also 127.0.0.1.
        state
            .hit_throughput("seed", IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
            .unwrap();
        let token = encode_throughput_claims(&encoding, "other-sub", "throughput-ip");
        let resp = post_allocate_with_state(state, &stub_csr_allocate_body(&token));
        assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
        assert!(resp.contains("rate_limited"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    fn post_allocate_body(body: &[u8]) -> String {
        let state = test_state_minimal();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = handle_client(stream, &st);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        client.write_all(req.as_bytes()).unwrap();
        client.write_all(body).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        resp
    }

    #[test]
    fn http_allocate_400_when_csr_pem_field_missing() {
        let resp = post_allocate_body(br#"{"allocation_token":"x"}"#);
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("csr_pem_required"), "{resp}");
        assert!(!resp.contains("invalid_json"), "{resp}");
    }

    #[test]
    fn http_allocate_400_when_csr_pem_blank() {
        let resp = post_allocate_body(br#"{"allocation_token":"x","csr_pem":"  "}"#);
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("csr_pem_required"), "{resp}");
    }

    #[test]
    fn http_allocate_400_when_csr_pem_null() {
        let resp = post_allocate_body(br#"{"allocation_token":"x","csr_pem":null}"#);
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("csr_pem_required"), "{resp}");
        assert!(!resp.contains("invalid_json"), "{resp}");
    }

    #[test]
    fn ensure_bound_loopback_accepts_127() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        ensure_bound_loopback(&listener).expect("loopback bind");
    }

    #[test]
    fn ensure_bound_loopback_rejects_unspecified() {
        // `0.0.0.0:0` binds all interfaces; local_addr is not loopback.
        let listener = TcpListener::bind("0.0.0.0:0").unwrap();
        let err = ensure_bound_loopback(&listener).unwrap_err().to_string();
        assert!(err.contains("not loopback"), "{err}");
    }

    fn make_client_csr(openssl: &Path, work: &Path) -> String {
        let key = work.join("client.key.pem");
        let csr = work.join("client.csr.pem");
        run_openssl(
            openssl,
            &[
                "req",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                key.to_str().unwrap(),
                "-out",
                csr.to_str().unwrap(),
                "-subj",
                "/CN=alchemy-ephemeral-request",
            ],
        )
        .unwrap();
        fs::read_to_string(&csr).unwrap()
    }

    #[test]
    fn sign_csr_not_after_matches_ttl_and_forces_cn() {
        let openssl = openssl_bin();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let work = std::env::temp_dir().join(format!("alchemy-relay-agent-test-{stamp}"));
        fs::create_dir_all(&work).unwrap();
        let ca_key = work.join("ca.key.pem");
        let ca_cert = work.join("ca.cert.pem");
        run_openssl(
            &openssl,
            &[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                ca_key.to_str().unwrap(),
                "-out",
                ca_cert.to_str().unwrap(),
                "-days",
                "1",
                "-subj",
                "/CN=alchemy-test-client-ca",
            ],
        )
        .unwrap();

        let state = AgentState {
            jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
            relay_id: "alchemy-official".into(),
            wt_endpoint: "https://gateway.example/wt".into(),
            client_ca_cert: ca_cert,
            client_ca_key: ca_key,
            work_dir: work.join("issue"),
            cache: RwLock::new(KeyCache {
                keys: HashMap::new(),
                fetched_at: Instant::now(),
            }),
            openssl: openssl.clone(),
            cert_issue_lock: Mutex::new(()),
            in_flight: Arc::new(Mutex::new(0)),
            connections: Arc::new(Mutex::new(0)),
            jti_seen: Mutex::new(JtiDedupe::new()),
            unknown_kid_until: Mutex::new(HashMap::new()),
            throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        };
        fs::create_dir_all(&state.work_dir).unwrap();

        let csr_pem = make_client_csr(&openssl, &work);
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let (cert_pem, ca_pem) = state.sign_csr(&csr_pem, "guest").expect("sign");
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(ca_pem.contains("BEGIN CERTIFICATE"));
        assert!(
            !cert_pem.contains("PRIVATE KEY"),
            "signed cert must not embed a private key"
        );

        let cert_path = work.join("issued.pem");
        fs::write(&cert_path, &cert_pem).unwrap();
        let out = Command::new(&openssl)
            .args([
                "x509",
                "-in",
                cert_path.to_str().unwrap(),
                "-noout",
                "-enddate",
                "-subject",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains(CN_GUEST),
            "forced CN missing in subject: {text}"
        );
        let enddate_line = text
            .lines()
            .find(|l| l.starts_with("notAfter="))
            .expect("enddate line");
        let parsed = parse_openssl_enddate(enddate_line.trim());
        let lo = before + CERT_TTL_SECS - 30;
        let hi = after + CERT_TTL_SECS + 30;
        assert!(
            parsed >= lo && parsed <= hi,
            "NotAfter unix={parsed} expected in [{lo},{hi}]; raw={text}"
        );

        let resp = AllocateResponse {
            role: "guest".into(),
            room_id: "r1".into(),
            wire_cap: "w".into(),
            cert_pem,
            ca_pem,
            expires_in: CERT_TTL_SECS,
            cn: CN_GUEST.into(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(
            !json.contains("key_pem"),
            "AllocateResponse must not serialize key_pem: {json}"
        );

        let _ = fs::remove_dir_all(&work);
    }

    fn parse_openssl_enddate(line: &str) -> u64 {
        // "notAfter=Nov  1 14:45:03 2026 GMT"
        let s = line
            .strip_prefix("notAfter=")
            .unwrap_or(line)
            .trim()
            .trim_end_matches(" GMT")
            .trim_end_matches(" UTC");
        // Use openssl itself to convert to unix when available is hard; parse month.
        let parts: Vec<&str> = s.split_whitespace().collect();
        assert!(parts.len() >= 4, "bad enddate {s}");
        let mon = match parts[0] {
            "Jan" => 1,
            "Feb" => 2,
            "Mar" => 3,
            "Apr" => 4,
            "May" => 5,
            "Jun" => 6,
            "Jul" => 7,
            "Aug" => 8,
            "Sep" => 9,
            "Oct" => 10,
            "Nov" => 11,
            "Dec" => 12,
            other => panic!("month {other}"),
        };
        let day: u64 = parts[1].parse().unwrap();
        let time = parts[2];
        let year: i32 = parts[3].parse().unwrap();
        let hm: Vec<u64> = time.split(':').map(|x| x.parse().unwrap()).collect();
        civil_to_unix(year, mon, day, hm[0], hm[1], hm[2])
    }

    fn civil_to_unix(y: i32, m: u64, d: u64, hh: u64, mm: u64, ss: u64) -> u64 {
        // Inverse of asn1 path via days since epoch (Hinnant).
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = (era as i64) * 146_097 + (doe as i64) - 719_468;
        (days as u64) * 86_400 + hh * 3600 + mm * 60 + ss
    }
}
