//! Read JWT claims from payload without signature verification.
//!
//! Host verifies Room Token; client only needs `sub` / `jti` for Presence and liveliness.

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use crate::prefs::content_rating::AgeTier;

#[derive(Debug, Deserialize)]
struct ClaimsSub {
    sub: String,
}

#[derive(Debug, Deserialize)]
struct ClaimsSubJti {
    sub: String,
    jti: String,
}

/// Decode JWT payload and return `sub`. Does **not** verify the signature.
pub fn sub_unverified(token: &str) -> Result<String> {
    let claims: ClaimsSub = payload_unverified(token)?;
    if claims.sub.is_empty() {
        bail!("JWT sub is empty");
    }
    Ok(claims.sub)
}

#[derive(Debug, Deserialize)]
struct ClaimsAgeTier {
    #[serde(default)]
    age_tier: Option<String>,
}

/// Decode JWT payload and return the `age_tier` bucket (x0148). Does **not** verify the signature.
///
/// Fail-closed: only the exact claim `"adult"` yields [`AgeTier::Adult`]; a malformed token,
/// missing / unknown claim, or non-string claim all read as [`AgeTier::Minor`]. UI hint only —
/// the world AccessGate (x0146) is the enforcement point.
pub fn age_tier_unverified(token: &str) -> AgeTier {
    match payload_unverified::<ClaimsAgeTier>(token) {
        Ok(c) => AgeTier::from_claim(c.age_tier.as_deref()),
        Err(_) => AgeTier::Minor,
    }
}

/// Decode JWT payload and return `(sub, jti)` for liveliness binding (x0022).
pub fn sub_jti_unverified(token: &str) -> Result<(String, String)> {
    let claims: ClaimsSubJti = payload_unverified(token)?;
    if claims.sub.is_empty() {
        bail!("JWT sub is empty");
    }
    if claims.jti.is_empty() {
        bail!("JWT jti is empty");
    }
    if claims.sub.contains('/') || claims.jti.contains('/') {
        bail!("JWT sub/jti must not contain '/'");
    }
    Ok((claims.sub, claims.jti))
}

fn payload_unverified<T: for<'de> Deserialize<'de>>(token: &str) -> Result<T> {
    let mut parts = token.split('.');
    let _header = parts.next().context("JWT missing header")?;
    let payload_b64 = parts.next().context("JWT missing payload")?;
    if parts.next().is_none() {
        bail!("JWT missing signature segment");
    }
    let json = base64url_decode(payload_b64).context("JWT payload base64")?;
    serde_json::from_slice(&json).context("JWT payload JSON")
}

fn base64url_decode(input: &str) -> Result<Vec<u8>> {
    let mut s = input.replace('-', "+").replace('_', "/");
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    base64_std_decode(&s)
}

fn base64_std_decode(input: &str) -> Result<Vec<u8>> {
    const TABLE: &[u8; 128] = &{
        let mut t = [0xffu8; 128];
        let mut i = 0u8;
        while i < 26 {
            t[(b'A' + i) as usize] = i;
            t[(b'a' + i) as usize] = 26 + i;
            i += 1;
        }
        i = 0;
        while i < 10 {
            t[(b'0' + i) as usize] = 52 + i;
            i += 1;
        }
        t[b'+' as usize] = 62;
        t[b'/' as usize] = 63;
        t
    };

    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for &c in bytes {
        if c == b'=' {
            break;
        }
        if c as usize >= TABLE.len() || TABLE[c as usize] == 0xff {
            bail!("invalid base64 byte 0x{c:02x}");
        }
        buf = (buf << 6) | u32::from(TABLE[c as usize]);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_known_payload() {
        // {"sub":"user-1"} — header/sig are dummy
        let token = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ1c2VyLTEifQ.sig";
        assert_eq!(sub_unverified(token).unwrap(), "user-1");
    }

    #[test]
    fn decodes_sub_and_jti() {
        // {"sub":"user-1","jti":"tok-9"}
        let token = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ1c2VyLTEiLCJqdGkiOiJ0b2stOSJ9.sig";
        let (sub, jti) = sub_jti_unverified(token).unwrap();
        assert_eq!(sub, "user-1");
        assert_eq!(jti, "tok-9");
    }

    fn token_with_payload(payload_b64: &str) -> String {
        format!("eyJhbGciOiJub25lIn0.{payload_b64}.sig")
    }

    #[test]
    fn age_tier_adult_only_for_exact_claim() {
        // {"sub":"u","age_tier":"adult"}
        let adult = token_with_payload("eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJhZHVsdCJ9");
        assert_eq!(age_tier_unverified(&adult), AgeTier::Adult);
        // {"sub":"u","age_tier":"minor"}
        let minor = token_with_payload("eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJtaW5vciJ9");
        assert_eq!(age_tier_unverified(&minor), AgeTier::Minor);
        // {"sub":"u","age_tier":"Adult"} — case-sensitive like world `AgeTier`
        let cased = token_with_payload("eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJBZHVsdCJ9");
        assert_eq!(age_tier_unverified(&cased), AgeTier::Minor);
    }

    #[test]
    fn age_tier_missing_or_malformed_is_minor() {
        // {"sub":"u"}
        let missing = token_with_payload("eyJzdWIiOiJ1In0");
        assert_eq!(age_tier_unverified(&missing), AgeTier::Minor);
        // {"sub":"u","age_tier":1} — non-string claim
        let wrong_type = token_with_payload("eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOjF9");
        assert_eq!(age_tier_unverified(&wrong_type), AgeTier::Minor);
        assert_eq!(age_tier_unverified("not-a-jwt"), AgeTier::Minor);
        assert_eq!(age_tier_unverified(""), AgeTier::Minor);
    }
}
