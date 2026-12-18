//! Guest Room Token HTTP client (x0021 / x003e / x004e / x0066 / x0069 / x00d2).
//!
//! Guarantees: `POST …/tokens` includes `session_pub`; returns `wire_cap` + `room_key` +
//! `room_key_epoch` (x007e) + `allocation_token`; optional `csr_pem` → `mtls` when world CA
//! is configured. `GET …/room_key_epoch` (Room Token Bearer, no PoP) for lightweight probes.
//! `allow_p2p` (x014b) is read from the response and defaults to `false` when absent.
//! Non-guarantees: debug `ALCHEMY_ROOM_TOKEN` bypass cnf alignment; `allow_p2p` does not open
//! any peer path (voice WAN is Relay-only in this wave).

use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

/// Bound for world Token HTTP (Manifest sync path must not hang indefinitely).
const TOKEN_HTTP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct MtlsResponse {
    client_cert_pem: String,
    /// CA PEM accepted for wire compat; Zenoh trust uses `ZENOH_TLS_ROOT_CA`.
    #[serde(default)]
    #[allow(dead_code)]
    ca_cert_pem: String,
    /// Soft TTL / NotAfter alignment (x0068); drives PEM soft TTL + reopen scheduling.
    #[serde(default)]
    expires_at: String,
}

#[derive(Debug, Deserialize)]
struct EpochResponse {
    room_key_epoch: u64,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    token: String,
    /// Required from world-server; missing field fails deserialize (no silent `0`).
    expires_in: u64,
    /// Empty when talking to a pre-x004e world; `require_wire_cap` fails closed (or WIRE_CAP env).
    #[serde(default)]
    wire_cap: String,
    /// Room AEAD key, URL-safe base64 of 32 bytes (x0069).
    #[serde(default)]
    room_key: String,
    /// Room key epoch (x007e). Missing / absent → 0 (pre-x007e world).
    #[serde(default)]
    room_key_epoch: u64,
    /// Empty when Relay is unused / old world; allocate is skipped.
    #[serde(default)]
    allocation_token: String,
    /// x0066 world-issued client cert (absent when no csr / no CA).
    #[serde(default)]
    mtls: Option<MtlsResponse>,
    /// x014b voice path gate. Absent → `false` (fail-closed; pre-x014b world = Relay only).
    #[serde(default)]
    allow_p2p: bool,
}

#[derive(Debug, Clone)]
pub struct WorldMtls {
    pub client_cert_pem: String,
    /// ISO-8601 from world; empty when absent.
    pub expires_at: String,
}

#[derive(Debug, Clone)]
pub struct GuestToken {
    pub token: String,
    pub expires_in: u64,
    pub wire_cap: String,
    pub room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
    pub room_key_epoch: u64,
    pub allocation_token: String,
    pub mtls: Option<WorldMtls>,
    /// x014b: world's voice path verdict, kept in session state ([`super::auth::AuthGate`]).
    /// Informational this wave: the voice WAN is Relay-only regardless of this value.
    pub allow_p2p: bool,
}

/// Returns `host[:port]` only (strips scheme, userinfo, path/query).
fn token_log_host(base: &str) -> &str {
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .unwrap_or(base);
    let authority = rest
        .split('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("?");
    match authority.rsplit_once('@') {
        Some((_, host)) if !host.is_empty() => host,
        _ => authority,
    }
}

fn parse_room_key_b64(b64: &str) -> Result<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]> {
    alchemy_protocol::wire_aead::decode_room_key_b64(b64)
        .map_err(|e| anyhow::anyhow!("room_key from token: {e}"))
}

fn room_key_from_env_or_local() -> [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN] {
    if let Ok(b64) = std::env::var("ALCHEMY_ROOM_KEY") {
        if !b64.is_empty() {
            if let Ok(key) = parse_room_key_b64(&b64) {
                return key;
            }
            log::warn!("ALCHEMY_ROOM_KEY invalid; falling back to LOCAL_ROOM_KEY");
        }
    }
    alchemy_protocol::LOCAL_ROOM_KEY
}

/// Error text for a world `403` on Room Token issue.
///
/// `tos_reconsent_required` (x014a) is surfaced with its code intact so the UI can open the
/// re-consent prompt instead of treating it as a generic failure.
fn forbidden_message(role: &str, body: &str) -> String {
    // x0105: kick deny-list — owner kicked this sub; rejoin will not get a new Token.
    if body.contains("sub_denied") {
        return format!(
            "room access denied (sub_denied): you were kicked from this room; body={body}"
        );
    }
    if body.contains(super::tos_gate::WORLD_ERROR_CODE) {
        return format!(
            "{} (403): agree to the updated Terms of Service to enter rooms; body={body}",
            super::tos_gate::WORLD_ERROR_CODE
        );
    }
    format!("issue {role} Room Token failed status=403 body={body}")
}

fn token_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(TOKEN_HTTP_TIMEOUT)
        .timeout_read(TOKEN_HTTP_TIMEOUT)
        .build()
}

/// Lightweight `room_key_epoch` probe (x00d2). Bearer must be a Room Token for `room_id`.
pub fn fetch_room_key_epoch(world_url: &str, room_id: &str, room_token: &str) -> Result<u64> {
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/rooms/{room_id}/room_key_epoch");
    let authz = format!("Bearer {room_token}");
    let resp: EpochResponse = match token_agent().get(&url).set("authorization", &authz).call() {
        Ok(resp) => resp.into_json().context("parse room_key_epoch response")?,
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            anyhow::bail!("room_key_epoch probe failed status={code} body={body}")
        }
        Err(err) => return Err(err).context("room_key_epoch probe request"),
    };
    Ok(resp.room_key_epoch)
}

/// Issue a Room Token bound to `session_pub_b64` (`cnf.spk`, x003e).
///
/// `role` is `"guest"` or `"host"` (host = active_host / owner-resume; world may 403).
/// Host role is required for client Inventory take-out / despawn (x006d / x007f).
/// When `csr_pem` is `Some`, world may return `mtls` (x0066). CA unset → token without mtls.
#[allow(dead_code)] // Convenience wrapper; join/refresh use `fetch_room_token` with explicit role.
pub fn fetch_guest_token(
    world_url: &str,
    room_id: &str,
    auth_token: &str,
    session_pub_b64: &str,
    csr_pem: Option<&str>,
) -> Result<GuestToken> {
    fetch_room_token(
        world_url,
        room_id,
        auth_token,
        session_pub_b64,
        csr_pem,
        "guest",
    )
}

/// Like [`fetch_guest_token`] but with explicit `role` (`guest` | `host`).
pub fn fetch_room_token(
    world_url: &str,
    room_id: &str,
    auth_token: &str,
    session_pub_b64: &str,
    csr_pem: Option<&str>,
    role: &str,
) -> Result<GuestToken> {
    let role = match role {
        "host" | "guest" => role,
        other => anyhow::bail!("invalid Room Token role: {other}"),
    };
    // x0025: env bypass is debug-only (release fail-closed).
    // x003e: bypass JWT must include cnf.spk for this session_pub or host bind fails.
    if cfg!(debug_assertions) {
        if let Ok(token) = std::env::var("ALCHEMY_ROOM_TOKEN") {
            if !token.is_empty() {
                let wire_cap = zenoh_connect::require_wire_cap(None)
                    .unwrap_or_else(|_| alchemy_protocol::LOCAL_WIRE_CAP.to_string());
                return Ok(GuestToken {
                    token,
                    // Env override: no TTL → skip auto-refresh.
                    expires_in: 0,
                    wire_cap,
                    room_key: room_key_from_env_or_local(),
                    room_key_epoch: 0,
                    allocation_token: String::new(),
                    mtls: None,
                    allow_p2p: false,
                });
            }
        }
    }

    // x0021: do not POST /rooms — owner is claimed only by host create.
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {auth_token}");
    let token_url = format!("{base}/api/v1/rooms/{room_id}/tokens");
    let token_path = format!("/api/v1/rooms/{room_id}/tokens");
    let mut body = serde_json::json!({
        "role": role,
        "session_pub": session_pub_b64,
    });
    let has_csr = csr_pem.is_some_and(|c| !c.is_empty());
    if let Some(csr) = csr_pem {
        if !csr.is_empty() {
            body["csr_pem"] = serde_json::Value::String(csr.to_string());
        }
    }
    // Host only (no secrets): separates client pre-POST wait from world sign (#323).
    let post_host = token_log_host(base);
    log::info!("token POST start host={post_host} path={token_path} role={role} csr={has_csr}");
    let post_t0 = std::time::Instant::now();
    let resp: TokenResponse = match token_agent()
        .post(&token_url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(body)
    {
        Ok(resp) => {
            // elapsed ≈ world sign + RTT (status/headers); body JSON/PEM parse is after.
            log::info!(
                "token POST done host={post_host} path={token_path} role={role} elapsed_ms={}",
                post_t0.elapsed().as_millis()
            );
            resp.into_json().context("parse token response")?
        }
        Err(ureq::Error::Status(409, resp)) if role == "host" => {
            log::warn!(
                "token POST fail host={post_host} path={token_path} role={role} status=409 elapsed_ms={}",
                post_t0.elapsed().as_millis()
            );
            let body = resp.into_string().unwrap_or_default();
            // x0080: access JWT still good — lost host claim race. Stop host; do not re-login.
            anyhow::bail!(
                "host_claim_conflict (409): stop hosting / wait for takeover; body={body}"
            )
        }
        Err(ureq::Error::Status(403, resp)) => {
            log::warn!(
                "token POST fail host={post_host} path={token_path} role={role} status=403 elapsed_ms={}",
                post_t0.elapsed().as_millis()
            );
            let body = resp.into_string().unwrap_or_default();
            anyhow::bail!("{}", forbidden_message(role, &body))
        }
        Err(ureq::Error::Status(code, resp)) => {
            log::warn!(
                "token POST fail host={post_host} path={token_path} role={role} status={code} elapsed_ms={}",
                post_t0.elapsed().as_millis()
            );
            let body = resp.into_string().unwrap_or_default();
            anyhow::bail!("issue {role} Room Token failed status={code} body={body}")
        }
        Err(err) => {
            log::warn!(
                "token POST fail host={post_host} path={token_path} role={role} elapsed_ms={}: {err:#}",
                post_t0.elapsed().as_millis()
            );
            return Err(err).with_context(|| {
                format!("issue {role} Room Token (is host up and room created?)")
            });
        }
    };
    if resp.expires_in == 0 {
        anyhow::bail!("{role} Room Token response missing positive expires_in");
    }
    let wire_cap = zenoh_connect::require_wire_cap(Some(resp.wire_cap.as_str()))
        .context("room token wire_cap")?;
    let room_key = parse_room_key_b64(&resp.room_key).context("room token room_key")?;
    let mtls = resp.mtls.map(|m| WorldMtls {
        client_cert_pem: m.client_cert_pem,
        expires_at: m.expires_at,
    });
    Ok(GuestToken {
        token: resp.token,
        expires_in: resp.expires_in,
        wire_cap,
        room_key,
        room_key_epoch: resp.room_key_epoch,
        allocation_token: resp.allocation_token,
        mtls,
        allow_p2p: resp.allow_p2p,
    })
}

#[cfg(test)]
mod tests {
    use super::{forbidden_message, TokenResponse};
    use crate::api::tos_gate::is_reconsent_error;

    #[test]
    fn allow_p2p_defaults_to_false_when_absent() {
        let resp: TokenResponse =
            serde_json::from_str(r#"{"token":"t","expires_in":60}"#).expect("parse");
        assert!(!resp.allow_p2p);
    }

    #[test]
    fn allow_p2p_is_read_from_the_response() {
        let off: TokenResponse =
            serde_json::from_str(r#"{"token":"t","expires_in":60,"allow_p2p":false}"#)
                .expect("parse");
        assert!(!off.allow_p2p);
        let on: TokenResponse =
            serde_json::from_str(r#"{"token":"t","expires_in":60,"allow_p2p":true}"#)
                .expect("parse");
        assert!(on.allow_p2p);
    }

    #[test]
    fn tos_reconsent_403_keeps_its_code_for_the_ui() {
        let msg = forbidden_message("guest", r#"{"error":"tos_reconsent_required"}"#);
        assert!(is_reconsent_error(&msg), "{msg}");
    }

    #[test]
    fn other_403s_are_not_reconsent() {
        let kicked = forbidden_message("guest", r#"{"error":"sub_denied"}"#);
        assert!(kicked.contains("sub_denied"));
        assert!(!is_reconsent_error(&kicked));
        let rating = forbidden_message("host", r#"{"error":"content_rating_forbidden"}"#);
        assert!(rating.starts_with("issue host Room Token failed status=403"));
        assert!(!is_reconsent_error(&rating));
    }
}
