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
//! - Lease renewal execution ([x015d](../../.workspace/roadmap/slices/x015d-web-guest-lease-renewal.md)).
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

/// Options for [`validate_claims`].
#[derive(Debug, Clone)]
pub struct ValidateOpts<'a> {
    /// Configured Gateway URI (`wt_endpoint`); compared to claim `aud` after normalize.
    pub wt_endpoint: &'a str,
    /// Unix seconds for `exp` freshness (`exp > now_unix`).
    pub now_unix: i64,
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

    if exp <= opts.now_unix {
        return Err(RejectReason::Expired);
    }
    if renewable_until <= exp {
        return Err(RejectReason::RenewableUntilNotAfterExp);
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
        let opts = ValidateOpts {
            wt_endpoint: v.wt_endpoint.as_str(),
            now_unix: v.now_unix,
        };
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
        let opts = ValidateOpts {
            wt_endpoint: "https://gateway.example/wt",
            now_unix: VECTOR_NOW_UNIX,
        };
        assert_eq!(
            validate_claims(&claims, &opts),
            Err(RejectReason::InvalidSpkHash)
        );
    }
}
