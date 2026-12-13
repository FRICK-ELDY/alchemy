//! x0155: WebTransport ticket **claim** contract (design §6.1 / D4 / D12 / D19).
//!
//! # Guarantees
//! - Required claims: `aud`, `sub`, `room_id`, `wire_cap`, `role=guest`, `jti`, `exp`,
//!   `renewable_until` with **`renewable_until > exp`**.
//! - `aud` must equal the configured Gateway URI (`wt_endpoint`) after
//!   [`normalize_endpoint`]; the fixed string `alchemy-wt-gateway` is never a valid
//!   match against a real endpoint.
//! - Shared vectors under `testdata/wt_ticket/` (valid / missing / false `aud` / expired).
//!
//! # Non-guarantees
//! - JWT signature / JWKS verification (issuer / Gateway / relay-agent).
//! - Lease renew **runtime** (Gateway / Browser). Claim time mode
//!   [`ClaimTimeMode::WithinRenewable`] is the allocate-side contract for x015d.
//! - Gateway / Browser runtime.
//!
//! Does **not** bump `PROTOCOL_PIN` — claims are not peer protobuf wire.

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Catalog wall-clock used by time-sensitive vectors (`testdata/wt_ticket/vectors.json`).
pub const VECTOR_NOW_UNIX: i64 = 1_700_000_000;

/// Max `wire_cap` / `room_id` byte length (matches world Allocation / RoomId).
pub const WIRE_CAP_MAX_BYTES: usize = 64;

/// Reject reason aligned with `vectors.json` `reason` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    MissingClaim,
    AudMismatch,
    Expired,
    RenewableUntilNotAfterExp,
    RoleNotGuest,
    InvalidWireCap,
    InvalidRoomId,
    InvalidSub,
    InvalidJti,
    InvalidExp,
    InvalidSpkHash,
}

impl RejectReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingClaim => "missing_claim",
            Self::AudMismatch => "aud_mismatch",
            Self::Expired => "expired",
            Self::RenewableUntilNotAfterExp => "renewable_until_not_after_exp",
            Self::RoleNotGuest => "role_not_guest",
            Self::InvalidWireCap => "invalid_wire_cap",
            Self::InvalidRoomId => "invalid_room_id",
            Self::InvalidSub => "invalid_sub",
            Self::InvalidJti => "invalid_jti",
            Self::InvalidExp => "invalid_exp",
            Self::InvalidSpkHash => "invalid_spk_hash",
        }
    }
}

/// How [`validate_claims`] treats `exp` vs `renewable_until` against `now_unix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClaimTimeMode {
    /// Initial WT connect / first allocate: require `exp > now_unix`.
    #[default]
    FreshExp,
    /// Lease renew allocate (x015d): allow `exp <= now` when `now < renewable_until`.
    WithinRenewable,
}

/// Options for [`validate_claims`].
#[derive(Debug, Clone)]
pub struct ValidateOpts<'a> {
    /// Configured Gateway URI (`wt_endpoint`); compared to claim `aud` after normalize.
    pub wt_endpoint: &'a str,
    /// Unix seconds for time checks.
    pub now_unix: i64,
    /// Initial vs lease-renew freshness (default [`ClaimTimeMode::FreshExp`]).
    pub time_mode: ClaimTimeMode,
}

impl<'a> ValidateOpts<'a> {
    pub fn fresh(wt_endpoint: &'a str, now_unix: i64) -> Self {
        Self {
            wt_endpoint,
            now_unix,
            time_mode: ClaimTimeMode::FreshExp,
        }
    }

    pub fn within_renewable(wt_endpoint: &'a str, now_unix: i64) -> Self {
        Self {
            wt_endpoint,
            now_unix,
            time_mode: ClaimTimeMode::WithinRenewable,
        }
    }
}

/// Trim ASCII whitespace; strip **one** trailing `/` unless the value is exactly `/`.
pub fn normalize_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed != "/" && trimmed.ends_with('/') {
        trimmed[..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

/// `room_id` / `wire_cap` token charset (non-empty, ≤64, `[A-Za-z0-9_-]+`).
pub fn is_token_charset(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= WIRE_CAP_MAX_BYTES
        && s.bytes()
            .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

fn claim_str<'a>(claims: &'a BTreeMap<String, Value>, key: &str) -> Result<&'a str, RejectReason> {
    match claims.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) | None => Err(RejectReason::MissingClaim),
    }
}

fn claim_i64(claims: &BTreeMap<String, Value>, key: &str) -> Result<i64, RejectReason> {
    match claims.get(key) {
        Some(Value::Number(n)) => n.as_i64().ok_or(RejectReason::MissingClaim),
        Some(_) | None => Err(RejectReason::MissingClaim),
    }
}

/// Validate a WT ticket claim map against §6.1 + `wt_endpoint` / time opts.
pub fn validate_claims(
    claims: &BTreeMap<String, Value>,
    opts: &ValidateOpts<'_>,
) -> Result<(), RejectReason> {
    let aud = claim_str(claims, "aud")?;
    let sub = claim_str(claims, "sub")?;
    let room_id = claim_str(claims, "room_id")?;
    let wire_cap = claim_str(claims, "wire_cap")?;
    let role = claim_str(claims, "role")?;
    let jti = claim_str(claims, "jti")?;
    let exp = claim_i64(claims, "exp")?;
    let renewable_until = claim_i64(claims, "renewable_until")?;

    if sub.is_empty() {
        return Err(RejectReason::InvalidSub);
    }
    if jti.is_empty() || jti.contains('/') {
        return Err(RejectReason::InvalidJti);
    }
    if !is_token_charset(room_id) {
        return Err(RejectReason::InvalidRoomId);
    }
    if !is_token_charset(wire_cap) {
        return Err(RejectReason::InvalidWireCap);
    }
    if role != "guest" {
        return Err(RejectReason::RoleNotGuest);
    }

    let expected = normalize_endpoint(opts.wt_endpoint);
    if expected.is_empty() || normalize_endpoint(aud) != expected {
        return Err(RejectReason::AudMismatch);
    }

    if renewable_until <= exp {
        return Err(RejectReason::RenewableUntilNotAfterExp);
    }
    match opts.time_mode {
        ClaimTimeMode::FreshExp => {
            if exp <= opts.now_unix {
                return Err(RejectReason::Expired);
            }
        }
        ClaimTimeMode::WithinRenewable => {
            // Bus lease ceiling is renewable_until (D12); exp may already be past.
            if renewable_until <= opts.now_unix {
                return Err(RejectReason::Expired);
            }
        }
    }

    if let Some(spk) = claims.get("spk_hash") {
        match spk {
            Value::String(h) if is_sha256_hex(h) => {}
            _ => return Err(RejectReason::InvalidSpkHash),
        }
    }

    // `exp` must be a positive unix-ish bound (defense in depth vs zero/negative).
    if exp <= 0 {
        return Err(RejectReason::InvalidExp);
    }

    Ok(())
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Deserialize)]
struct VectorFile {
    now_unix: i64,
    wt_endpoint: String,
    vectors: Vec<VectorEntry>,
}

#[derive(Debug, Deserialize)]
struct VectorEntry {
    id: String,
    expect: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    wt_endpoint: Option<String>,
    claims: BTreeMap<String, Value>,
}

/// One entry from `testdata/wt_ticket/vectors.json` (Gateway / relay-agent consumers).
#[derive(Debug, Clone)]
pub struct SharedVector {
    pub id: String,
    pub expect_accept: bool,
    pub reason: Option<String>,
    pub wt_endpoint: String,
    pub now_unix: i64,
    pub claims: BTreeMap<String, Value>,
}

/// Load shared claim vectors (do **not** copy the JSON into other crates).
pub fn load_shared_vectors() -> Vec<SharedVector> {
    let raw = include_str!("../testdata/wt_ticket/vectors.json");
    let file: VectorFile = serde_json::from_str(raw).expect("wt_ticket vectors.json parse");
    assert_eq!(file.now_unix, VECTOR_NOW_UNIX);
    file.vectors
        .into_iter()
        .map(|v| {
            let endpoint = v.wt_endpoint.unwrap_or_else(|| file.wt_endpoint.clone());
            SharedVector {
                id: v.id,
                expect_accept: v.expect == "accept",
                reason: v.reason,
                wt_endpoint: endpoint,
                now_unix: file.now_unix,
                claims: v.claims,
            }
        })
        .collect()
}

/// Load and assert every entry in `testdata/wt_ticket/vectors.json`.
pub fn assert_shared_vectors() {
    for v in load_shared_vectors() {
        let opts = ValidateOpts::fresh(v.wt_endpoint.as_str(), v.now_unix);
        let result = validate_claims(&v.claims, &opts);
        if v.expect_accept {
            assert!(
                result.is_ok(),
                "vector {} expected accept, got {:?}",
                v.id,
                result
            );
        } else {
            let reason = v.reason.as_deref().expect("reject vector needs reason");
            match result {
                Err(r) => assert_eq!(r.as_str(), reason, "vector {} reason mismatch", v.id),
                Ok(()) => panic!("vector {} expected reject({})", v.id, reason),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_vectors() {
        assert_shared_vectors();
    }

    #[test]
    fn normalize_strips_one_trailing_slash() {
        assert_eq!(
            normalize_endpoint(" https://gateway.example/wt/ "),
            "https://gateway.example/wt"
        );
        // Exactly one slash stripped — double slash remains one trailing slash.
        assert_eq!(
            normalize_endpoint("https://gateway.example/wt//"),
            "https://gateway.example/wt/"
        );
        assert_eq!(normalize_endpoint("/"), "/");
    }

    #[test]
    fn rejects_bad_spk_hash_shape() {
        let mut claims = BTreeMap::new();
        for (k, v) in [
            ("aud", Value::String("https://gateway.example/wt".into())),
            ("sub", Value::String("u".into())),
            ("room_id", Value::String("demo-room".into())),
            ("wire_cap", Value::String("wirecap01abcdef".into())),
            ("role", Value::String("guest".into())),
            ("jti", Value::String("j".into())),
        ] {
            claims.insert(k.into(), v);
        }
        claims.insert("exp".into(), Value::from(VECTOR_NOW_UNIX + 300));
        claims.insert(
            "renewable_until".into(),
            Value::from(VECTOR_NOW_UNIX + 8 * 3600),
        );
        claims.insert("spk_hash".into(), Value::String("not-hex".into()));
        let opts = ValidateOpts::fresh("https://gateway.example/wt", VECTOR_NOW_UNIX);
        assert_eq!(
            validate_claims(&claims, &opts),
            Err(RejectReason::InvalidSpkHash)
        );
    }

    #[test]
    fn within_renewable_allows_past_exp_before_ceiling() {
        let mut claims = BTreeMap::new();
        for (k, v) in [
            ("aud", Value::String("https://gateway.example/wt".into())),
            ("sub", Value::String("u".into())),
            ("room_id", Value::String("demo-room".into())),
            ("wire_cap", Value::String("wirecap01abcdef".into())),
            ("role", Value::String("guest".into())),
            ("jti", Value::String("j".into())),
        ] {
            claims.insert(k.into(), v);
        }
        // exp already past; renewable_until still ahead (x015d allocate path).
        claims.insert("exp".into(), Value::from(VECTOR_NOW_UNIX + 300));
        claims.insert(
            "renewable_until".into(),
            Value::from(VECTOR_NOW_UNIX + 8 * 3600),
        );
        let past_exp = VECTOR_NOW_UNIX + 400;
        let fresh = ValidateOpts::fresh("https://gateway.example/wt", past_exp);
        assert_eq!(
            validate_claims(&claims, &fresh),
            Err(RejectReason::Expired)
        );
        let renew = ValidateOpts::within_renewable("https://gateway.example/wt", past_exp);
        assert!(validate_claims(&claims, &renew).is_ok());
        let after_ceiling = ValidateOpts::within_renewable(
            "https://gateway.example/wt",
            VECTOR_NOW_UNIX + 8 * 3600,
        );
        assert_eq!(
            validate_claims(&claims, &after_ceiling),
            Err(RejectReason::Expired)
        );
    }
}
