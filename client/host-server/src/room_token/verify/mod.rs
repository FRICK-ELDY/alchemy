//! Room Token claims + RS256 verify against cached JWKS (no HTTP on the verify path).
//!
//! Type + claim checks live here; JWKS fetch / SWR / hard-stale / background kick are in `jwks`
//! (same struct, `pub(super)` fields).
//!
//! Guarantees: RS256 + iss/aud/exp/room_id/role checks; `cnf.spk` shape (x003e); empty/unknown-kid
//! and hard-stale cache fail closed. Cache refresh lives in `jwks`.
//! Non-guarantees: JWKS fetching, credential HTTP.
//! Fuzz: `host-server/fuzz` `room_token_verify` (x004c; feature `fuzzing`).

use super::jwks::{KeyCache, JWKS_HARD_TTL, JWKS_SOFT_TTL};
use anyhow::{anyhow, Context, Result};
#[cfg(any(test, feature = "fuzzing"))]
use jsonwebtoken::DecodingKey;
use jsonwebtoken::{decode, decode_header, Algorithm, Validation};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const ISSUER: &str = "alchemy-world";
const AUDIENCE: &str = "alchemy-room";

/// Confirmation claim (RFC 7800 `cnf`) — Alchemy binds Intent session_pub (x003e).
#[derive(Debug, Clone, Deserialize)]
pub struct RoomCnf {
    /// base64url (no pad) of 32-byte Ed25519 session public key.
    pub spk: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoomClaims {
    /// Auth user id (UUID). Host routes Intent/Grab per `sub` (x0014).
    pub sub: String,
    pub room_id: String,
    pub role: String,
    /// Room Token id — binds Zenoh liveliness Delete to a verified session (x0022).
    pub jti: String,
    /// Present for JWT exp validation / serde; not read by host logic.
    #[allow(dead_code)]
    pub exp: i64,
    /// Intent session key binding (x003e). Required on bind; HTTP credential paths ignore.
    pub cnf: RoomCnf,
}

pub struct RoomTokenVerifier {
    pub(super) jwks_url: String,
    pub(super) expected_room_id: String,
    pub(super) cache: RwLock<KeyCache>,
    pub(super) refresh_tx: Mutex<Option<SyncSender<()>>>,
    pub(super) bg_started: AtomicBool,
    /// Optional x0049 host metrics (JWKS age / hard-stale).
    pub(super) metrics: Mutex<Option<Arc<crate::metrics::HostMetrics>>>,
}

impl RoomTokenVerifier {
    pub fn new(world_url: &str, room_id: &str) -> Self {
        let base = world_url.trim_end_matches('/');
        Self {
            jwks_url: format!("{base}/.well-known/jwks.json"),
            expected_room_id: room_id.to_string(),
            cache: RwLock::new(KeyCache {
                keys: HashMap::new(),
                fetched_at: Instant::now() - Duration::from_secs(3600),
                last_unknown_kid_kick: None,
                last_hard_stale_kick: None,
            }),
            refresh_tx: Mutex::new(None),
            bg_started: AtomicBool::new(false),
            metrics: Mutex::new(None),
        }
    }

    /// Verify using cached keys only (no HTTP). Soft-stale cache still accepts (SWR);
    /// hard-stale cache rejects until background refresh (x0040).
    pub fn verify(&self, token: &str) -> Result<RoomClaims> {
        if token.is_empty() {
            return Err(anyhow!("empty room token"));
        }

        let header = decode_header(token).context("decode JWT header")?;
        let kid = header
            .kid
            .ok_or_else(|| anyhow!("JWT header missing kid"))?;

        {
            let cache = self.cache.read().expect("jwks cache lock");
            if cache.keys.is_empty() {
                return Err(anyhow!("JWKS cache empty; call refresh_jwks before verify"));
            }
            let age = cache.fetched_at.elapsed();
            if age > JWKS_HARD_TTL {
                drop(cache);
                self.with_metrics(|m| m.inc_jwks_hard_stale());
                self.kick_refresh_hard_stale();
                return Err(anyhow!(
                    "JWKS cache hard-stale (age > {}s); refresh required (x0040)",
                    JWKS_HARD_TTL.as_secs()
                ));
            }
            if age > JWKS_SOFT_TTL {
                drop(cache);
                self.kick_refresh();
            }
        }

        if !self.has_kid(&kid) {
            self.kick_refresh_unknown_kid();
            return Err(anyhow!("unknown kid: {kid}"));
        }

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[AUDIENCE]);
        validation.validate_exp = true;

        let cache = self.cache.read().expect("jwks cache lock");
        let key = cache
            .keys
            .get(&kid)
            .ok_or_else(|| anyhow!("unknown kid: {kid}"))?;
        let data = decode::<RoomClaims>(token, key, &validation).context("verify Room Token")?;
        if data.claims.room_id != self.expected_room_id {
            return Err(anyhow!(
                "room_id mismatch: token={} expected={}",
                data.claims.room_id,
                self.expected_room_id
            ));
        }
        if data.claims.role != "host" && data.claims.role != "guest" {
            return Err(anyhow!("invalid role: {}", data.claims.role));
        }
        // x003e: reject malformed cnf.spk at verify (HTTP credential paths ignore the bytes).
        crate::session::decode_cnf_spk(&data.claims.cnf.spk)
            .context("Room Token cnf.spk invalid")?;
        Ok(data.claims)
    }

    /// Test / fuzz: inject a DecodingKey so `verify` works without HTTP JWKS.
    #[cfg(any(test, feature = "fuzzing"))]
    pub fn insert_decoding_key_for_test(&self, kid: &str, key: DecodingKey) {
        let mut cache = self.cache.write().expect("jwks cache lock");
        cache.keys.insert(kid.to_string(), key);
        cache.fetched_at = Instant::now();
    }

    /// Test-only: age the JWKS cache (for soft/hard stale tests).
    #[cfg(test)]
    pub fn set_fetched_at_age_for_test(&self, age: Duration) {
        let mut cache = self.cache.write().expect("jwks cache lock");
        cache.fetched_at = Instant::now()
            .checked_sub(age)
            .expect("fetched_at age within Instant range");
    }
}

#[cfg(test)]
mod tests;
