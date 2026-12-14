//! x015a Web Guest **S0** join shell (socket-free) + x015b session bounds UX + x015e diagnostics.
//!
//! # Guarantees
//! - Login is S0: `remember_me` is always `false`; this crate has **no** refresh-token
//!   persistence API (no keyring / localStorage / disk store).
//! - Login JSON uses auth's `identifier` field (email or username).
//! - `/tokens` uses world field `token` (Room Token) and sends `Authorization: Bearer`.
//! - Room Token / `room_key` / session secrets are held in RAM session state and are **not**
//!   included in Gateway-facing ticket material ([`WtConnectMaterial`]).
//! - Intent / snapshot outbound framing uses [`alchemy_client_core::wt_space`] (protocol kinds).
//! - Compiles for `wasm32-unknown-unknown` without OS network crates.
//! - x015b: room tab lock name `alchemy-room-{roomId}`; dual-tab busy / wait UX; Gateway
//!   `session_conflict` → user message. Lock API has **no** steal / oldest-kick path.
//!   Callers compose [`RoomTabLock`] before join (not auto-wired into login/tokens).
//!
//! - x015d / x0163: [`lease::build_lease_renew_frame`] signs control-stream renew with
//!   `session_sk`; [`lease::LeaseRenewScheduler`] drives due renews from injected `now`
//!   (access JWT not required; Gateway mTLS rollover is independent).
//!
//! - x015e: [`PublicEdgeReason`] / [`diagnose_close_u32`] map protocol
//!   [`alchemy_protocol::wt_control::WtCloseCode`] to user copy (no new close-code dialect);
//!   `protocol_mismatch` suggests reload; UDP/443 failure is client-local
//!   [`PublicEdgeReason::UdpUnreachable`]. Static CSP / cache / Origin list live under
//!   [`static/public/`](../static/public/) (shell demo: `?diag=`).
//!
//! - x0164: [`canvas_preview::opaque_payload_preview`] maps opaque frame/snapshot bytes to
//!   a canvas label + RGB (no `RenderFrame` / AEAD; shell.js paints the same contract).
//!
//! - x0165: static `shell.js` wires S0 login → `/tokens` → RAM `session_sk` → WT → lease
//!   ([`s0_shell`] constants keep JS lockstep). Operator `?live=1&ticket=` path remains.
//! - #692: [`GuestWireSession`] and its WASM wrapper use the shared Host wire contracts
//!   for signed Intents, Manifest trust, and Canvas poses. JS verifies World RS256
//!   signatures with same-origin JWKS and keeps the private session key in WebCrypto.
//!
//! # Non-guarantees
//! - Native `fetch` / `navigator.locks` browser bindings (inject [`HttpClient`] /
//!   [`RoomTabLock`]; shell.js owns the live WT / S0 demo path).
//! - Carriage send loop / wall-clock timer (caller polls [`LeaseRenewScheduler`] with `now`).
//! - Re-entrant room-lock `try_acquire` while already holding (release first).
//! - Chrome / Playwright CI; demo-bin lease ACK (`spk_hash` absent).
//! - Full Moore Interest, voice, edit, Remember Me (S1), browser Host, WebGPU.
//! - `aud` <-> `wt_endpoint` drift UI (caller may compare strings from [`WtConnectMaterial`]).
//! - Server T1 reimplementation (wt-gateway x0156).

#![forbid(unsafe_code)]

mod canvas_pose_json;
mod canvas_preview;
mod diagnostics;
mod guest_session;
mod lease;
mod live_join;
mod manifest_gate;
mod s0_shell;
mod session_bounds;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub use canvas_preview::{opaque_payload_preview, OpaquePreview, PREVIEW_LABEL_MAX_CHARS};
pub use diagnostics::{
    diagnose_close_name, diagnose_close_u32, diagnose_udp_unreachable, PublicEdgeReason,
};
pub use guest_session::{GuestWireError, GuestWireSession};
pub use lease::{
    build_lease_renew_frame, decode_lease_renew_ack_payload, LeaseDenyReason, LeaseRenewAck,
    LeaseRenewScheduler, KIND_LEASE_RENEW, KIND_LEASE_RENEW_ACK, LEASE_ACK_DENIED, LEASE_ACK_OK,
    RENEW_HINT_SECS,
};
pub use live_join::{
    decode_inbound_space_frame, encode_connect_ticket_frame, encode_intent_datagram,
    encode_snapshot_query, is_frame_delta, is_snapshot_reply, live_protocol_offer,
};
pub use s0_shell::{
    AUTH_LOGIN_PATH, LEASE_POP_PREFIX, SHELL_KIND_LEASE_RENEW, SHELL_RENEW_HINT_SECS,
    WORLD_TOKENS_PATH_SUFFIX,
};
pub use session_bounds::{
    poll_wait_acquire, reason_from_close_code, reason_from_close_code_name, room_lock_name,
    InMemoryRoomLocks, LockAcquireMode, LockAcquireOutcome, RoomLockHolder, RoomTabLock,
    SessionBoundReason,
};

use alchemy_client_core::{
    plan_outbound, CarriageSink, PathLimits, SnapshotOnGapRequest, WtCarriage, WtSpaceError,
    WtSpaceSession, WT_KIND_INPUT, WT_KIND_SNAPSHOT_QUERY,
};
use alchemy_protocol::wt_control::allowed_prefix;
use serde::{Deserialize, Serialize};

/// Injectable HTTPS client (tests use [`StubHttp`]; browser/native adapters later).
pub trait HttpClient {
    fn post_json(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<String, JoinError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinError {
    Http(String),
    Decode(String),
    MissingField(&'static str),
    Space(String),
    CarriageMismatch,
    PrefixMismatch,
}

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(s) => write!(f, "http: {s}"),
            Self::Decode(s) => write!(f, "decode: {s}"),
            Self::MissingField(s) => write!(f, "missing_field={s}"),
            Self::Space(s) => write!(f, "space: {s}"),
            Self::CarriageMismatch => write!(f, "carriage_mismatch"),
            Self::PrefixMismatch => write!(f, "prefix_mismatch"),
        }
    }
}

impl std::error::Error for JoinError {}

impl From<WtSpaceError> for JoinError {
    fn from(value: WtSpaceError) -> Self {
        Self::Space(value.to_string())
    }
}

/// S0 access token only — refresh is intentionally absent from this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessSession {
    pub access_token: String,
}

/// RAM-only room credentials. Never send these fields to the Gateway.
#[derive(Clone, PartialEq, Eq)]
pub struct RoomSecrets {
    pub room_token: String,
    pub room_key: String,
}

impl std::fmt::Debug for RoomSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomSecrets")
            .field("room_token", &"<redacted>")
            .field("room_key", &"<redacted>")
            .finish()
    }
}

/// Material the Gateway may see (ticket + endpoint). No Room Token / room_key / session_sk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WtConnectMaterial {
    pub wt_ticket: String,
    pub wt_endpoint: String,
    pub room_id: String,
    pub wire_cap: String,
    pub allowed_prefix: String,
}

/// Full in-memory guest session after `/tokens` (S0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestRamSession {
    pub access: AccessSession,
    pub secrets: RoomSecrets,
    pub wt: WtConnectMaterial,
}

#[derive(Debug, Serialize)]
struct LoginBody<'a> {
    identifier: &'a str,
    password: &'a str,
    /// S0: always serialized as `false` — no Remember Me path in this crate.
    remember_me: bool,
}

#[derive(Debug, Deserialize)]
struct LoginResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Debug, Serialize)]
struct TokensBody<'a> {
    role: &'a str,
    session_pub: &'a str,
}

#[derive(Debug, Deserialize)]
struct TokensResponse {
    /// World issues Room Token as `token` (not `room_token`).
    token: String,
    room_key: String,
    wt_ticket: Option<String>,
    wt_endpoint: Option<String>,
    room_id: Option<String>,
    wire_cap: Option<String>,
}

/// S0 login -> access session. Ignores any refresh_token in the response (never stored).
pub fn login_s0<H: HttpClient>(
    http: &mut H,
    auth_base: &str,
    identifier: &str,
    password: &str,
) -> Result<AccessSession, JoinError> {
    let body = serde_json::to_string(&LoginBody {
        identifier,
        password,
        remember_me: false,
    })
    .map_err(|e| JoinError::Decode(e.to_string()))?;
    let url = format!("{}/api/v1/auth/login", auth_base.trim_end_matches('/'));
    let raw = http.post_json(&url, &[("Content-Type", "application/json")], &body)?;
    let resp: LoginResponse =
        serde_json::from_str(&raw).map_err(|e| JoinError::Decode(e.to_string()))?;
    let _ = resp.refresh_token;
    Ok(AccessSession {
        access_token: resp.access_token,
    })
}

/// Exchange access + session_pub for Room Token / room_key / WT ticket (guest).
pub fn fetch_guest_tokens<H: HttpClient>(
    http: &mut H,
    world_base: &str,
    room_id: &str,
    access: &AccessSession,
    session_pub_b64: &str,
) -> Result<GuestRamSession, JoinError> {
    let body = serde_json::to_string(&TokensBody {
        role: "guest",
        session_pub: session_pub_b64,
    })
    .map_err(|e| JoinError::Decode(e.to_string()))?;
    let url = format!(
        "{}/api/v1/rooms/{}/tokens",
        world_base.trim_end_matches('/'),
        room_id
    );
    let auth_header = format!("Bearer {}", access.access_token);
    let raw = http.post_json(
        &url,
        &[
            ("Authorization", auth_header.as_str()),
            ("Content-Type", "application/json"),
        ],
        &body,
    )?;
    let resp: TokensResponse =
        serde_json::from_str(&raw).map_err(|e| JoinError::Decode(e.to_string()))?;
    let wt_ticket = resp.wt_ticket.ok_or(JoinError::MissingField("wt_ticket"))?;
    let wt_endpoint = resp
        .wt_endpoint
        .ok_or(JoinError::MissingField("wt_endpoint"))?;
    let wire_cap = resp.wire_cap.ok_or(JoinError::MissingField("wire_cap"))?;
    let rid = resp.room_id.unwrap_or_else(|| room_id.to_string());
    if rid != room_id {
        return Err(JoinError::Decode(format!(
            "room_id mismatch requested={room_id} got={rid}"
        )));
    }
    let prefix = allowed_prefix(&rid, &wire_cap)
        .map_err(|e| JoinError::Decode(format!("allowed_prefix:{e:?}")))?;
    Ok(GuestRamSession {
        access: access.clone(),
        secrets: RoomSecrets {
            room_token: resp.token,
            room_key: resp.room_key,
        },
        wt: WtConnectMaterial {
            wt_ticket,
            wt_endpoint,
            room_id: rid,
            wire_cap,
            allowed_prefix: prefix,
        },
    })
}

/// Gateway-facing view: ticket material only (D9).
pub fn gateway_material(session: &GuestRamSession) -> &WtConnectMaterial {
    &session.wt
}

/// Optional drift check: Browser should compare ticket `aud` (caller-decoded) to this endpoint.
pub fn wt_endpoint_matches(session: &GuestRamSession, aud: &str) -> bool {
    session.wt.wt_endpoint == aud
}

/// Send one sealed Intent via [`WT_KIND_INPUT`] (Datagram carriage).
pub fn send_intent<S: CarriageSink>(
    session: &mut WtSpaceSession<S>,
    sealed_intent: &[u8],
) -> Result<(), JoinError> {
    session.send(WT_KIND_INPUT, sealed_intent)?;
    Ok(())
}

/// Request snapshot on gap using control-stream [`WT_KIND_SNAPSHOT_QUERY`].
///
/// `req.allowed_prefix` must equal the session's P2 prefix (same room/wire_cap).
pub fn request_snapshot_on_gap<S: CarriageSink>(
    session: &mut WtSpaceSession<S>,
    wt: &WtConnectMaterial,
    req: &SnapshotOnGapRequest<'_>,
) -> Result<(), JoinError> {
    if req.allowed_prefix != wt.allowed_prefix {
        return Err(JoinError::PrefixMismatch);
    }
    let _key = req.key_expr();
    session.send(WT_KIND_SNAPSHOT_QUERY, req.query_payload)?;
    Ok(())
}

/// Plan-only helper: Intent must wire as Datagram under given limits.
pub fn plan_intent(sealed_intent: &[u8], limits: PathLimits) -> Result<(), JoinError> {
    let plan = plan_outbound(WT_KIND_INPUT, sealed_intent, limits)?;
    if plan.carriage != WtCarriage::Datagram {
        return Err(JoinError::CarriageMismatch);
    }
    Ok(())
}

type StubHeaders = Vec<(String, String)>;
type StubPost = (String, StubHeaders, String);

/// Test double HTTP client with scripted responses.
#[derive(Debug, Default)]
pub struct StubHttp {
    pub posts: Vec<StubPost>,
    responses: Vec<String>,
}

impl StubHttp {
    pub fn with_responses(responses: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            posts: Vec::new(),
            responses: responses.into_iter().map(Into::into).collect(),
        }
    }
}

impl HttpClient for StubHttp {
    fn post_json(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<String, JoinError> {
        let hdrs = headers
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        self.posts.push((url.to_string(), hdrs, body.to_string()));
        if self.responses.is_empty() {
            return Err(JoinError::Http("no scripted response".into()));
        }
        Ok(self.responses.remove(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_client_core::{
        snapshot_key, PathLimits, RecordingSink, SnapshotOnGapRequest, WtSpaceSession,
    };

    #[test]
    fn s0_login_uses_identifier_forces_remember_me_false_and_drops_refresh() {
        let mut http =
            StubHttp::with_responses([r#"{"access_token":"atk","refresh_token":"rtk"}"#]);
        let access = login_s0(&mut http, "https://auth.example", "a@b.c", "pw").unwrap();
        assert_eq!(access.access_token, "atk");
        let body = &http.posts[0].2;
        assert!(body.contains("\"identifier\":\"a@b.c\""));
        assert!(!body.contains("\"email\""));
        assert!(body.contains("\"remember_me\":false"));
        assert!(!body.contains("\"remember_me\":true"));
    }

    #[test]
    fn tokens_send_bearer_and_parse_world_token_field() {
        let mut http = StubHttp::with_responses([r#"{
            "token":"rt",
            "room_key":"rk",
            "wt_ticket":"ticket.jwt",
            "wt_endpoint":"https://gateway.example/wt",
            "room_id":"demo",
            "wire_cap":"wirecap01abcdef"
        }"#]);
        let access = AccessSession {
            access_token: "atk".into(),
        };
        let session = fetch_guest_tokens(
            &mut http,
            "https://world.example",
            "demo",
            &access,
            "sessionpub",
        )
        .unwrap();
        let hdrs = &http.posts[0].1;
        assert!(hdrs
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer atk"));
        let gw = gateway_material(&session);
        assert_eq!(gw.wt_ticket, "ticket.jwt");
        assert_eq!(gw.wt_endpoint, "https://gateway.example/wt");
        assert!(wt_endpoint_matches(&session, "https://gateway.example/wt"));
        assert!(!wt_endpoint_matches(&session, "https://other/wt"));
        assert!(gw.allowed_prefix.ends_with('/'));
        assert_eq!(session.secrets.room_token, "rt");
        assert_eq!(session.secrets.room_key, "rk");
        let gw_dbg = format!("{gw:?}");
        assert!(!gw_dbg.contains("room_token"));
        assert!(!gw_dbg.contains("\"rk\""));
    }

    #[test]
    fn intent_and_snapshot_use_protocol_kinds() {
        let sink = RecordingSink::default();
        let mut session = WtSpaceSession::new(PathLimits::default(), sink);
        send_intent(&mut session, b"sealed").unwrap();
        let wt = WtConnectMaterial {
            wt_ticket: "j".into(),
            wt_endpoint: "https://g".into(),
            room_id: "demo".into(),
            wire_cap: "wirecap01abcdef".into(),
            allowed_prefix: "alchemy/dev/room/demo/wirecap01abcdef/".into(),
        };
        let req = SnapshotOnGapRequest {
            allowed_prefix: "alchemy/dev/room/demo/wirecap01abcdef/",
            query_payload: b"",
        };
        assert_eq!(
            req.key_expr(),
            snapshot_key("alchemy/dev/room/demo/wirecap01abcdef/")
        );
        request_snapshot_on_gap(&mut session, &wt, &req).unwrap();
        assert!(matches!(
            request_snapshot_on_gap(
                &mut session,
                &wt,
                &SnapshotOnGapRequest {
                    allowed_prefix: "alchemy/dev/room/other/wirecap01abcdef/",
                    query_payload: b"",
                }
            ),
            Err(JoinError::PrefixMismatch)
        ));
        let sink = session.sink_mut();
        assert_eq!(sink.datagram.len(), 1);
        assert_eq!(sink.control.len(), 1);
    }

    #[test]
    fn plan_intent_returns_error_not_panic_on_mismatch() {
        let err = plan_intent(
            &[0u8; 2000],
            PathLimits {
                max_datagram_size: 32,
            },
        )
        .unwrap_err();
        assert!(matches!(err, JoinError::Space(_)));
    }

    #[test]
    fn no_refresh_persist_surface_on_public_api() {
        let s = GuestRamSession {
            access: AccessSession {
                access_token: "a".into(),
            },
            secrets: RoomSecrets {
                room_token: "t".into(),
                room_key: "k".into(),
            },
            wt: WtConnectMaterial {
                wt_ticket: "j".into(),
                wt_endpoint: "https://g".into(),
                room_id: "r".into(),
                wire_cap: "wirecap01abcdef".into(),
                allowed_prefix: "alchemy/dev/room/r/wirecap01abcdef/".into(),
            },
        };
        let debug = format!("{s:?}");
        assert!(!debug.contains("refresh"));
    }
}
