//! Assets HTTP / blob / mesh helpers.
//!
//! **Wired:**
//! - Boot / MainHub: empty shell via [`crate::mesh::empty_shell_mesh`] (not this module)
//! - Join remount: [`load_auth_mesh`] + [`try_place_read_for_mesh`] from `room` mesh-remount worker (x007d)
//! - Unauthenticated Coin fixture: [`load_unauth_home_mesh`] (debug / seed tooling; not MainHub boot)
//!
//! **Helper contract when called** ([`load_auth_mesh`]):
//! - Assets GET (Grant or PlaceRead, x006c): connect/read timeout; failure → error placeholder
//!   + dash status (not Coin fixture)
//! - Fixture fallback only with debug build + `ALCHEMY_ALLOW_FIXTURE_FALLBACK` (x0048 / P3-3)
//! - Verifies blake3 before GLB decode (mismatch → placeholder / debug fixture)
//!
//! Non-guarantees: cancel mid-stream beyond HTTP timeout; Manifest subscription
//! (see `bus::manifest`); retry/backoff on download failure.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

mod external;
mod texture;
mod thumbnail;
pub(crate) use external::{resolve_asset_uri_target, AssetUriTarget};
pub(crate) use texture::fetch_texture2d_rgba_checked_with_allowlist;
pub(crate) use thumbnail::{
    fetch_catalog_thumbnail_rgba_checked, validate_catalog_thumbnail_uri, ThumbnailFetchError,
    THUMBNAIL_TILE_RGBA_BYTES, THUMBNAIL_TILE_SIZE,
};

use crate::api::federation::AllowedAssetAuthority;
use crate::api::operator::AssetsOperatorGate;

use crate::asset_decode_budget::{AssetDecodeBudget, MAX_INPUT_BYTES};
use crate::mesh::{
    blake3_hex, load_mesh_from_glb, placeholder_error_mesh, verify_blake3, CpuMesh, COIN_BLAKE3_HEX,
};
use crate::place_read;
use crate::scene::SharedState;

/// Assets blob GET: connect bound (hung TCP / dead assets).
pub(super) const ASSETS_HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Assets blob GET: read bound (cancels stalled body / R2 transfer — x0048).
pub(super) const ASSETS_HTTP_READ_TIMEOUT: Duration = Duration::from_secs(30);

fn assets_http_agent() -> ureq::Agent {
    // Follow 302 → R2 presigned GET (x001d). ureq strips Authorization on cross-host redirect.
    // `timeout_read` is per-read / idle stall (not a wall-clock cap on chunked transfer).
    // Hung connect or stalled body is cancelled; cooperative mid-stream cancel is non-goal.
    ureq::AgentBuilder::new()
        .timeout_connect(ASSETS_HTTP_CONNECT_TIMEOUT)
        .timeout_read(ASSETS_HTTP_READ_TIMEOUT)
        .redirects(5)
        .build()
}

/// Short Home-facing line (top-level `Display` only — full chain stays in logs).
fn asset_status_line(kind: &str, err: &anyhow::Error) -> String {
    format!("{kind} — placeholder ({err})")
}

fn try_coin_fixture_mesh() -> Result<CpuMesh> {
    let fixture = load_fixture_bytes()?;
    verify_blake3(&fixture, COIN_BLAKE3_HEX).context("fixture blake3")?;
    load_mesh_from_glb(&fixture).context("decode fixture GLB")
}

fn placeholder_from_err(kind: &str, err: &anyhow::Error) -> AuthMeshLoad {
    let status = asset_status_line(kind, err);
    log::error!("{status}; detail={err:#}");
    AuthMeshLoad::Placeholder {
        mesh: placeholder_error_mesh(),
        status,
    }
}

fn fetch_blob_bytes(
    assets_url: &str,
    blake3: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> Result<Vec<u8>> {
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/blobs/{blake3}");
    let authz = format!("Bearer {auth_token}");
    let mut req = assets_http_agent().get(&url).set("authorization", &authz);
    if let Some(token) = place_read.filter(|t| !t.is_empty()) {
        req = req.set("x-alchemy-place-read", token);
    }
    let resp = req.call().context("assets blob download failed")?;
    // x0085: stop reading past decode input budget (OOM / zip-bomb body).
    let mut limited = resp
        .into_reader()
        .take((MAX_INPUT_BYTES as u64).saturating_add(1));
    let mut bytes = Vec::new();
    limited.read_to_end(&mut bytes).context("read blob body")?;
    AssetDecodeBudget::standard()
        .check_input_bytes(bytes.len())
        .context("blob exceeds GLB decode input budget")?;
    Ok(bytes)
}

/// Debug-only Coin fixture escape hatch (x003c / x0048). Release never returns true.
fn fixture_fallback_allowed() -> bool {
    cfg!(debug_assertions) && std::env::var_os("ALCHEMY_ALLOW_FIXTURE_FALLBACK").is_some()
}

fn load_blob_bytes(
    assets_url: &str,
    blake3: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> Result<Vec<u8>> {
    match fetch_blob_bytes(assets_url, blake3, auth_token, place_read) {
        Ok(bytes) => {
            log::info!(
                "downloaded blob via assets GET ({} bytes, blake3={}; may follow R2 redirect)",
                bytes.len(),
                blake3_hex(&bytes)
            );
            Ok(bytes)
        }
        Err(err) => {
            // x003c / x0048: Grant/PlaceRead path requires assets. Fixture is debug-only escape hatch.
            if fixture_fallback_allowed() {
                log::warn!(
                    "assets download failed ({err:#}); ALCHEMY_ALLOW_FIXTURE_FALLBACK → fixture"
                );
                return load_fixture_bytes();
            }
            Err(err).context(
                "assets blob download required (Grant or PlaceRead; upload demo coin / ensure CAS; debug: ALCHEMY_ALLOW_FIXTURE_FALLBACK=1)",
            )
        }
    }
}

/// Authenticated mesh resolution: assets GET success, debug fixture, or error placeholder.
pub(crate) enum AuthMeshLoad {
    Ready(CpuMesh),
    /// Distinct cube + dash status — never Coin fixture (x0048).
    Placeholder {
        mesh: CpuMesh,
        status: String,
    },
}

fn debug_fixture_or_placeholder(kind: &str, err: &anyhow::Error) -> AuthMeshLoad {
    if fixture_fallback_allowed() {
        log::warn!("{kind} ({err:#}); ALCHEMY_ALLOW_FIXTURE_FALLBACK → fixture");
        match try_coin_fixture_mesh() {
            Ok(mesh) => AuthMeshLoad::Ready(mesh),
            Err(fix_err) => {
                placeholder_from_err(&format!("{kind}; fixture fallback failed"), &fix_err)
            }
        }
    } else {
        placeholder_from_err(kind, err)
    }
}

/// Extract the ASCII hostname from an `http://` or `https://` base URL (fail-closed).
///
/// Rejects embedded credentials (`@`), non-HTTP(S) schemes, malformed ports, trailing garbage
/// after bracketed IPv6 literals, and empty hostnames so an unexpected `assets_url` format can
/// never accidentally match an external `alch://` authority.
fn extract_http_url_host(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")?;
    let scheme = &url[..scheme_end];
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let rest = &url[scheme_end + 3..];
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed.find(']')?;
        let host = &bracketed[..end];
        let after = &bracketed[end + 1..];
        let port_ok = after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        return (!host.is_empty() && port_ok).then_some(host);
    }
    match authority.split_once(':') {
        Some((host, port)) => {
            if host.is_empty() || port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(host)
        }
        None => Some(authority),
    }
}

/// Fail-closed authority gate for `alch://` Asset URIs (s-814).
///
/// - `None` (relative `alch:///blob/<blake3>`) is always allowed and resolves against the
///   connected `assets_url`.
/// - `Some(authority)` is allowed **only** when it matches the connected `assets_url` host
///   case-insensitively (no implicit cross-origin HTTP GET, preventing Bearer leakage and
///   IP-grabber probes to attacker-controlled domains).
pub(crate) fn asset_uri_authority_allowed(authority: Option<&str>, assets_url: &str) -> bool {
    match authority {
        None => true,
        Some(auth) => extract_http_url_host(assets_url)
            .is_some_and(|connected_host| auth.eq_ignore_ascii_case(connected_host)),
    }
}

/// Authenticated `StaticMesh` `alch://` URI download gated by [`AssetsOperatorGate`] (s-1101).
///
/// Fails closed with zero HTTP requests when the runtime Assets operator gate blocks Bearer sends
/// or when the URI targets an unapproved external authority.
#[cfg(test)]
pub(crate) fn load_auth_mesh_for_asset_uri_checked(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    uri: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> AuthMeshLoad {
    load_auth_mesh_for_asset_uri_checked_with_allowlist(
        gate,
        assets_url,
        &[],
        uri,
        auth_token,
        place_read,
    )
}

/// `StaticMesh` `alch://` URI download supporting both connected `assets_url` (authenticated)
/// and operator-approved external authorities (credential-free, `redirects(0)`, `blake3` verified; s-1116).
pub(crate) fn load_auth_mesh_for_asset_uri_checked_with_allowlist(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    allowed_external: &[AllowedAssetAuthority],
    uri: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> AuthMeshLoad {
    match resolve_asset_uri_target(uri, assets_url, allowed_external) {
        Ok(AssetUriTarget::ConnectedAssets { blake3_hex }) => {
            if let Err(blocked) = gate.check_bearer_send(assets_url) {
                let status = format!("Asset download blocked — {blocked}");
                log::warn!("{status}");
                return AuthMeshLoad::Placeholder {
                    mesh: placeholder_error_mesh(),
                    status,
                };
            }
            load_auth_mesh(assets_url, &blake3_hex, auth_token, place_read)
        }
        Ok(AssetUriTarget::ExternalAllowed {
            authority,
            base_url,
            blake3_hex,
        }) => load_external_mesh(&authority, &base_url, &blake3_hex, place_read),
        Err(reason) => {
            let status = format!("Asset URI rejected ({reason}) — placeholder");
            log::warn!("{status} (connected assets_url={assets_url})");
            AuthMeshLoad::Placeholder {
                mesh: placeholder_error_mesh(),
                status,
            }
        }
    }
}

/// Download, BLAKE3-verify, and decode one `StaticMesh` GLB from an approved external authority
/// without sending connected-site User Bearer `Authorization` or following redirects (s-1116).
fn load_external_mesh(
    authority: &str,
    base_url: &str,
    blake3_hex: &str,
    place_read: Option<&str>,
) -> AuthMeshLoad {
    match external::fetch_external_blob_bytes(base_url, blake3_hex, place_read) {
        Ok(bytes) => match load_mesh_from_glb(&bytes) {
            Ok(mesh) => {
                log::info!(
                    "downloaded external StaticMesh from `{authority}` ({} bytes, blake3 verified)",
                    bytes.len()
                );
                AuthMeshLoad::Ready(mesh)
            }
            Err(err) => placeholder_from_err("External asset GLB decode failed", &err),
        },
        Err(err) => {
            placeholder_from_err("External asset download failed", &anyhow::Error::new(err))
        }
    }
}

/// Authenticated `StaticMesh` `alch://` URI download with fail-closed authority gate (s-814).
///
/// Never performs an HTTP request when the URI is invalid or targets an authority other than
/// the connected `assets_url` host (returns a distinct placeholder without fixture fallback).
#[cfg(test)]
fn load_auth_mesh_for_asset_uri(
    assets_url: &str,
    uri: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> AuthMeshLoad {
    match resolve_asset_uri_target(uri, assets_url, &[]) {
        Ok(AssetUriTarget::ConnectedAssets { blake3_hex }) => {
            load_auth_mesh(assets_url, &blake3_hex, auth_token, place_read)
        }
        Ok(AssetUriTarget::ExternalAllowed { .. }) => AuthMeshLoad::Placeholder {
            mesh: placeholder_error_mesh(),
            status: "Asset URI authority is not permitted — placeholder".into(),
        },
        Err(reason) => AuthMeshLoad::Placeholder {
            mesh: placeholder_error_mesh(),
            status: format!("Asset URI rejected ({reason}) — placeholder"),
        },
    }
}

/// Authenticated Manifest mesh download gated by [`AssetsOperatorGate`] (s-1101).
///
/// Fails closed with zero HTTP requests when the runtime Assets operator gate blocks Bearer sends.
pub(crate) fn load_auth_mesh_checked(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    blake3: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> AuthMeshLoad {
    if let Err(blocked) = gate.check_bearer_send(assets_url) {
        let status = format!("Asset download blocked — {blocked}");
        log::warn!("{status}");
        return AuthMeshLoad::Placeholder {
            mesh: placeholder_error_mesh(),
            status,
        };
    }
    load_auth_mesh(assets_url, blake3, auth_token, place_read)
}

/// Authenticated Manifest mesh download (x003c / x007d remount).
fn load_auth_mesh(
    assets_url: &str,
    blake3: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> AuthMeshLoad {
    let primary = match load_blob_bytes(assets_url, blake3, auth_token, place_read) {
        Ok(bytes) => bytes,
        Err(err) => {
            // load_blob_bytes already applied debug fixture escape on download failure.
            return placeholder_from_err("Asset download failed", &err);
        }
    };
    match verify_blake3(&primary, blake3) {
        Ok(()) => match load_mesh_from_glb(&primary) {
            Ok(mesh) => AuthMeshLoad::Ready(mesh),
            Err(err) => debug_fixture_or_placeholder("Asset GLB decode failed", &err),
        },
        Err(err) => debug_fixture_or_placeholder("Asset blake3 mismatch", &err),
    }
}

/// x006c: Room Token + last accepted `world_seal` → PlaceRead for assets GET.
pub(crate) fn try_place_read_for_mesh(shared: &SharedState) -> Option<String> {
    let room_token = shared.auth.lock().ok().and_then(|g| g.room_token.clone())?;
    let world_seal = shared
        .last_world_seal
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .filter(|s| !s.is_empty())?;
    let world_url = shared.get_world_url();
    match place_read::fetch_place_read(
        &world_url,
        shared.get_room_id().as_ref(),
        &room_token,
        &world_seal,
    ) {
        Ok(token) => {
            log::info!("PlaceRead issued for assets mesh GET (x006c)");
            Some(token)
        }
        Err(err) => {
            // Owner may still succeed via BlobGrant alone; guests need PlaceRead.
            log::warn!("PlaceRead issue failed (assets GET may rely on Grant only): {err:#}");
            None
        }
    }
}

fn load_fixture_bytes() -> Result<Vec<u8>> {
    let path = fixture_path()?;
    std::fs::read(&path).with_context(|| format!("read fixture {}", path.display()))
}

fn fixture_path() -> Result<PathBuf> {
    // Used for: (1) ensure-demo-coin seed source beside ZIP, (2) debug fixture fallback.
    // Not the MainHub boot mesh (empty shell) or authenticated remount path.
    const REL: &str = "fixtures/Coin_PolygonalMind.glb";
    if let Ok(p) = std::env::var("ALCHEMY_FIXTURE_GLB") {
        return Ok(PathBuf::from(p));
    }
    if let Ok(mut exe) = std::env::current_exe() {
        exe.pop();
        let beside_exe = exe.join(REL);
        if beside_exe.is_file() {
            return Ok(beside_exe);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let beside_cwd = cwd.join(REL);
        if beside_cwd.is_file() {
            return Ok(beside_cwd);
        }
    }
    // Dev tree: client/app → ../fixtures
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("../fixtures/Coin_PolygonalMind.glb");
    Ok(path)
}

/// Coin fixture for seed / debug tooling (not MainHub boot; x007d uses empty shell).
#[cfg(test)]
pub(crate) fn load_unauth_home_mesh() -> AuthMeshLoad {
    match try_coin_fixture_mesh() {
        Ok(mesh) => AuthMeshLoad::Ready(mesh),
        Err(err) => placeholder_from_err("Home fixture unavailable", &err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_unauth_home_mesh_loads_coin_or_placeholder() {
        // Fixture present in client/fixtures during unit tests.
        let out = load_unauth_home_mesh();
        assert!(matches!(
            out,
            AuthMeshLoad::Ready(_) | AuthMeshLoad::Placeholder { .. }
        ));
    }

    #[test]
    fn asset_uri_authority_gate_allows_relative_and_connected_host_only() {
        assert!(asset_uri_authority_allowed(
            None,
            "https://assets.example.com"
        ));
        assert!(asset_uri_authority_allowed(None, "http://127.0.0.1:4002/"));
        assert!(asset_uri_authority_allowed(
            Some("assets.example.com"),
            "https://assets.example.com:8443/prefix"
        ));
        assert!(asset_uri_authority_allowed(
            Some("ASSETS.EXAMPLE.COM"),
            "https://assets.example.com"
        ));
        // Unknown external domain must be rejected (no Bearer leak / IP grabber).
        assert!(!asset_uri_authority_allowed(
            Some("evil.example.org"),
            "https://assets.example.com"
        ));
        assert!(!asset_uri_authority_allowed(
            Some("assets.example.com"),
            "http://127.0.0.1:4002"
        ));
        // Malformed / userinfo / bad port / trailing-garbage IPv6 assets_url fails closed.
        assert!(!asset_uri_authority_allowed(
            Some("assets.example.com"),
            "https://user@assets.example.com"
        ));
        assert!(!asset_uri_authority_allowed(
            Some("assets.example.com"),
            "ftp://assets.example.com"
        ));
        assert!(!asset_uri_authority_allowed(
            Some("assets.example.com"),
            "https://assets.example.com:notaport"
        ));
        assert!(asset_uri_authority_allowed(
            Some("assets.example.com"),
            "HTTPS://assets.example.com:443/"
        ));
        assert_eq!(extract_http_url_host("http://[::1]foo"), None);
        assert_eq!(extract_http_url_host("http://[::1]:4002"), Some("::1"));
    }

    #[test]
    fn load_auth_mesh_for_asset_uri_rejects_external_authority_without_http() {
        let uri = "alch://evil.example.org/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
        let out = load_auth_mesh_for_asset_uri(
            "https://assets.example.com",
            uri,
            "secret-bearer-token",
            None,
        );
        match out {
            AuthMeshLoad::Placeholder { status, .. } => {
                assert!(
                    status.contains("not permitted"),
                    "unexpected status: {status}"
                );
            }
            AuthMeshLoad::Ready(_) => panic!("external authority must fail closed"),
        }
    }
}
