//! Auth-server HTTP session shell (x0018 / x0021).
//!
//! Guarantees: login / register / logout / refresh against existing `/api/v1/auth/*`;
//! refresh deadlines at ~80% of `expires_in` for access and Room Token;
//! 422 bodies surface `errors.detail` / `errors.fields` as human-readable copy (#527).
//! Non-guarantees: in-app email verify token entry, OAuth, OpenXR keyboard.
//! Remember-me refresh body lives in OS vault (`refresh_vault` / x00cf); prefs keep key id.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub use crate::tos_gate::TosInfo;

/// Fraction of TTL at which client re-fetches (P1-1).
pub const TOKEN_REFRESH_FRACTION: f64 = 0.8;

#[derive(Debug, Clone, Deserialize)]
pub struct AuthUser {
    pub user_id: String,
    pub username: String,
    pub email: String,
    /// From auth session payload; absent / false → treat as unverified (#527).
    #[serde(default)]
    pub email_verified: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthSession {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: u64,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub user: AuthUser,
}

#[derive(Debug, Clone, Default)]
pub struct AuthGate {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub username: Option<String>,
    pub room_token: Option<String>,
    /// Compute-host path: JWT `role=host` for Intent re-bind (non-owner takeover · x0081).
    /// Owner take-out uses guest+session / `owner_sub` on the host (x0098) and does not
    /// require this slot. Live Intent / Presence / mTLS stay on [`Self::room_token`]
    /// (`guest` CN — WAN ACL).
    pub host_room_token: Option<String>,
    pub local_sub: Option<String>,
    /// When `Instant::now() >= deadline`, refresh access (None = do not auto-refresh).
    pub access_deadline: Option<Instant>,
    /// Full access JWT expiry (x009f parent→host AUTH_PUSH remaining TTL).
    pub access_hard_expire: Option<Instant>,
    /// When `Instant::now() >= deadline`, re-issue Room Token.
    pub room_deadline: Option<Instant>,
    /// After Room Token refresh: declare new `…/alive/{sub}/{jti}` after the next Intent put (x0022).
    pub liveliness_rebind: bool,
    /// After rebind declare: drop the previous liveliness token on the *following* Intent put.
    /// Keeps old key alive one more put; host also defers liveliness reclaim with grace.
    pub liveliness_retire_prev: bool,
    /// x014b: `allow_p2p` from the latest **guest** Room Token response (the live session Token
    /// in [`Self::room_token`]; `host_room_token` responses are not recorded). `false` when
    /// absent / not joined.
    /// Informational this wave: the voice WAN is Relay-only (mTLS client to the configured
    /// Relay); a `true` value must not open any peer path.
    pub allow_p2p: bool,
}

impl AuthGate {
    pub fn is_authenticated(&self) -> bool {
        self.access_token.is_some()
    }

    pub fn is_joined(&self) -> bool {
        self.room_token.is_some()
    }

    pub fn clear_session(&mut self) {
        self.access_token = None;
        self.refresh_token = None;
        self.username = None;
        self.room_token = None;
        self.allow_p2p = false;
        self.host_room_token = None;
        self.local_sub = None;
        self.access_deadline = None;
        self.access_hard_expire = None;
        self.room_deadline = None;
        self.liveliness_rebind = false;
        self.liveliness_retire_prev = false;
    }

    pub fn apply_auth_session(&mut self, session: AuthSession) {
        self.access_deadline = refresh_deadline(session.expires_in);
        self.access_hard_expire = hard_expire_deadline(session.expires_in);
        self.access_token = Some(session.access_token);
        self.refresh_token = session.refresh_token;
        self.username = Some(session.user.username);
    }

    /// Swap in the access token issued by Terms re-consent (x014a) and **keep** the current
    /// refresh token: `POST /tos` issues no refresh token, and its next rotation already
    /// mints a JWT carrying the updated `tos_version`.
    pub fn apply_reconsent_session(&mut self, session: AuthSession) {
        let keep_refresh = self.refresh_token.take();
        self.apply_auth_session(session);
        if self.refresh_token.is_none() {
            self.refresh_token = keep_refresh;
        }
    }

    /// Remaining access JWT TTL seconds for host AUTH_PUSH (≥1).
    /// `None` when hard expiry is untracked **or already past** (do not push expired JWT).
    pub fn access_expires_in_remaining(&self) -> Option<u64> {
        let at = self.access_hard_expire?;
        let now = Instant::now();
        if now >= at {
            return None;
        }
        let secs = at.duration_since(now).as_secs();
        Some(secs.max(1))
    }

    pub fn apply_room(
        &mut self,
        room_token: String,
        local_sub: String,
        expires_in: u64,
        allow_p2p: bool,
    ) {
        self.room_token = Some(room_token);
        self.allow_p2p = allow_p2p;
        self.local_sub = Some(local_sub);
        self.room_deadline = refresh_deadline(expires_in);
        // Initial join declares liveliness explicitly; refresh sets rebind via `apply_room_refresh`.
        self.liveliness_rebind = false;
        self.liveliness_retire_prev = false;
    }

    /// Room Token refresh: keep join, schedule liveliness rebind after next Intent put.
    /// Caller should also `intent_session.mark_bind_pending()` (x0023).
    pub fn apply_room_refresh(
        &mut self,
        room_token: String,
        local_sub: String,
        expires_in: u64,
        allow_p2p: bool,
    ) {
        self.room_token = Some(room_token);
        self.allow_p2p = allow_p2p;
        self.local_sub = Some(local_sub);
        self.room_deadline = refresh_deadline(expires_in);
        self.liveliness_rebind = true;
        self.liveliness_retire_prev = false;
    }

    pub fn clear_room(&mut self) {
        self.room_token = None;
        self.allow_p2p = false;
        self.host_room_token = None;
        self.local_sub = None;
        self.room_deadline = None;
        self.liveliness_rebind = false;
        self.liveliness_retire_prev = false;
    }

    pub fn set_host_room_token(&mut self, token: Option<String>) {
        self.host_room_token = token;
    }
}

/// Instant at which a token with `expires_in` seconds should be refreshed, or `None` if TTL is 0.
pub fn refresh_deadline(expires_in: u64) -> Option<Instant> {
    if expires_in == 0 {
        return None;
    }
    let secs = ((expires_in as f64) * TOKEN_REFRESH_FRACTION).floor() as u64;
    Some(Instant::now() + Duration::from_secs(secs.max(1)))
}

/// Instant at which a token with `expires_in` is fully expired, or `None` if TTL is 0.
pub fn hard_expire_deadline(expires_in: u64) -> Option<Instant> {
    if expires_in == 0 {
        return None;
    }
    Some(Instant::now() + Duration::from_secs(expires_in))
}

/// Auth HTTP failure with a human message and the original status (#527).
///
/// Kept in the `anyhow` chain so [`is_http_status`] still sees 401 for login recovery copy.
/// `field_keys` preserves JSON object order from `errors.fields` for UI focus.
#[derive(Debug)]
pub struct AuthHttpError {
    pub status: u16,
    pub message: String,
    /// Wire field names in response order (`email`, `password`, …). Empty when only `detail`.
    pub field_keys: Vec<String>,
}

impl std::fmt::Display for AuthHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AuthHttpError {}

/// True when any cause in `err` is an HTTP response with `status` (e.g. login 401).
pub(crate) fn is_http_status(err: &anyhow::Error, status: u16) -> bool {
    err.chain().any(|cause| {
        if let Some(e) = cause.downcast_ref::<AuthHttpError>() {
            return e.status == status;
        }
        matches!(
            cause.downcast_ref::<ureq::Error>(),
            Some(ureq::Error::Status(code, _)) if *code == status
        )
    })
}

#[derive(Debug, Deserialize)]
struct AuthErrorEnvelope {
    errors: AuthErrorBody,
}

#[derive(Debug, Deserialize)]
struct AuthErrorBody {
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    fields: BTreeMap<String, Vec<String>>,
}

/// Register form / client-gate order for focus + message join (left-to-right, then Birthday).
const FIELD_FOCUS_ORDER: &[&str] = &[
    "username",
    "email",
    "password",
    "birthday",
    "tos_agreed",
    "identifier",
];

const AUTH_ERROR_MESSAGE_MAX: usize = 160;

/// Turn auth-server JSON error bodies into short UI copy (#527).
///
/// Prefers per-field messages (`email` → "Email is required"); falls back to `detail`,
/// then a bare status code. Never returns the request URL (ureq's default Display).
#[cfg(test)]
pub(crate) fn format_auth_http_error(status: u16, body: &str) -> String {
    parse_auth_http_error(status, body).message
}

/// Parse status + body into [`AuthHttpError`] (message + ordered field keys).
pub fn parse_auth_http_error(status: u16, body: &str) -> AuthHttpError {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return AuthHttpError {
            status,
            message: truncate_ui(format!("request failed (HTTP {status})")),
            field_keys: Vec::new(),
        };
    }
    if let Ok(parsed) = serde_json::from_str::<AuthErrorEnvelope>(trimmed) {
        let mut field_keys = Vec::new();
        let mut parts = Vec::new();
        for key in FIELD_FOCUS_ORDER {
            if let Some(messages) = parsed.errors.fields.get(*key) {
                if messages.is_empty() {
                    continue;
                }
                field_keys.push((*key).to_string());
                for msg in messages {
                    parts.push(humanize_field_error(key, msg));
                }
            }
        }
        for (field, messages) in &parsed.errors.fields {
            if messages.is_empty() || field_keys.iter().any(|k| k == field) {
                continue;
            }
            field_keys.push(field.clone());
            for msg in messages {
                parts.push(humanize_field_error(field, msg));
            }
        }
        if !parts.is_empty() {
            return AuthHttpError {
                status,
                message: truncate_ui(parts.join("; ")),
                field_keys,
            };
        }
        if let Some(detail) = parsed
            .errors
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            return AuthHttpError {
                status,
                message: truncate_ui(detail.to_string()),
                field_keys,
            };
        }
    }
    AuthHttpError {
        status,
        message: truncate_ui(format!("request failed (HTTP {status})")),
        field_keys: Vec::new(),
    }
}

fn truncate_ui(mut s: String) -> String {
    if s.chars().count() > AUTH_ERROR_MESSAGE_MAX {
        s = s.chars().take(AUTH_ERROR_MESSAGE_MAX).collect();
        s.push_str("...");
    }
    s
}

fn humanize_field_error(field: &str, message: &str) -> String {
    let label = match field {
        "email" => "Email",
        "username" => "Username",
        "password" => "Password",
        "birthday" => "Birthday",
        "tos_agreed" => "Terms of Service",
        "identifier" => "Username or email",
        other => other,
    };
    let msg = message.trim();
    if msg.is_empty() {
        return label.to_string();
    }
    // "is required" → "Email is required"; keep longer validator text as-is after the label.
    if msg.eq_ignore_ascii_case("is required") || msg.eq_ignore_ascii_case("required") {
        format!("{label} is required")
    } else {
        format!("{label}: {msg}")
    }
}

fn send_auth_json(url: &str, body: serde_json::Value, action: &str) -> Result<ureq::Response> {
    match ureq::post(url)
        .set("content-type", "application/json")
        .send_json(body)
    {
        Ok(resp) => Ok(resp),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(parse_auth_http_error(code, &body).into())
        }
        Err(err) => Err(err).with_context(|| format!("auth {action} failed")),
    }
}

pub fn login(
    auth_url: &str,
    identifier: &str,
    password: &str,
    remember_me: bool,
) -> Result<AuthSession> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/login");
    let resp = send_auth_json(
        &url,
        serde_json::json!({
            "identifier": identifier,
            "password": password,
            "remember_me": remember_me,
        }),
        "login",
    )?;
    parse_session(resp)
}

pub fn register(
    auth_url: &str,
    username: &str,
    email: &str,
    password: &str,
    birthday: &str,
    tos_agreed: bool,
    remember_me: bool,
) -> Result<AuthSession> {
    if !tos_agreed {
        bail!("Agree to the Terms of Service to register");
    }
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/register");
    let resp = send_auth_json(
        &url,
        serde_json::json!({
            "username": username,
            "email": email,
            "password": password,
            "birthday": birthday,
            "tos_agreed": tos_agreed,
            "remember_me": remember_me,
        }),
        "register",
    )?;
    parse_session(resp)
}

pub fn logout(auth_url: &str, access_token: &str, refresh_token: Option<&str>) -> Result<()> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/logout");
    let body = if let Some(rt) = refresh_token {
        serde_json::json!({ "refresh_token": rt })
    } else {
        serde_json::json!({})
    };
    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &format!("Bearer {access_token}"))
        .send_json(body)
    {
        Ok(_) => Ok(()),
        Err(err) => {
            // Local clear still required by Slice contract; treat network/API failure as soft.
            log::warn!("auth logout API failed (local session still cleared): {err}");
            Ok(())
        }
    }
}

pub fn refresh(auth_url: &str, refresh_token: &str) -> Result<AuthSession> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/refresh");
    let resp = ureq::post(&url)
        .set("content-type", "application/json")
        .send_json(serde_json::json!({ "refresh_token": refresh_token }))
        .context("auth refresh failed")?;
    parse_session(resp)
}

/// Result of `POST /api/v1/auth/tos` (x014a).
#[derive(Debug)]
pub enum TosAccept {
    /// Consent recorded for the version that was sent; carries the re-issued access token.
    Accepted(AuthSession),
    /// The Terms changed after the client displayed them (`409`): nothing was recorded.
    /// Carries the latest version + URL to show again.
    Stale(TosInfo),
}

/// `GET /api/v1/auth/tos`: the currently published Terms version and its version-fixed URL.
pub fn fetch_tos_info(auth_url: &str, access_token: &str) -> Result<TosInfo> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/tos");
    let resp = ureq::get(&url)
        .set("authorization", &format!("Bearer {access_token}"))
        .call()
        .context("auth tos info failed")?;
    let info: TosInfo = resp.into_json().context("parse tos info JSON")?;
    if info.tos_version.is_empty() || info.tos_url.is_empty() {
        bail!("auth tos info missing tos_version / tos_url");
    }
    Ok(info)
}

/// `POST /api/v1/auth/tos`: explicit consent bound to `shown_version` (the version the user was
/// looking at). Never substitutes a newer version: a mismatch comes back as [`TosAccept::Stale`].
pub fn accept_tos(auth_url: &str, access_token: &str, shown_version: &str) -> Result<TosAccept> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/tos");
    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &format!("Bearer {access_token}"))
        .send_json(serde_json::json!({
            "tos_version": shown_version,
            "tos_agreed": true,
        })) {
        Ok(resp) => Ok(TosAccept::Accepted(parse_session(resp)?)),
        Err(ureq::Error::Status(409, resp)) => {
            let info: TosInfo = resp.into_json().context("parse stale tos JSON")?;
            if info.tos_version.is_empty() || info.tos_url.is_empty() {
                bail!("auth tos 409 missing tos_version / tos_url");
            }
            Ok(TosAccept::Stale(info))
        }
        Err(err) => Err(err).context("auth tos accept failed"),
    }
}

fn parse_session(resp: ureq::Response) -> Result<AuthSession> {
    let status = resp.status();
    let session: AuthSession = resp.into_json().context("parse auth session JSON")?;
    if session.access_token.is_empty() {
        bail!("auth session missing access_token (HTTP {status})");
    }
    Ok(session)
}

/// CI / smoke: env token or AUTH_USER login (no UI).
///
/// Release (x001e): `AUTH_USER` requires `AUTH_PASSWORD` (no seed default).
/// Debug: may default password to `Password1` when only `AUTH_USER` is set.
pub fn try_silent_session(auth_url: &str) -> Result<Option<AuthSession>> {
    if let Ok(token) = std::env::var("ALCHEMY_AUTH_TOKEN") {
        if !token.is_empty() {
            return Ok(Some(AuthSession {
                access_token: token,
                token_type: "Bearer".into(),
                expires_in: 0,
                refresh_token: None,
                user: AuthUser {
                    user_id: "env".into(),
                    username: std::env::var("AUTH_USER").unwrap_or_else(|_| "env".into()),
                    email: String::new(),
                    email_verified: false,
                },
            }));
        }
    }
    let Ok(user) = std::env::var("AUTH_USER") else {
        return Ok(None);
    };
    if user.is_empty() {
        return Ok(None);
    }
    let password = match std::env::var("AUTH_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => {
            #[cfg(debug_assertions)]
            {
                "Password1".into()
            }
            #[cfg(not(debug_assertions))]
            {
                bail!(
                    "AUTH_PASSWORD is required in release when AUTH_USER is set (seed defaults are debug-only)"
                );
            }
        }
    };
    // remember_me so refresh_token is issued (x0021 P1-1 access refresh on silent/smoke).
    Ok(Some(login(auth_url, &user, &password, true)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_err(code: u16) -> anyhow::Error {
        let resp = ureq::Response::new(code, "status", "").expect("response");
        anyhow::Error::new(ureq::Error::Status(code, resp)).context("auth login failed")
    }

    #[test]
    fn is_http_status_matches_only_the_given_code_through_context() {
        assert!(is_http_status(&status_err(401), 401));
        assert!(!is_http_status(&status_err(500), 401));
        assert!(!is_http_status(&anyhow::anyhow!("network down"), 401));
        let auth_http = anyhow::Error::new(AuthHttpError {
            status: 401,
            message: "invalid credentials".into(),
            field_keys: Vec::new(),
        });
        assert!(is_http_status(&auth_http, 401));
        assert!(!is_http_status(&auth_http, 422));
    }

    #[test]
    fn parse_auth_http_error_keeps_field_order_for_focus() {
        let body =
            r#"{"errors":{"detail":"x","fields":{"email":["is required"],"password":["is required"]}}}"#;
        let parsed = parse_auth_http_error(422, body);
        assert_eq!(parsed.field_keys, vec!["email", "password"]);
        assert!(parsed.message.starts_with("Email is required"));
    }

    #[test]
    fn parse_auth_http_error_skips_empty_field_arrays() {
        let body = r#"{"errors":{"fields":{"email":[],"username":["is required"]}}}"#;
        let parsed = parse_auth_http_error(422, body);
        assert_eq!(parsed.field_keys, vec!["username"]);
        assert_eq!(parsed.message, "Username is required");
    }

    #[test]
    fn auth_gate_clear_resets_join() {
        let mut g = AuthGate::default();
        g.apply_auth_session(AuthSession {
            access_token: "a".into(),
            token_type: "Bearer".into(),
            expires_in: 1,
            refresh_token: Some("r".into()),
            user: AuthUser {
                user_id: "u".into(),
                username: "alice".into(),
                email: "a@b.c".into(),
                email_verified: true,
            },
        });
        g.apply_room("rt".into(), "sub".into(), 300, true);
        g.set_host_room_token(Some("hrt".into()));
        assert!(g.is_authenticated());
        assert!(g.is_joined());
        assert!(g.host_room_token.is_some());
        assert!(g.room_deadline.is_some());
        assert!(g.access_deadline.is_some());
        assert!(g.access_hard_expire.is_some());
        assert!(g.access_expires_in_remaining().is_some_and(|s| s >= 1));
        assert!(g.allow_p2p);
        g.clear_session();
        assert!(!g.is_authenticated());
        assert!(!g.is_joined());
        assert!(!g.allow_p2p);
        assert!(g.host_room_token.is_none());
        assert!(g.room_deadline.is_none());
        assert!(g.access_deadline.is_none());
        assert!(g.access_hard_expire.is_none());
    }

    #[test]
    fn allow_p2p_follows_room_token_and_clears_on_leave() {
        let mut g = AuthGate::default();
        assert!(!g.allow_p2p, "fail-closed default");
        g.apply_room("rt".into(), "sub".into(), 300, false);
        assert!(!g.allow_p2p);
        g.apply_room_refresh("rt2".into(), "sub".into(), 300, true);
        assert!(g.allow_p2p);
        g.apply_room_refresh("rt3".into(), "sub".into(), 300, false);
        assert!(!g.allow_p2p);
        g.apply_room_refresh("rt4".into(), "sub".into(), 300, true);
        g.clear_room();
        assert!(!g.allow_p2p);
    }

    fn session_with_refresh(access: &str, refresh: Option<&str>) -> AuthSession {
        AuthSession {
            access_token: access.into(),
            token_type: "Bearer".into(),
            expires_in: 900,
            refresh_token: refresh.map(str::to_string),
            user: AuthUser {
                user_id: "u".into(),
                username: "alice".into(),
                email: "a@b.c".into(),
                email_verified: true,
            },
        }
    }

    #[test]
    fn format_auth_http_error_prefers_field_messages() {
        let body = r#"{"errors":{"detail":"email required","fields":{"email":["is required"]}}}"#;
        assert_eq!(format_auth_http_error(422, body), "Email is required");
        let multi = r#"{"errors":{"fields":{"email":["is required"],"username":["is required"]}}}"#;
        assert_eq!(
            format_auth_http_error(422, multi),
            "Username is required; Email is required"
        );
        assert_eq!(
            format_auth_http_error(422, r#"{"errors":{"detail":"could not create account"}}"#),
            "could not create account"
        );
        assert_eq!(
            format_auth_http_error(422, ""),
            "request failed (HTTP 422)"
        );
    }

    #[test]
    fn auth_user_defaults_email_verified_false() {
        let user: AuthUser = serde_json::from_str(
            r#"{"user_id":"u","username":"a","email":"a@b.c"}"#,
        )
        .expect("AuthUser");
        assert!(!user.email_verified);
    }

    #[test]
    fn reconsent_session_swaps_access_and_keeps_refresh() {
        let mut g = AuthGate::default();
        g.apply_auth_session(session_with_refresh("old", Some("r1")));
        // POST /tos issues no refresh token.
        g.apply_reconsent_session(session_with_refresh("new", None));
        assert_eq!(g.access_token.as_deref(), Some("new"));
        assert_eq!(g.refresh_token.as_deref(), Some("r1"));
        assert!(g.access_deadline.is_some());
        assert!(g.access_hard_expire.is_some());
    }

    #[test]
    fn reconsent_session_takes_a_refresh_token_if_one_is_ever_issued() {
        let mut g = AuthGate::default();
        g.apply_auth_session(session_with_refresh("old", Some("r1")));
        g.apply_reconsent_session(session_with_refresh("new", Some("r2")));
        assert_eq!(g.refresh_token.as_deref(), Some("r2"));
    }

    #[test]
    fn access_expires_in_remaining_none_when_expired() {
        let mut g = AuthGate::default();
        g.access_hard_expire = Some(Instant::now() - Duration::from_secs(1));
        assert!(g.access_expires_in_remaining().is_none());
    }

    #[test]
    fn refresh_deadline_none_when_ttl_zero() {
        assert!(refresh_deadline(0).is_none());
    }

    #[test]
    fn refresh_deadline_at_80_percent() {
        let before = Instant::now();
        let d = refresh_deadline(100).expect("deadline");
        let after = Instant::now();
        let wait = d.saturating_duration_since(before);
        assert!(
            wait.as_secs() >= 79 && wait.as_secs() <= 81,
            "wait={wait:?}"
        );
        let _ = after;
    }
}
