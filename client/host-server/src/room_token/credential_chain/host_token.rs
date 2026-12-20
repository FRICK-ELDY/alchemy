//! Room creation, host Room Token issuance/refresh, `HostTokenBundle`, and `SharedHostHttpAuth`.

use super::super::http::credential_agent;
use super::super::timing::BYPASS_ROOM_TOKEN_TTL_HINT;
use super::auth_session::auth_rejected_or_anyhow;
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::Deserialize;

/// world `403` error code on Room Token issue when the account must re-consent (x014a).
pub(super) const TOS_RECONSENT_REQUIRED: &str = "tos_reconsent_required";

pub(super) fn is_tos_reconsent_body(body: &str) -> bool {
    body.contains(TOS_RECONSENT_REQUIRED)
}

/// True when `err` (anywhere in its chain) is world's Terms re-consent refusal (x014a).
/// `main` turns it into [`alchemy_protocol::host_ipc::EXIT_TOS_RECONSENT_REQUIRED`] so the parent
/// can open its re-consent prompt instead of reporting a generic "host exited before ready".
pub fn is_tos_reconsent_error(err: &anyhow::Error) -> bool {
    format!("{err:#}").contains(TOS_RECONSENT_REQUIRED)
}

#[derive(Debug, Deserialize)]
struct MtlsResponse {
    client_cert_pem: String,
    #[serde(default)]
    #[allow(dead_code)]
    ca_cert_pem: String,
    /// Soft TTL / NotAfter alignment (x0068).
    #[serde(default)]
    expires_at: String,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    token: String,
    #[serde(default)]
    expires_in: u64,
    /// Zenoh key channel secret (x004e). Empty on pre-x004e world → `require_wire_cap` / WIRE_CAP.
    #[serde(default)]
    wire_cap: String,
    /// Room AEAD key, URL-safe base64 of 32 bytes (x0069). Empty → fail closed except debug bypass.
    #[serde(default)]
    room_key: String,
    /// Room key epoch (x007e). Missing → 0.
    #[serde(default)]
    room_key_epoch: u64,
    /// Host-only: previous Room key while world `RoomKeyGrace` is live (x007e).
    #[serde(default)]
    room_key_prev: Option<String>,
    /// Host-only: previous epoch paired with `room_key_prev`.
    #[serde(default)]
    room_key_prev_epoch: Option<u64>,
    /// Relay Allocation Token (x004e); empty when Relay unused or world older than x004e.
    #[serde(default)]
    allocation_token: String,
    /// x0066 world-issued client cert.
    #[serde(default)]
    mtls: Option<MtlsResponse>,
}

/// World-issued ephemeral client certificate (x0066 / x0068).
#[derive(Debug, Clone)]
pub struct WorldMtls {
    pub client_cert_pem: String,
    pub expires_at: String,
}

/// Host Room Token bootstrap payload (x004e includes wire_cap + allocation; x0066 mtls).
///
/// `pop_key` is the Ed25519 secret bound as JWT `cnf.spk` for HTTP PoP (x0081).
#[derive(Clone)]
pub struct HostTokenBundle {
    pub token: String,
    pub expires_in: u64,
    pub wire_cap: String,
    /// Raw 32-byte Room AEAD key (x0069).
    pub room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
    /// Room key epoch (x007e).
    pub room_key_epoch: u64,
    /// Optional prev from world grace (host Token only).
    pub room_key_prev: Option<([u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN], u64)>,
    pub allocation_token: String,
    pub mtls: Option<WorldMtls>,
    /// Session key for `cnf.spk` HTTP PoP (x0081). Dropped only with the Token.
    pub pop_key: alchemy_protocol::wire_crypto::SigningKey,
}

impl std::fmt::Debug for HostTokenBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostTokenBundle")
            .field("token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .field("wire_cap", &self.wire_cap)
            .field("room_key_epoch", &self.room_key_epoch)
            .field("allocation_token_empty", &self.allocation_token.is_empty())
            .field("mtls", &self.mtls.is_some())
            .field("pop_key", &"<ed25519>")
            .finish()
    }
}

/// Live host HTTP credentials shared with inventory spawn/despawn workers (x0081).
#[derive(Clone)]
pub struct SharedHostHttpAuth {
    inner: std::sync::Arc<std::sync::RwLock<HostHttpAuthSnapshot>>,
}

#[derive(Clone)]
pub struct HostHttpAuthSnapshot {
    pub token: String,
    pub pop_key: alchemy_protocol::wire_crypto::SigningKey,
    pub sub: String,
}

impl SharedHostHttpAuth {
    pub fn new(
        token: String,
        pop_key: alchemy_protocol::wire_crypto::SigningKey,
        sub: String,
    ) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::RwLock::new(HostHttpAuthSnapshot {
                token,
                pop_key,
                sub,
            })),
        }
    }

    pub fn snapshot(&self) -> Result<HostHttpAuthSnapshot> {
        self.inner
            .read()
            .map(|g| g.clone())
            .map_err(|_| anyhow!("SharedHostHttpAuth poisoned"))
    }

    pub fn update(
        &self,
        token: String,
        pop_key: alchemy_protocol::wire_crypto::SigningKey,
        sub: String,
    ) -> Result<()> {
        let mut g = self
            .inner
            .write()
            .map_err(|_| anyhow!("SharedHostHttpAuth poisoned"))?;
        g.token = token;
        g.pop_key = pop_key;
        g.sub = sub;
        Ok(())
    }
}

fn parse_room_key_b64(b64: &str) -> Result<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]> {
    alchemy_protocol::wire_aead::decode_room_key_b64(b64)
        .map_err(|e| anyhow!("room_key from token: {e}"))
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

/// Keep in sync with `client` `access_level::AccessLevel` and world `World.Visibility`.
pub(super) const ROOM_VISIBILITY_ALLOWED: &[&str] = &[
    "lan",
    "private",
    "friends",
    "friends_plus",
    "followers",
    "followers_plus",
    "public",
];

/// Allowlist parse; unknown → `None` (fail-closed at env boundary).
pub(super) fn parse_room_visibility(raw: &str) -> Option<&'static str> {
    let v = raw.trim();
    ROOM_VISIBILITY_ALLOWED
        .iter()
        .copied()
        .find(|allowed| *allowed == v)
}

/// `ROOM_VISIBILITY` env → allowlisted wire value.
/// Unset → `public`. Set but invalid → error (avoid silently widening ACL).
fn room_visibility_from_env() -> Result<String> {
    match std::env::var("ROOM_VISIBILITY") {
        Ok(raw) => match parse_room_visibility(&raw) {
            Some(v) => Ok(v.to_string()),
            None => Err(anyhow!(
                "ROOM_VISIBILITY={raw:?} invalid; expected one of {ROOM_VISIBILITY_ALLOWED:?}"
            )),
        },
        Err(_) => Ok("public".into()),
    }
}

fn ensure_room_exists(agent: &ureq::Agent, base: &str, room_id: &str, authz: &str) -> Result<()> {
    let create_url = format!("{base}/api/v1/rooms");
    // Optional initial ACL (x0037). Invalid env fails closed (no silent widen to public).
    let visibility = room_visibility_from_env()?;
    match agent
        .post(&create_url)
        .set("content-type", "application/json")
        .set("authorization", authz)
        .send_json(serde_json::json!({
            "room_id": room_id,
            "visibility": visibility,
        })) {
        Ok(_) => {
            log::info!("created room={room_id} as owner visibility={visibility}");
            Ok(())
        }
        Err(ureq::Error::Status(409, _)) => {
            log::info!("room={room_id} already exists; requesting host Token as owner");
            Ok(())
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(auth_rejected_or_anyhow("create_room", code, body, |body| {
                anyhow!("create room failed status={code} body={body}; host must own the room")
            }))
        }
        Err(err) => Err(anyhow!("create room request failed: {err:#}")),
    }
}

enum IssueHostTokenOutcome {
    Issued(Box<HostTokenBundle>),
    RoomNotFound(String),
}

fn issue_host_token(
    agent: &ureq::Agent,
    base: &str,
    room_id: &str,
    authz: &str,
    csr_pem: Option<&str>,
) -> Result<IssueHostTokenOutcome> {
    // x003e + x0081: session_pub binds JWT `cnf.spk`; keep secret for HTTP PoP.
    let pop_key = alchemy_protocol::wire_crypto::generate_signing_key();
    let session_pub_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(alchemy_protocol::wire_crypto::public_key_bytes(&pop_key));
    let token_url = format!("{base}/api/v1/rooms/{room_id}/tokens");
    let mut body = serde_json::json!({
        "role": "host",
        "session_pub": session_pub_b64,
    });
    if let Some(csr) = csr_pem {
        if !csr.is_empty() {
            body["csr_pem"] = serde_json::Value::String(csr.to_string());
        }
    }
    match agent
        .post(&token_url)
        .set("content-type", "application/json")
        .set("authorization", authz)
        .send_json(body)
    {
        Ok(resp) => {
            let parsed: TokenResponse = resp.into_json().context("parse token response")?;
            let ttl = if parsed.expires_in == 0 {
                BYPASS_ROOM_TOKEN_TTL_HINT
            } else {
                parsed.expires_in
            };
            let wire_cap = zenoh_connect::require_wire_cap(Some(parsed.wire_cap.as_str()))
                .context("host token wire_cap")?;
            let room_key = parse_room_key_b64(&parsed.room_key).context("host token room_key")?;
            let room_key_prev = match (parsed.room_key_prev.as_deref(), parsed.room_key_prev_epoch)
            {
                (Some(b64), Some(epoch)) if !b64.is_empty() => Some((
                    parse_room_key_b64(b64).context("host token room_key_prev")?,
                    epoch,
                )),
                _ => None,
            };
            let mtls = parsed.mtls.map(|m| WorldMtls {
                client_cert_pem: m.client_cert_pem,
                expires_at: m.expires_at,
            });
            Ok(IssueHostTokenOutcome::Issued(Box::new(HostTokenBundle {
                token: parsed.token,
                expires_in: ttl,
                wire_cap,
                room_key,
                room_key_epoch: parsed.room_key_epoch,
                room_key_prev,
                allocation_token: parsed.allocation_token,
                mtls,
                pop_key,
            })))
        }
        Err(ureq::Error::Status(403, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            if is_tos_reconsent_body(&body) {
                // x014a: not an ownership problem — the account must re-consent to the Terms.
                // `main` maps this to `EXIT_TOS_RECONSENT_REQUIRED` for the parent.
                return Err(anyhow!(
                    "{TOS_RECONSENT_REQUIRED} (403): agree to the updated Terms of Service; body={body}"
                ));
            }
            Err(anyhow!(
                "host Room Token forbidden (not active host / owner-resume — another sub may hold the host): {body}"
            ))
        }
        Err(ureq::Error::Status(409, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            // x0080: auth JWT still good — lost host claim race. Stop host; do not re-login.
            Err(anyhow!(
                "host_claim_conflict (409): stop hosting / wait for takeover; body={body}"
            ))
        }
        Err(ureq::Error::Status(404, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Ok(IssueHostTokenOutcome::RoomNotFound(body))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(auth_rejected_or_anyhow(
                "issue_host_token",
                code,
                body,
                |body| anyhow!("issue host Room Token failed status={code} body={body}"),
            ))
        }
        Err(err) => Err(anyhow!("issue host Room Token request failed: {err:#}")),
    }
}

enum HostTokenFetchMode {
    CreateRoomFirst,
    ExistingRoomOrRecreate,
}

fn create_room_and_issue_host_token(
    agent: &ureq::Agent,
    base: &str,
    room_id: &str,
    authz: &str,
    csr_pem: Option<&str>,
) -> Result<HostTokenBundle> {
    ensure_room_exists(agent, base, room_id, authz)?;
    match issue_host_token(agent, base, room_id, authz, csr_pem)? {
        IssueHostTokenOutcome::Issued(bundle) => Ok(*bundle),
        IssueHostTokenOutcome::RoomNotFound(body) => Err(anyhow!(
            "host Room Token: room not found after create ({body})"
        )),
    }
}

fn fetch_host_token_with_mode(
    world_url: &str,
    room_id: &str,
    auth_token: &str,
    csr_pem: Option<&str>,
    mode: HostTokenFetchMode,
) -> Result<HostTokenBundle> {
    if let Some(token) = room_token_env_bypass() {
        let wire_cap = zenoh_connect::require_wire_cap(None)
            .unwrap_or_else(|_| alchemy_protocol::LOCAL_WIRE_CAP.to_string());
        // Random key: bypass JWT has no matching cnf.spk → world PoP always fails (debug only).
        let pop_key = alchemy_protocol::wire_crypto::generate_signing_key();
        return Ok(HostTokenBundle {
            token,
            expires_in: BYPASS_ROOM_TOKEN_TTL_HINT,
            wire_cap,
            room_key: room_key_from_env_or_local(),
            room_key_epoch: 0,
            room_key_prev: None,
            allocation_token: String::new(),
            mtls: None,
            pop_key,
        });
    }

    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {auth_token}");
    let agent = credential_agent();

    match mode {
        HostTokenFetchMode::CreateRoomFirst => {
            create_room_and_issue_host_token(&agent, base, room_id, &authz, csr_pem)
        }
        HostTokenFetchMode::ExistingRoomOrRecreate => {
            match issue_host_token(&agent, base, room_id, &authz, csr_pem)? {
                IssueHostTokenOutcome::Issued(bundle) => Ok(*bundle),
                IssueHostTokenOutcome::RoomNotFound(body) => {
                    log::warn!(
                        "room={room_id} not found on host Token refresh (body={body}); recreating room as owner"
                    );
                    create_room_and_issue_host_token(&agent, base, room_id, &authz, csr_pem)
                }
            }
        }
    }
}

/// Create room as owner (if needed) and return host Room Token + TTL (requires auth Bearer).
///
/// x0021: `POST /rooms` assigns `owner_sub`. Prefer **host creates first** (launcher order).
/// x0037: client create panel may also `POST` / `PUT` when signed in as the **same** account;
/// if a different sub creates first, this host Token path returns 403.
/// x0025: `ALCHEMY_ROOM_TOKEN` bypass is **debug-only** (release fail-closed).
/// x0066: optional `csr_pem` → `mtls` when world CA configured.
///
/// **Non-guarantee (debug bypass):** `ALCHEMY_ROOM_TOKEN` uses a random `pop_key` that is
/// **not** bound as the bypass JWT `cnf.spk`, so world host HTTP PoP (x0081) will 401.
/// Bypass is for local Intent/Wire paths only — not a substitute for a real host Token.
pub fn fetch_host_token(
    world_url: &str,
    room_id: &str,
    auth_token: &str,
    csr_pem: Option<&str>,
) -> Result<HostTokenBundle> {
    fetch_host_token_with_mode(
        world_url,
        room_id,
        auth_token,
        csr_pem,
        HostTokenFetchMode::CreateRoomFirst,
    )
}

/// Refresh host Room Token for a room already created at bootstrap.
///
/// Skips `POST /api/v1/rooms` on the common path so world logs do not emit periodic 409s
/// (issue #575), while still falling back once to room creation if world returns 404.
pub(super) fn fetch_host_token_for_refresh(
    world_url: &str,
    room_id: &str,
    auth_token: &str,
    csr_pem: Option<&str>,
) -> Result<HostTokenBundle> {
    fetch_host_token_with_mode(
        world_url,
        room_id,
        auth_token,
        csr_pem,
        HostTokenFetchMode::ExistingRoomOrRecreate,
    )
}

/// Debug-only Room Token env bypass (x0025). Release always returns `None`.
fn room_token_env_bypass() -> Option<String> {
    room_token_env_bypass_from(
        std::env::var("ALCHEMY_ROOM_TOKEN").ok(),
        cfg!(debug_assertions),
    )
}

pub(crate) fn room_token_env_bypass_from(
    env_value: Option<String>,
    allow_debug_bypass: bool,
) -> Option<String> {
    if !allow_debug_bypass {
        return None;
    }
    env_value.filter(|t| !t.is_empty())
}
