//! A-side client HTTP helper for fetching cached federated exhibits (s-1115).
//!
//! Guarantees:
//! - Queries only the currently connected site A's `GET /api/v1/federation/exhibits` using
//!   site A's Bearer token (never contacts remote site B directly and never sends site A
//!   credentials to site B).
//! - Enforces `redirects(0)`, a 3-second timeout, and a 64 KiB response body cap.
//! - Sanitizes `title` and `operator_name` against control/BiDi characters, restricts
//!   `content_rating` to `"all_ages"`, and validates `entry_endpoint` scheme/syntax before
//!   exposing any row to MainHub UI.
//! - Treats HTTP 404 (older `world-server`) as an empty list so regular catalog browsing is
//!   never disrupted.
//!
//! Non-guarantees:
//! - Remote room admission or cross-operator authentication (handled by explicit connection
//!   switch + `s-965` / `s-966` / `s-1101` pre-connect verification).

#![forbid(unsafe_code)]

use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use crate::api::world::{sanitize_catalog_preview_text, CATALOG_DISPLAY_NAME_MAX_CHARS};

/// Maximum response body accepted from `GET /api/v1/federation/exhibits` (64 KiB).
pub const MAX_FEDERATED_EXHIBITS_BODY_BYTES: usize = 65_536;
/// Maximum exhibits retained for UI display per response.
pub const MAX_FEDERATED_EXHIBITS_UI_COUNT: usize = 20;
const FETCH_TIMEOUT: Duration = Duration::from_secs(3);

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
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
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
}
