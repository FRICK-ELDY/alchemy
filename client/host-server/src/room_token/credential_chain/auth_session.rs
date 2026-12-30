//! Auth-server login/refresh, release fail-closed env gates, ParentBroker parsing, and typed 401 detection.

use super::super::http::credential_agent;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::fmt;

const DEFAULT_AUTH_URL: &str = "http://127.0.0.1:4002";

/// Debug-only seed credentials (x001e: absent from release binaries).
#[cfg(debug_assertions)]
const DEFAULT_AUTH_USER: &str = "alice";
#[cfg(debug_assertions)]
const DEFAULT_AUTH_PASSWORD: &str = "Password1";

/// How the host renews its auth access JWT (x0025 / x009f).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthCredentialSource {
    /// `AUTH_USER`(+password) / refresh_token three-tier refresh.
    PasswordSession,
    /// Long-lived `ALCHEMY_AUTH_TOKEN` without broker (`expires_in=0`).
    StaticEnv,
    /// Parent `HostSupervisor` pushes access JWT via IPC (x009f). No refresh_token on child.
    ParentBroker,
}

/// Auth session for long-running host (x0025 three-tier refresh / x009f broker).
#[derive(Debug, Clone)]
pub struct HostAuthSession {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// 0 = no scheduled auth soft-refresh. StaticEnv assumes a **long-lived** access JWT.
    /// ParentBroker sets remaining TTL and relies on IPC push before hard expiry.
    pub expires_in: u64,
    pub source: AuthCredentialSource,
}

#[derive(Debug, Deserialize)]
struct AuthSessionJson {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: u64,
}

/// Login to auth-server (or use `ALCHEMY_AUTH_TOKEN` / ParentBroker env / pipe JWT).
///
/// Release (x001e): requires `ALCHEMY_AUTH_TOKEN` or both `AUTH_USER` + `AUTH_PASSWORD`,
/// unless HostSupervisor delivered a ParentBroker JWT on the supervised pipe (s-1224).
/// Debug: may fall back to seed `alice` / `Password1` when env is unset.
///
/// `ALCHEMY_AUTH_TOKEN` without `ALCHEMY_AUTH_BROKER=1`: long-lived (`expires_in=0`).
/// With broker env (x009f): ParentBroker + `ALCHEMY_AUTH_EXPIRES_IN` remaining TTL.
/// Prefer `AUTH_USER`/`AUTH_PASSWORD` (+ `remember_me` refresh) for headless hosts.
pub fn fetch_auth_session(auth_url: &str) -> Result<HostAuthSession> {
    fetch_auth_session_with_pipe_broker(auth_url, None)
}

/// Same as [`fetch_auth_session`], plus an optional ParentBroker JWT from the supervised pipe.
///
/// Durable `AUTH_USER` / env `ALCHEMY_AUTH_TOKEN` still win (parent does not send a pipe JWT
/// on that path). The pipe JWT is never written into process env.
pub fn fetch_auth_session_with_pipe_broker(
    auth_url: &str,
    pipe_broker: Option<&alchemy_protocol::host_ipc::ParentBrokerBootstrap>,
) -> Result<HostAuthSession> {
    if let Ok(token) = std::env::var("ALCHEMY_AUTH_TOKEN") {
        if !token.is_empty() {
            if parent_broker_env_enabled() {
                // Symmetric with parent spawn: never invent TTL=1 on missing env.
                let expires_in = parent_broker_expires_in_from_env().ok_or_else(|| {
                    anyhow!(
                        "ALCHEMY_AUTH_BROKER=1 requires {} ≥ 1 (refuse ~1s hard-expiry fallback)",
                        alchemy_protocol::host_ipc::ENV_AUTH_EXPIRES_IN
                    )
                })?;
                return Ok(HostAuthSession {
                    access_token: token,
                    refresh_token: None,
                    expires_in,
                    source: AuthCredentialSource::ParentBroker,
                });
            }
            return Ok(HostAuthSession {
                access_token: token,
                refresh_token: None,
                expires_in: 0,
                source: AuthCredentialSource::StaticEnv,
            });
        }
    }

    let durable_user = std::env::var("AUTH_USER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if durable_user.is_none() {
        if let Some(broker) = pipe_broker {
            if broker.expires_in == 0 || broker.access_jwt.trim().is_empty() {
                return Err(anyhow!(
                    "supervised ParentBroker JWT requires expires_in ≥ 1 and a non-empty token"
                ));
            }
            return Ok(HostAuthSession {
                access_token: broker.access_jwt.clone(),
                refresh_token: None,
                expires_in: broker.expires_in,
                source: AuthCredentialSource::ParentBroker,
            });
        }
    }

    let (user, password) = auth_login_credentials()?;
    let base = auth_url.trim_end_matches('/');
    let login_url = format!("{base}/api/v1/auth/login");

    let resp: AuthSessionJson = credential_agent()
        .post(&login_url)
        .set("content-type", "application/json")
        // remember_me: long-running host needs refresh_token for three-tier refresh (x0025).
        .send_json(serde_json::json!({
            "identifier": user,
            "password": password,
            "remember_me": true
        }))
        .context("auth login failed (is auth-server up?)")?
        .into_json()
        .context("parse auth session")?;
    if resp.access_token.is_empty() {
        return Err(anyhow!("auth login missing access_token"));
    }
    Ok(HostAuthSession {
        access_token: resp.access_token,
        refresh_token: resp.refresh_token.filter(|s| !s.is_empty()),
        expires_in: resp.expires_in,
        source: AuthCredentialSource::PasswordSession,
    })
}

/// Refresh auth access token (rotating refresh_token when returned).
pub fn refresh_auth_session(auth_url: &str, refresh_token: &str) -> Result<HostAuthSession> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/auth/refresh");
    let resp: AuthSessionJson = credential_agent()
        .post(&url)
        .set("content-type", "application/json")
        .send_json(serde_json::json!({ "refresh_token": refresh_token }))
        .context("auth refresh failed")?
        .into_json()
        .context("parse auth refresh session")?;
    if resp.access_token.is_empty() {
        return Err(anyhow!("auth refresh missing access_token"));
    }
    Ok(HostAuthSession {
        access_token: resp.access_token,
        refresh_token: resp
            .refresh_token
            .filter(|s| !s.is_empty())
            .or_else(|| Some(refresh_token.to_string())),
        expires_in: resp.expires_in,
        source: AuthCredentialSource::PasswordSession,
    })
}

fn parent_broker_env_enabled() -> bool {
    matches!(
        std::env::var(alchemy_protocol::host_ipc::ENV_AUTH_BROKER)
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1") | Some("true") | Some("TRUE")
    )
}

fn parent_broker_expires_in_from_env() -> Option<u64> {
    parent_broker_expires_in_from_env_parse(
        std::env::var(alchemy_protocol::host_ipc::ENV_AUTH_EXPIRES_IN).ok(),
    )
}

/// Parse `ALCHEMY_AUTH_EXPIRES_IN` (testable; absent/0/invalid → `None`).
pub(crate) fn parent_broker_expires_in_from_env_parse(raw: Option<String>) -> Option<u64> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse().ok())
        .filter(|n: &u64| *n > 0)
}

fn auth_login_credentials() -> Result<(String, String)> {
    resolve_auth_login_credentials(
        std::env::var("AUTH_USER").ok().filter(|s| !s.is_empty()),
        std::env::var("AUTH_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty()),
        cfg!(debug_assertions),
    )
}

/// Resolve login credentials.
///
/// - `allow_seed=false`: missing user/password → error (release / fail-closed path).
/// - `allow_seed=true`: debug-only seed fallback; release builds always error if seed is requested.
pub(crate) fn resolve_auth_login_credentials(
    user: Option<String>,
    password: Option<String>,
    allow_seed: bool,
) -> Result<(String, String)> {
    if allow_seed {
        return resolve_with_optional_seed(user, password);
    }
    let user = user.ok_or_else(|| {
        anyhow!(
            "AUTH_USER is required in release (or set ALCHEMY_AUTH_TOKEN); seed defaults are debug-only"
        )
    })?;
    let password = password.ok_or_else(|| {
        anyhow!(
            "AUTH_PASSWORD is required in release (or set ALCHEMY_AUTH_TOKEN); seed defaults are debug-only"
        )
    })?;
    Ok((user, password))
}

#[cfg(debug_assertions)]
fn resolve_with_optional_seed(
    user: Option<String>,
    password: Option<String>,
) -> Result<(String, String)> {
    Ok((
        user.unwrap_or_else(|| DEFAULT_AUTH_USER.to_string()),
        password.unwrap_or_else(|| DEFAULT_AUTH_PASSWORD.to_string()),
    ))
}

#[cfg(not(debug_assertions))]
fn resolve_with_optional_seed(
    _user: Option<String>,
    _password: Option<String>,
) -> Result<(String, String)> {
    Err(anyhow!(
        "seed credentials are debug-only; set AUTH_USER and AUTH_PASSWORD (or ALCHEMY_AUTH_TOKEN)"
    ))
}

/// Auth Bearer rejected by world (`401` + `invalid_auth_token`) — typed for path-b retry.
#[derive(Debug)]
pub struct AuthRejectedError {
    pub status: u16,
    pub body: String,
    /// `"create_room"` or `"issue_host_token"`.
    pub stage: &'static str,
}

impl fmt::Display for AuthRejectedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} failed status={} body={}",
            self.stage, self.status, self.body
        )
    }
}

impl std::error::Error for AuthRejectedError {}

#[derive(Debug, Deserialize)]
struct HttpErrorJson {
    error: String,
}

/// Pure: world JSON body carries `error: "invalid_auth_token"`.
pub fn body_is_invalid_auth_token(body: &str) -> bool {
    serde_json::from_str::<HttpErrorJson>(body)
        .map(|e| e.error == "invalid_auth_token")
        .unwrap_or(false)
}

/// True when an HTTP error indicates the auth Bearer was rejected (wall-expired JWT).
///
/// Prefers typed [`AuthRejectedError`] in the anyhow chain (no message substring matching).
pub fn is_invalid_auth_token_error(err: &anyhow::Error) -> bool {
    for cause in err.chain() {
        if let Some(e) = cause.downcast_ref::<AuthRejectedError>() {
            return e.status == 401 && body_is_invalid_auth_token(&e.body);
        }
    }
    false
}

pub(super) fn auth_rejected_or_anyhow(
    stage: &'static str,
    code: u16,
    body: String,
    fallback: impl FnOnce(String) -> anyhow::Error,
) -> anyhow::Error {
    if code == 401 && body_is_invalid_auth_token(&body) {
        AuthRejectedError {
            status: code,
            body,
            stage,
        }
        .into()
    } else {
        fallback(body)
    }
}

pub fn default_auth_url() -> String {
    std::env::var("AUTH_URL").unwrap_or_else(|_| DEFAULT_AUTH_URL.to_string())
}
