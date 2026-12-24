//! A-side client HTTP helpers for federation catalog & external asset allowlist (s-1115 / s-1116).
//!
//! Guarantees:
//! - Queries only the currently connected site A's `/api/v1/federation/exhibits` (s-1115) and
//!   `/api/v1/federation/asset-authorities` (s-1116) using site A's Bearer token (never contacts
//!   remote site B directly and never sends site A credentials to site B).
//! - Enforces `redirects(0)`, a 3-second timeout, and bounded response body caps (64 KiB each).
//! - Sanitizes `title` and `operator_name` against control/BiDi characters, restricts
//!   `content_rating` to `"all_ages"`, validates `entry_endpoint` scheme/syntax, and validates
//!   every distributed `asset_authority` as `https` + public DNS host (`is_valid_public_dns_authority`).
//! - Treats HTTP 404 (older `world-server`) as an empty list so regular catalog browsing is
//!   never disrupted.
//!
//! Non-guarantees:
//! - Remote room admission or cross-operator authentication (handled by explicit connection
//!   switch + `s-965` / `s-966` / `s-1101` pre-connect verification).
//! - Direct blob fetching from external authorities (see `api::assets_fetch::external`).

#![forbid(unsafe_code)]

use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use crate::api::world::{sanitize_catalog_preview_text, CATALOG_DISPLAY_NAME_MAX_CHARS};

/// Maximum response body accepted from `GET /api/v1/federation/exhibits` (64 KiB).
pub const MAX_FEDERATED_EXHIBITS_BODY_BYTES: usize = 65_536;
/// Maximum exhibits retained for UI display per response.
pub const MAX_FEDERATED_EXHIBITS_UI_COUNT: usize = 20;
/// Maximum response body accepted from `GET /api/v1/federation/asset-authorities` (64 KiB).
pub const MAX_ALLOWED_ASSET_AUTHORITIES_BODY_BYTES: usize = 65_536;
/// Maximum approved external Assets authorities accepted per response (s-1116).
pub const MAX_ALLOWED_ASSET_AUTHORITIES_COUNT: usize = 64;
const FETCH_TIMEOUT: Duration = Duration::from_secs(3);

/// One operator-approved external Assets authority returned by site A's
/// `GET /api/v1/federation/asset-authorities` (s-1116).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowedAssetAuthority {
    /// Canonical lowercase public DNS authority (validated by `alchemy_protocol::is_valid_public_dns_authority`).
    pub authority: String,
    /// Allowed transport scheme (`"https"` only; fail-closed).
    pub scheme: String,
    /// Optional peer operator UUID from site A's federation ledger.
    pub operator_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AssetAuthoritiesEnvelope {
    authorities: Vec<RawAssetAuthority>,
}

#[derive(Debug, Deserialize)]
struct RawAssetAuthority {
    authority: String,
    scheme: String,
    #[serde(default)]
    operator_id: Option<String>,
}

/// One federated exhibit item returned by site A's `GET /api/v1/federation/exhibits` (s-1115).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FederatedExhibit {
    pub operator_id: String,
    pub operator_name: String,
    pub exhibit_id: String,
    pub title: String,
    pub entry_endpoint: String,
    pub content_rating: String,
    pub updated_at: String,
    pub expires_at: String,
}

#[derive(Debug, Deserialize)]
struct ExhibitsEnvelope {
    exhibits: Vec<RawFederatedExhibit>,
}

#[derive(Debug, Deserialize)]
struct RawFederatedExhibit {
    operator_id: String,
    operator_name: String,
    exhibit_id: String,
    title: String,
    entry_endpoint: String,
    content_rating: String,
    updated_at: String,
    expires_at: String,
}

/// Fetch cached federated exhibits from the currently connected `world_url` (site A).
pub fn list_federated_exhibits(
    world_url: &str,
    access_token: &str,
) -> Result<Vec<FederatedExhibit>, String> {
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/federation/exhibits");
    let authz = format!("Bearer {access_token}");
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(FETCH_TIMEOUT)
        .build();

    match agent
        .get(&url)
        .set("authorization", &authz)
        .set("accept", "application/json")
        .call()
    {
        Ok(resp) => {
            if resp.status() != 200 {
                return Err(format!("unexpected status={}", resp.status()));
            }
            let mut buf = Vec::new();
            let mut reader = resp
                .into_reader()
                .take((MAX_FEDERATED_EXHIBITS_BODY_BYTES + 1) as u64);
            reader
                .read_to_end(&mut buf)
                .map_err(|e| format!("read federated exhibits body: {e}"))?;
            parse_federated_exhibits_json(&buf)
        }
        Err(ureq::Error::Status(404, _)) => Ok(Vec::new()),
        Err(ureq::Error::Status(code, _)) => Err(format!("federated exhibits status={code}")),
        Err(err) => Err(format!("federated exhibits request failed: {err}")),
    }
}

/// Pure fail-closed parser & validator for `GET /api/v1/federation/exhibits` JSON bytes.
pub fn parse_federated_exhibits_json(raw: &[u8]) -> Result<Vec<FederatedExhibit>, String> {
    if raw.len() > MAX_FEDERATED_EXHIBITS_BODY_BYTES {
        return Err("federated exhibits body exceeded 64 KiB cap".into());
    }
    let envelope: ExhibitsEnvelope =
        serde_json::from_slice(raw).map_err(|e| format!("parse federated exhibits: {e}"))?;
    if envelope.exhibits.len() > MAX_FEDERATED_EXHIBITS_UI_COUNT {
        return Err("federated exhibits count exceeded 20-item cap".into());
    }

    let mut out = Vec::with_capacity(envelope.exhibits.len());
    for item in envelope.exhibits {
        if item.content_rating != "all_ages" {
            continue;
        }
        let operator_id = item.operator_id.trim();
        let exhibit_id = item.exhibit_id.trim();
        if operator_id.is_empty() || exhibit_id.is_empty() || exhibit_id.len() > 128 {
            continue;
        }
        let Some(operator_name) = sanitize_catalog_preview_text(
            Some(&item.operator_name),
            CATALOG_DISPLAY_NAME_MAX_CHARS,
        ) else {
            continue;
        };
        let Some(title) =
            sanitize_catalog_preview_text(Some(&item.title), CATALOG_DISPLAY_NAME_MAX_CHARS)
        else {
            continue;
        };
        let Some(entry_endpoint) = validate_entry_endpoint(&item.entry_endpoint) else {
            continue;
        };
        out.push(FederatedExhibit {
            operator_id: operator_id.to_string(),
            operator_name,
            exhibit_id: exhibit_id.to_string(),
            title,
            entry_endpoint,
            content_rating: "all_ages".into(),
            updated_at: item.updated_at.trim().to_string(),
            expires_at: item.expires_at.trim().to_string(),
        });
    }
    Ok(out)
}

/// Validates an exhibit `entry_endpoint` origin URL (no userinfo/query/fragment/control chars).
pub fn validate_entry_endpoint(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '@' | '?' | '#' | '\\'))
    {
        return None;
    }
    let (is_https, authority) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else {
        (false, trimmed.strip_prefix("http://")?)
    };
    if authority.is_empty() || authority.contains('/') {
        return None;
    }
    let (host, port_opt) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, Some(p)),
        _ => (authority, None),
    };
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    if let Some(p) = port_opt {
        let port: u16 = p.parse().ok()?;
        if port == 0 {
            return None;
        }
    }
    if !is_https && !matches!(host, "127.0.0.1" | "localhost") {
        return None;
    }
    Some(trimmed.to_string())
}

/// Fetch operator-approved external Assets authorities from connected `world_url` (site A, s-1116).
///
/// Treats HTTP 404 (older `world-server`) as an empty list so regular browsing is never blocked.
pub fn list_allowed_asset_authorities(
    world_url: &str,
    access_token: &str,
) -> Result<Vec<AllowedAssetAuthority>, String> {
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/federation/asset-authorities");
    let authz = format!("Bearer {access_token}");
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(FETCH_TIMEOUT)
        .build();

    match agent
        .get(&url)
        .set("authorization", &authz)
        .set("accept", "application/json")
        .call()
    {
        Ok(resp) => {
            if resp.status() != 200 {
                return Err(format!("unexpected status={}", resp.status()));
            }
            let mut buf = Vec::new();
            let mut reader = resp
                .into_reader()
                .take((MAX_ALLOWED_ASSET_AUTHORITIES_BODY_BYTES + 1) as u64);
            reader
                .read_to_end(&mut buf)
                .map_err(|e| format!("read allowed asset authorities body: {e}"))?;
            parse_allowed_asset_authorities_json(&buf)
        }
        Err(ureq::Error::Status(404, _)) => Ok(Vec::new()),
        Err(ureq::Error::Status(code, _)) => Err(format!("asset authorities status={code}")),
        Err(err) => Err(format!("asset authorities request failed: {err}")),
    }
}

/// Pure fail-closed parser & validator for `GET /api/v1/federation/asset-authorities` JSON (s-1116).
///
/// Drops any entry that is not a valid public DNS authority (`alchemy_protocol::is_valid_public_dns_authority`)
/// or whose scheme is not `"https"`, and deduplicates by canonical lowercase authority.
pub fn parse_allowed_asset_authorities_json(
    raw: &[u8],
) -> Result<Vec<AllowedAssetAuthority>, String> {
    if raw.len() > MAX_ALLOWED_ASSET_AUTHORITIES_BODY_BYTES {
        return Err("asset authorities body exceeded 64 KiB cap".into());
    }
    let envelope: AssetAuthoritiesEnvelope =
        serde_json::from_slice(raw).map_err(|e| format!("parse asset authorities: {e}"))?;
    if envelope.authorities.len() > MAX_ALLOWED_ASSET_AUTHORITIES_COUNT {
        return Err("asset authorities count exceeded 64-item cap".into());
    }

    let mut out: Vec<AllowedAssetAuthority> = Vec::with_capacity(envelope.authorities.len());
    for item in envelope.authorities {
        let authority = item.authority.trim().to_ascii_lowercase();
        let scheme = item.scheme.trim().to_ascii_lowercase();
        if scheme != "https" || !alchemy_protocol::is_valid_public_dns_authority(&authority) {
            continue;
        }
        if out.iter().any(|existing| existing.authority == authority) {
            continue;
        }
        let operator_id = item
            .operator_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty() && id.len() <= 64);
        out.push(AllowedAssetAuthority {
            authority,
            scheme,
            operator_id,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s1115_parses_valid_exhibits_and_filters_non_all_ages_and_bad_endpoints() {
        let json = br#"{
            "exhibits": [
                {
                    "operator_id": "22222222-2222-4222-8222-222222222222",
                    "operator_name": "Mori\tTown",
                    "exhibit_id": "lamp-01",
                    "title": "Lamp\nStudio\u202E",
                    "entry_endpoint": "https://mori.example/",
                    "content_rating": "all_ages",
                    "updated_at": "2026-12-25T00:00:00Z",
                    "expires_at": "2026-12-25T00:05:00Z"
                },
                {
                    "operator_id": "22222222-2222-4222-8222-222222222222",
                    "operator_name": "Mori Town",
                    "exhibit_id": "adult-01",
                    "title": "Adult Room",
                    "entry_endpoint": "https://mori.example",
                    "content_rating": "adult_social",
                    "updated_at": "2026-12-25T00:00:00Z",
                    "expires_at": "2026-12-25T00:05:00Z"
                },
                {
                    "operator_id": "22222222-2222-4222-8222-222222222222",
                    "operator_name": "Mori Town",
                    "exhibit_id": "bad-url",
                    "title": "Evil",
                    "entry_endpoint": "http://evil.example",
                    "content_rating": "all_ages",
                    "updated_at": "2026-12-25T00:00:00Z",
                    "expires_at": "2026-12-25T00:05:00Z"
                }
            ]
        }"#;

        let parsed = match parse_federated_exhibits_json(json) {
            Ok(v) => v,
            Err(e) => panic!("expected valid json, got error: {e}"),
        };
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].exhibit_id, "lamp-01");
        assert_eq!(parsed[0].operator_name, "Mori Town");
        assert_eq!(parsed[0].title, "Lamp Studio");
        assert_eq!(parsed[0].entry_endpoint, "https://mori.example");
    }

    #[test]
    fn s1115_rejects_oversized_body_and_too_many_exhibits() {
        let huge = vec![b' '; MAX_FEDERATED_EXHIBITS_BODY_BYTES + 1];
        assert!(parse_federated_exhibits_json(&huge).is_err());

        let items: Vec<serde_json::Value> = (0..21)
            .map(|i| {
                serde_json::json!({
                    "operator_id": "22222222-2222-4222-8222-222222222222",
                    "operator_name": "Mori",
                    "exhibit_id": format!("ex-{i}"),
                    "title": format!("Title {i}"),
                    "entry_endpoint": "https://mori.example",
                    "content_rating": "all_ages",
                    "updated_at": "2026-12-25T00:00:00Z",
                    "expires_at": "2026-12-25T00:05:00Z"
                })
            })
            .collect();
        let body = match serde_json::to_vec(&serde_json::json!({ "exhibits": items })) {
            Ok(b) => b,
            Err(e) => panic!("serialize test payload: {e}"),
        };
        assert!(parse_federated_exhibits_json(&body).is_err());
    }

    #[test]
    fn s1115_validate_entry_endpoint_accepts_https_and_loopback_http_only() {
        assert_eq!(
            validate_entry_endpoint("https://mori.example/").as_deref(),
            Some("https://mori.example")
        );
        assert_eq!(
            validate_entry_endpoint("http://127.0.0.1:4302").as_deref(),
            Some("http://127.0.0.1:4302")
        );
        assert!(validate_entry_endpoint("http://mori.example").is_none());
        assert!(validate_entry_endpoint("https://user:pass@mori.example").is_none());
        assert!(validate_entry_endpoint("https://mori.example/path").is_none());
        assert!(validate_entry_endpoint("https://mori.example?q=1").is_none());
        assert!(validate_entry_endpoint("https://:443").is_none());
        assert!(validate_entry_endpoint("https://mori.example:abc").is_none());
        assert!(validate_entry_endpoint("https://mori.example:0").is_none());
    }

    #[test]
    fn s1116_parse_allowed_asset_authorities_filters_private_ip_http_and_dedups() {
        let json = br#"{
            "authorities": [
                {"authority": "Assets.Mori.EXAMPLE", "scheme": "https", "operator_id": "22222222-2222-4222-8222-222222222222"},
                {"authority": "assets.mori.example", "scheme": "https", "operator_id": "22222222-2222-4222-8222-222222222222"},
                {"authority": "assets.http.example", "scheme": "http"},
                {"authority": "127.0.0.1", "scheme": "https"},
                {"authority": "192.168.1.5", "scheme": "https"},
                {"authority": "assets.local", "scheme": "https"},
                {"authority": "assets.localhost", "scheme": "https"},
                {"authority": "assets.internal", "scheme": "https"},
                {"authority": "assets.mori.example:443", "scheme": "https"}
            ]
        }"#;
        let parsed = match parse_allowed_asset_authorities_json(json) {
            Ok(v) => v,
            Err(e) => panic!("expected valid json, got error: {e}"),
        };
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].authority, "assets.mori.example");
        assert_eq!(parsed[0].scheme, "https");
        assert_eq!(
            parsed[0].operator_id.as_deref(),
            Some("22222222-2222-4222-8222-222222222222")
        );
    }

    #[test]
    fn s1116_parse_allowed_asset_authorities_rejects_oversized_body() {
        let huge = vec![b' '; MAX_ALLOWED_ASSET_AUTHORITIES_BODY_BYTES + 1];
        assert!(parse_allowed_asset_authorities_json(&huge).is_err());
    }
}
