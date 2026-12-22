//! Auth-server HTTP endpoints (`/api/v1/auth/*`) and structured error parsing.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;

use super::super::tos_gate::TosInfo;
use super::affiliation::{parse_me_affiliation, MeAffiliation};
use super::session::{AuthSession, AuthUser};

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

/// `GET /api/v1/auth/me`: fetch minimal self-declared operator affiliation for the signed-in user.
///
/// Discards `email`, `verified`, and any raw response fields outside the minimal affiliation model.
pub fn fetch_me(auth_url: &str, access_token: &str) -> Result<MeAffiliation> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/me");
    let resp = ureq::get(&url)
        .set("authorization", &format!("Bearer {access_token}"))
        .call()
        .context("auth me failed")?;
    let body = resp.into_string().context("read auth me body")?;
    parse_me_affiliation(&body).context("parse auth me JSON")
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
