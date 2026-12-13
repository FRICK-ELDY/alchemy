//! WT ticket verification: claim contract ([`alchemy_protocol::wt_ticket`]) + optional RS256 JWT.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alchemy_protocol::wt_control::allowed_prefix;
use alchemy_protocol::wt_ticket::{validate_claims, RejectReason, ValidateOpts};
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedTicket {
    pub sub: String,
    pub room_id: String,
    pub wire_cap: String,
    pub role: String,
    pub jti: String,
    pub exp: i64,
    pub renewable_until: i64,
    pub allowed_prefix: String,
    pub spk_hash: Option<String>,
}

/// Ticket verify failure (claim contract vs JWT/JWKS plumbing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketVerifyError {
    Claim(RejectReason),
    /// JWT/JWKS plumbing (`jwt_header` / `jwt_sig` / `jwks_fetch` / …).
    Jwt(&'static str),
}

impl TicketVerifyError {
    pub fn metric_label(self) -> &'static str {
        match self {
            Self::Claim(r) => r.as_str(),
            Self::Jwt(s) => s,
        }
    }
}

pub trait TicketVerifier {
    /// Verify a compact JWT (production path).
    fn verify_jwt(
        &self,
        token: &str,
        wt_endpoint: &str,
        now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError>;

    /// Verify an already-decoded claim map (protocol shared vectors; no signature).
    fn verify_claims(
        &self,
        claims: &BTreeMap<String, Value>,
        wt_endpoint: &str,
        now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        finish_claims(claims, wt_endpoint, now_unix).map_err(TicketVerifyError::Claim)
    }
}

fn claim_str<'a>(claims: &'a BTreeMap<String, Value>, key: &str) -> Result<&'a str, RejectReason> {
    match claims.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        _ => Err(RejectReason::MissingClaim),
    }
}

fn claim_i64(claims: &BTreeMap<String, Value>, key: &str) -> Result<i64, RejectReason> {
    match claims.get(key) {
        Some(Value::Number(n)) => n.as_i64().ok_or(RejectReason::MissingClaim),
        _ => Err(RejectReason::MissingClaim),
    }
}

fn finish_claims(
    claims: &BTreeMap<String, Value>,
    wt_endpoint: &str,
    now_unix: i64,
) -> Result<VerifiedTicket, RejectReason> {
    validate_claims(claims, &ValidateOpts::fresh(wt_endpoint, now_unix))?;
    let sub = claim_str(claims, "sub")?.to_string();
    let room_id = claim_str(claims, "room_id")?.to_string();
    let wire_cap = claim_str(claims, "wire_cap")?.to_string();
    let role = claim_str(claims, "role")?.to_string();
    let jti = claim_str(claims, "jti")?.to_string();
    let exp = claim_i64(claims, "exp")?;
    let renewable_until = claim_i64(claims, "renewable_until")?;
    let prefix = allowed_prefix(&room_id, &wire_cap)?;
    let spk_hash = match claims.get("spk_hash") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    Ok(VerifiedTicket {
        sub,
        room_id,
        wire_cap,
        role,
        jti,
        exp,
        renewable_until,
        allowed_prefix: prefix,
        spk_hash,
    })
}

/// Claim-map only verifier (unit tests / protocol vectors). JWT path always rejects.
#[derive(Debug, Default, Clone, Copy)]
pub struct ClaimsTicketVerifier;

impl TicketVerifier for ClaimsTicketVerifier {
    fn verify_jwt(
        &self,
        _token: &str,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        Err(TicketVerifyError::Jwt("jwt_unsupported"))
    }
}

struct JwksCache {
    keys: HashMap<String, DecodingKey>,
    fetched_at: Instant,
}

/// RS256 JWT verifier with soft/hard JWKS TTL (mirrors relay-agent shape).
pub struct JwtTicketVerifier {
    jwks_url: String,
    issuer: String,
    soft_ttl: Duration,
    hard_ttl: Duration,
    cache: RwLock<Option<JwksCache>>,
    /// Test inject: kid → key (skips HTTP).
    test_keys: Mutex<Option<HashMap<String, DecodingKey>>>,
    unknown_kid_cooldown: Mutex<HashMap<String, Instant>>,
}

impl JwtTicketVerifier {
    pub fn new(jwks_url: impl Into<String>) -> Self {
        Self {
            jwks_url: jwks_url.into(),
            issuer: "alchemy-world".into(),
            soft_ttl: Duration::from_secs(60),
            hard_ttl: Duration::from_secs(600),
            cache: RwLock::new(None),
            test_keys: Mutex::new(None),
            unknown_kid_cooldown: Mutex::new(HashMap::new()),
        }
    }

    /// Production: `WORLD_JWKS_URL` (required; empty / missing → Err).
    pub fn from_env() -> Result<Self, String> {
        Self::from_url_str(std::env::var("WORLD_JWKS_URL").ok().as_deref())
    }

    /// Fail-closed parse of a JWKS URL (used by [`Self::from_env`]; testable without env).
    pub fn from_url_str(url: Option<&str>) -> Result<Self, String> {
        match url.map(str::trim).filter(|s| !s.is_empty()) {
            Some(u) => Ok(Self::new(u)),
            None => Err("WORLD_JWKS_URL unset/empty".into()),
        }
    }

    pub fn jwks_url(&self) -> &str {
        &self.jwks_url
    }

    pub fn install_keys_for_test(&self, keys: HashMap<String, DecodingKey>) {
        *self.test_keys.lock().expect("test_keys") = Some(keys);
    }

    fn fetch_jwks(&self) -> Result<HashMap<String, DecodingKey>, TicketVerifyError> {
        if let Some(keys) = self.test_keys.lock().expect("test_keys").clone() {
            return Ok(keys);
        }
        let body: serde_json::Value = ureq::get(&self.jwks_url)
            .call()
            .map_err(|_| TicketVerifyError::Jwt("jwks_fetch"))?
            .into_json()
            .map_err(|_| TicketVerifyError::Jwt("jwks_json"))?;
        let keys = body
            .get("keys")
            .and_then(|k| k.as_array())
            .ok_or(TicketVerifyError::Jwt("jwks_shape"))?;
        let mut map = HashMap::new();
        for k in keys {
            let kid = k
                .get("kid")
                .and_then(|v| v.as_str())
                .ok_or(TicketVerifyError::Jwt("jwks_kid"))?;
            let n = k
                .get("n")
                .and_then(|v| v.as_str())
                .ok_or(TicketVerifyError::Jwt("jwks_n"))?;
            let e = k
                .get("e")
                .and_then(|v| v.as_str())
                .ok_or(TicketVerifyError::Jwt("jwks_e"))?;
            let key = DecodingKey::from_rsa_components(n, e)
                .map_err(|_| TicketVerifyError::Jwt("jwks_rsa"))?;
            map.insert(kid.to_string(), key);
        }
        Ok(map)
    }

    fn decoding_key(&self, kid: &str) -> Result<DecodingKey, TicketVerifyError> {
        {
            let cache = self.cache.read().expect("jwks cache");
            if let Some(c) = cache.as_ref() {
                if c.fetched_at.elapsed() < self.soft_ttl {
                    if let Some(k) = c.keys.get(kid) {
                        return Ok(k.clone());
                    }
                }
                if c.fetched_at.elapsed() >= self.hard_ttl {
                    // fall through to refresh
                } else if let Some(k) = c.keys.get(kid) {
                    return Ok(k.clone());
                }
            }
        }

        {
            let cool = self.unknown_kid_cooldown.lock().expect("cooldown");
            if let Some(at) = cool.get(kid) {
                if at.elapsed() < Duration::from_secs(5) {
                    return Err(TicketVerifyError::Jwt("jwt_kid_unknown"));
                }
            }
        }

        let keys = self.fetch_jwks()?;
        let found = keys.get(kid).cloned();
        {
            let mut cache = self.cache.write().expect("jwks cache");
            *cache = Some(JwksCache {
                keys,
                fetched_at: Instant::now(),
            });
        }
        match found {
            Some(k) => Ok(k),
            None => {
                self.unknown_kid_cooldown
                    .lock()
                    .expect("cooldown")
                    .insert(kid.to_string(), Instant::now());
                Err(TicketVerifyError::Jwt("jwt_kid_unknown"))
            }
        }
    }
}

impl TicketVerifier for JwtTicketVerifier {
    fn verify_jwt(
        &self,
        token: &str,
        wt_endpoint: &str,
        now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        let header = decode_header(token).map_err(|_| TicketVerifyError::Jwt("jwt_header"))?;
        if header.alg != Algorithm::RS256 {
            return Err(TicketVerifyError::Jwt("jwt_alg"));
        }
        let kid = header
            .kid
            .ok_or(TicketVerifyError::Jwt("jwt_kid_missing"))?;
        let key = self.decoding_key(&kid)?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[self.issuer.as_str()]);
        // `aud` checked by validate_claims against wt_endpoint (normalized).
        validation.validate_aud = false;
        validation.validate_exp = false;

        let data = decode::<BTreeMap<String, Value>>(token, &key, &validation)
            .map_err(|_| TicketVerifyError::Jwt("jwt_sig"))?;
        let mut claims = data.claims;
        // Ensure aud is string for validate_claims when jsonwebtoken left it as Value.
        if let Some(Value::Array(arr)) = claims.get("aud").cloned() {
            if let Some(Value::String(s)) = arr.first() {
                claims.insert("aud".into(), Value::String(s.clone()));
            }
        }
        finish_claims(&claims, wt_endpoint, now_unix).map_err(TicketVerifyError::Claim)
    }
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
