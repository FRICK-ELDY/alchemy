//! Fail-closed external `alch://<authority>/blob/<64-hex>` resolution and credential-free
//! HTTP fetch (s-1116).
//!
//! Guarantees:
//! - Only authorities explicitly listed in the operator-approved allowlist (`scheme == "https"`
//!   and valid public DNS authority) are resolved as [`AssetUriTarget::ExternalAllowed`].
//!   Unlisted authorities, private networks, IP literals, ports, and reserved TLDs fail closed
//!   with zero HTTP requests.
//! - External blob fetches use a dedicated [`ureq::Agent`] with `redirects(0)` and structurally
//!   omit connected-site User Bearer `Authorization` and `Cookie` headers (cannot accept an
//!   `auth_token` parameter).
//! - Rejects any non-200 HTTP status (including 301/302/303/307/308 redirects), enforces
//!   [`MAX_INPUT_BYTES`] / [`AssetDecodeBudget`] input caps, and verifies `blake3` integrity
//!   before returning bytes to mesh/texture decoders.
//!
//! Non-guarantees:
//! - Following 302 redirects to external R2/S3 presigned URLs.
//! - Uploading blobs to external authorities, granting external users, or Market License Tokens.

#![forbid(unsafe_code)]

use std::io::Read;

use crate::api::federation::AllowedAssetAuthority;
use crate::asset_decode_budget::{AssetDecodeBudget, MAX_INPUT_BYTES};
use crate::mesh::verify_blake3;

use super::{asset_uri_authority_allowed, ASSETS_HTTP_CONNECT_TIMEOUT, ASSETS_HTTP_READ_TIMEOUT};

/// Classified failure reason for credential-free external blob fetches (s-1116).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExternalFetchError {
    /// Non-HTTPS base URL, transport error, or non-200 status (including blocked redirects).
    Http(String),
    /// Payload exceeded [`MAX_INPUT_BYTES`].
    InputTooLarge { actual: usize, max: usize },
    /// Downloaded bytes did not match the expected `blake3` hex digest.
    Blake3Mismatch,
}

impl std::fmt::Display for ExternalFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(msg) => write!(f, "external blob HTTP failed: {msg}"),
            Self::InputTooLarge { actual, max } => {
                write!(
                    f,
                    "external blob input {actual} bytes exceeds budget {max} bytes"
                )
            }
            Self::Blake3Mismatch => f.write_str("external blob blake3 digest mismatch"),
        }
    }
}

impl std::error::Error for ExternalFetchError {}

/// Resolved fetch target for a validated `alch://` blob URI (s-1116).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AssetUriTarget {
    /// Relative `alch:///blob/<hex>` or explicit authority matching connected `assets_url`.
    /// Uses connected-site authentication (`Authorization: Bearer`) and existing redirect policy.
    ConnectedAssets { blake3_hex: String },
    /// Operator-approved external authority (`https://<authority>/api/v1/blobs/<hex>`).
    /// Must use [`fetch_external_blob_bytes`] (no User Bearer `Authorization`, `redirects(0)`).
    ExternalAllowed {
        authority: String,
        base_url: String,
        blake3_hex: String,
    },
}

/// Resolve an `alch://` URI against connected `assets_url` and the operator-approved
/// external authority allowlist (s-1116).
///
/// Fails closed with `Err(...)` (zero HTTP traffic) if the URI is empty, malformed, or
/// targets an authority that matches neither `connected_assets_url` nor an active `https`
/// entry in `allowed_external`.
pub(crate) fn resolve_asset_uri_target(
    uri: &str,
    connected_assets_url: &str,
    allowed_external: &[AllowedAssetAuthority],
) -> Result<AssetUriTarget, String> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err("empty URI".into());
    }
    match alchemy_protocol::parse_asset_uri(trimmed) {
        Ok(alchemy_protocol::AssetUriRef::Blob {
            authority,
            blake3_hex,
        }) => {
            let blake3_hex = blake3_hex.to_ascii_lowercase();
            if asset_uri_authority_allowed(authority, connected_assets_url) {
                return Ok(AssetUriTarget::ConnectedAssets { blake3_hex });
            }
            let Some(raw_auth) = authority else {
                return Err("empty authority rejected".into());
            };
            let auth_lower = raw_auth.to_ascii_lowercase();
            if !alchemy_protocol::is_valid_public_dns_authority(&auth_lower) {
                return Err(format!(
                    "authority `{raw_auth}` is not a valid public DNS host"
                ));
            }
            let allowed = allowed_external.iter().any(|entry| {
                entry.scheme.eq_ignore_ascii_case("https")
                    && entry.authority.eq_ignore_ascii_case(&auth_lower)
                    && alchemy_protocol::is_valid_public_dns_authority(&entry.authority)
            });
            if !allowed {
                return Err(format!("authority `{raw_auth}` is not permitted"));
            }
            Ok(AssetUriTarget::ExternalAllowed {
                base_url: format!("https://{auth_lower}"),
                authority: auth_lower,
                blake3_hex,
            })
        }
        Ok(alchemy_protocol::AssetUriRef::Empty) => Err("empty asset URI".into()),
        Err(err) => Err(err.to_string()),
    }
}

fn external_assets_http_agent() -> ureq::Agent {
    // s-1116: redirects(0) structurally blocks 302 SSRF pivots to private networks or
    // unapproved external hosts (e.g. third-party R2 presigned URLs).
    ureq::AgentBuilder::new()
        .timeout_connect(ASSETS_HTTP_CONNECT_TIMEOUT)
        .timeout_read(ASSETS_HTTP_READ_TIMEOUT)
        .redirects(0)
        .build()
}

/// Fetch and BLAKE3-verify one blob from an approved external Assets authority (s-1116).
///
/// Structurally requires an `https://` base URL, omits connected-site User Bearer
/// `Authorization` and `Cookie` headers, enforces `redirects(0)` (rejects all non-200
/// statuses including 302), bounds input size to [`MAX_INPUT_BYTES`], and checks `blake3`
/// before returning bytes.
pub(crate) fn fetch_external_blob_bytes(
    base_url: &str,
    blake3_hex: &str,
    place_read: Option<&str>,
) -> Result<Vec<u8>, ExternalFetchError> {
    let base = base_url.trim().trim_end_matches('/');
    let Some(host) = base.strip_prefix("https://") else {
        return Err(ExternalFetchError::Http(format!(
            "external blob base URL must use https:// (got `{base}`)"
        )));
    };
    if !alchemy_protocol::is_valid_public_dns_authority(host) {
        return Err(ExternalFetchError::Http(format!(
            "external blob base URL host `{host}` is not a valid public DNS authority"
        )));
    }
    let clean_hash = blake3_hex.trim();
    if clean_hash.len() != 64 || !clean_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ExternalFetchError::Http(format!(
            "invalid blake3 hex `{blake3_hex}`"
        )));
    }
    fetch_external_blob_bytes_inner(base, clean_hash, place_read)
}

fn fetch_external_blob_bytes_inner(
    base_url: &str,
    blake3_hex: &str,
    place_read: Option<&str>,
) -> Result<Vec<u8>, ExternalFetchError> {
    let base = base_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/blobs/{blake3_hex}");
    let mut req = external_assets_http_agent().get(&url);
    if let Some(token) = place_read.filter(|t| !t.trim().is_empty()) {
        req = req.set("x-alchemy-place-read", token);
    }
    let resp = req
        .call()
        .map_err(|e| ExternalFetchError::Http(e.to_string()))?;
    if resp.status() != 200 {
        return Err(ExternalFetchError::Http(format!(
            "external assets blob rejected HTTP status {} (redirects disabled)",
            resp.status()
        )));
    }
    let mut limited = resp
        .into_reader()
        .take((MAX_INPUT_BYTES as u64).saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|e| ExternalFetchError::Http(format!("read body: {e}")))?;
    let budget = AssetDecodeBudget::standard();
    if bytes.len() > budget.max_input_bytes {
        return Err(ExternalFetchError::InputTooLarge {
            actual: bytes.len(),
            max: budget.max_input_bytes,
        });
    }
    verify_blake3(&bytes, blake3_hex).map_err(|_| ExternalFetchError::Blake3Mismatch)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    const SAMPLE_HASH: &str = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

    fn spawn_capture_server(
        response: Vec<u8>,
    ) -> Result<(String, thread::JoinHandle<String>), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let handle = thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return String::new();
            };
            let mut raw_headers = String::new();
            let mut reader = BufReader::new(&stream);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        raw_headers.push_str(&line);
                        if line == "\r\n" || line == "\n" {
                            break;
                        }
                    }
                }
            }
            let _ = stream.write_all(&response);
            let _ = stream.flush();
            raw_headers
        });
        Ok((base_url, handle))
    }

    #[test]
    fn s1116_resolve_target_allows_connected_and_allowlisted_https_only() {
        let allowlist = vec![AllowedAssetAuthority {
            authority: "assets.mori.example".into(),
            scheme: "https".into(),
            operator_id: None,
        }];

        // 1. Relative URI -> ConnectedAssets
        let rel = format!("alch:///blob/{SAMPLE_HASH}");
        assert_eq!(
            resolve_asset_uri_target(&rel, "https://assets.ao.example", &allowlist),
            Ok(AssetUriTarget::ConnectedAssets {
                blake3_hex: SAMPLE_HASH.into(),
            })
        );

        // 2. Connected host -> ConnectedAssets
        let connected = format!("alch://ASSETS.AO.EXAMPLE/blob/{SAMPLE_HASH}");
        assert_eq!(
            resolve_asset_uri_target(&connected, "https://assets.ao.example", &allowlist),
            Ok(AssetUriTarget::ConnectedAssets {
                blake3_hex: SAMPLE_HASH.into(),
            })
        );

        // 3. Allowlisted external host -> ExternalAllowed (https)
        let allowed = format!("alch://Assets.Mori.Example/blob/{SAMPLE_HASH}");
        assert_eq!(
            resolve_asset_uri_target(&allowed, "https://assets.ao.example", &allowlist),
            Ok(AssetUriTarget::ExternalAllowed {
                authority: "assets.mori.example".into(),
                base_url: "https://assets.mori.example".into(),
                blake3_hex: SAMPLE_HASH.into(),
            })
        );

        // 4. Unlisted external host -> rejected with zero HTTP
        let unlisted = format!("alch://evil.example.org/blob/{SAMPLE_HASH}");
        assert!(
            resolve_asset_uri_target(&unlisted, "https://assets.ao.example", &allowlist).is_err()
        );

        // 5. Private / IP / reserved TLD even if injected into allowlist -> rejected
        let poisoned = vec![
            AllowedAssetAuthority {
                authority: "127.0.0.1".into(),
                scheme: "https".into(),
                operator_id: None,
            },
            AllowedAssetAuthority {
                authority: "assets.mori.example".into(),
                scheme: "http".into(),
                operator_id: None,
            },
        ];
        assert!(
            resolve_asset_uri_target(&allowed, "https://assets.ao.example", &poisoned).is_err()
        );
        let ip_uri = format!("alch://127.0.0.1/blob/{SAMPLE_HASH}");
        assert!(resolve_asset_uri_target(&ip_uri, "https://assets.ao.example", &poisoned).is_err());
    }

    #[test]
    fn s1116_public_external_fetch_rejects_non_https_private_host_and_bad_hash() {
        assert!(matches!(
            fetch_external_blob_bytes("http://assets.mori.example", SAMPLE_HASH, None),
            Err(ExternalFetchError::Http(_))
        ));
        assert!(matches!(
            fetch_external_blob_bytes("https://127.0.0.1", SAMPLE_HASH, None),
            Err(ExternalFetchError::Http(_))
        ));
        assert!(matches!(
            fetch_external_blob_bytes("https://assets.mori.example", "../secret", None),
            Err(ExternalFetchError::Http(_))
        ));
    }

    #[test]
    fn s1116_external_fetch_omits_authorization_and_cookie_and_verifies_blake3(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let payload = b"federated-glb-or-png-bytes";
        let expected_hash = crate::mesh::blake3_hex(payload);
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        )
        .into_bytes();
        resp.extend_from_slice(payload);

        // Without PlaceRead
        let (base_url, handle) = spawn_capture_server(resp.clone())?;
        let fetched = fetch_external_blob_bytes_inner(&base_url, &expected_hash, None)?;
        assert_eq!(fetched, payload);

        let captured = handle
            .join()
            .map_err(|_| std::io::Error::other("server thread panicked"))?;
        let lower = captured.to_ascii_lowercase();
        assert!(
            !lower.contains("\nauthorization:") && !lower.starts_with("authorization:"),
            "external request must never contain Authorization header: {captured}"
        );
        assert!(
            !lower.contains("\ncookie:") && !lower.starts_with("cookie:"),
            "external request must never contain Cookie header: {captured}"
        );

        // With PlaceRead: only x-alchemy-place-read is sent; Authorization / Cookie remain absent
        let (base_url_pr, handle_pr) = spawn_capture_server(resp)?;
        let fetched_pr = fetch_external_blob_bytes_inner(
            &base_url_pr,
            &expected_hash,
            Some("dummy-place-read"),
        )?;
        assert_eq!(fetched_pr, payload);

        let captured_pr = handle_pr
            .join()
            .map_err(|_| std::io::Error::other("server thread panicked"))?;
        let lower_pr = captured_pr.to_ascii_lowercase();
        assert!(
            lower_pr.contains("x-alchemy-place-read: dummy-place-read"),
            "expected x-alchemy-place-read header: {captured_pr}"
        );
        assert!(
            !lower_pr.contains("\nauthorization:") && !lower_pr.starts_with("authorization:"),
            "external PlaceRead request must never contain Authorization header: {captured_pr}"
        );
        assert!(
            !lower_pr.contains("\ncookie:") && !lower_pr.starts_with("cookie:"),
            "external PlaceRead request must never contain Cookie header: {captured_pr}"
        );
        Ok(())
    }

    #[test]
    fn s1116_external_fetch_rejects_tampered_blake3() -> Result<(), Box<dyn std::error::Error>> {
        let payload = b"tampered-bytes";
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        )
        .into_bytes();
        resp.extend_from_slice(payload);

        let (base_url, handle) = spawn_capture_server(resp)?;
        let res = fetch_external_blob_bytes_inner(&base_url, SAMPLE_HASH, None);
        assert_eq!(res, Err(ExternalFetchError::Blake3Mismatch));
        let _ = handle.join();
        Ok(())
    }

    #[test]
    fn s1116_external_fetch_blocks_302_redirect_to_private_host(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Trap server representing an internal/private host that must never be contacted.
        let trap_listener = TcpListener::bind("127.0.0.1:0")?;
        trap_listener.set_nonblocking(true)?;
        let trap_addr = trap_listener.local_addr()?;
        let trap_hits = Arc::new(AtomicUsize::new(0));
        let trap_hits_bg = Arc::clone(&trap_hits);
        let trap_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let trap_done_bg = Arc::clone(&trap_done);

        let trap_thread = thread::spawn(move || {
            while !trap_done_bg.load(Ordering::Relaxed) {
                if trap_listener.accept().is_ok() {
                    trap_hits_bg.fetch_add(1, Ordering::SeqCst);
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
        });

        let redirect_resp = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{trap_addr}/internal-secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        let (base_url, handle) = spawn_capture_server(redirect_resp)?;

        let res = fetch_external_blob_bytes_inner(&base_url, SAMPLE_HASH, None);
        assert!(matches!(res, Err(ExternalFetchError::Http(_))));

        let _ = handle.join();
        thread::sleep(std::time::Duration::from_millis(30));
        trap_done.store(true, Ordering::Relaxed);
        let _ = trap_thread.join();

        assert_eq!(
            trap_hits.load(Ordering::SeqCst),
            0,
            "redirect target on private network must receive zero connections"
        );
        Ok(())
    }
}
