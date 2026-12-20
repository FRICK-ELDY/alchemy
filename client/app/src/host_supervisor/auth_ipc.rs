//! Loopback IPC operations (`AUTH_PUSH`, `KICK_EVICT`) and ParentBroker durable-auth gating.

use alchemy_protocol::host_ipc;
use anyhow::{bail, Context, Result};
use std::time::{Duration, Instant};

use super::supervisor::{HostSupervisor, Phase};

impl HostSupervisor {
    /// Push a fresh access JWT to a Running supervised host (x009f ParentBroker).
    ///
    /// No-op when Idle / not broker path / missing loopback IPC. Failures are returned
    /// so callers can retry or surface status without killing the host.
    pub fn push_access_token(&self, access_token: &str, expires_in: u64) -> Result<()> {
        let token = access_token.trim();
        if token.is_empty() {
            bail!("empty access token for AUTH_PUSH");
        }
        if expires_in == 0 {
            bail!("expires_in must be ≥1 for AUTH_PUSH");
        }
        if parent_env_prefers_durable_auth() {
            return Ok(());
        }
        let (ipc_addr, ipc_token) = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running {
                    ipc_addr,
                    ipc_token,
                    ..
                } => (ipc_addr.clone(), ipc_token.clone()),
                _ => return Ok(()),
            }
        };
        if !host_ipc::is_loopback_addr(&ipc_addr) {
            bail!("host IPC addr not loopback: {ipc_addr}");
        }
        host_ipc::request_auth_push(&ipc_addr, &ipc_token, expires_in, token)
            .context("AUTH_PUSH to host")?;
        log::info!("host supervisor: AUTH_PUSH ok (expires_in={expires_in}s)");
        Ok(())
    }

    /// After owner kick HTTP success: ask the local host to reclaim Presence and sync keys (#405).
    ///
    /// No-op when Idle / missing loopback IPC. Failures are logged by callers; world deny+rotate
    /// still holds — host epoch probe (~3s) is the fallback for API-only kicks.
    pub fn request_kick_evict(&self, sub: &str) -> Result<()> {
        let sub = sub.trim();
        if sub.is_empty() {
            bail!("empty sub for KICK_EVICT");
        }
        if sub.contains(char::is_whitespace) {
            bail!("kick sub must not contain whitespace");
        }
        let (ipc_addr, ipc_token) = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running {
                    ipc_addr,
                    ipc_token,
                    ..
                } => (ipc_addr.clone(), ipc_token.clone()),
                _ => return Ok(()),
            }
        };
        if !host_ipc::is_loopback_addr(&ipc_addr) {
            bail!("host IPC addr not loopback: {ipc_addr}");
        }
        host_ipc::request_kick_evict(&ipc_addr, &ipc_token, sub).context("KICK_EVICT to host")?;
        log::info!("host supervisor: KICK_EVICT ok sub={sub}");
        Ok(())
    }

    /// Best-effort AUTH_PUSH with short retries (ParentBroker hard-expiry is sensitive).
    ///
    /// Callers that hold `auth` must **clone** token + `expires_in` and drop the lock
    /// before calling — IPC timeouts can take seconds. Do not add `&AuthGate` helpers
    /// that invite holding `MutexGuard` across this path.
    pub fn push_access_token_retry(&self, access_token: &str, expires_in: u64) {
        const ATTEMPTS: u32 = 3;
        for attempt in 1..=ATTEMPTS {
            match self.push_access_token(access_token, expires_in) {
                Ok(()) => return,
                Err(err) if attempt == ATTEMPTS => {
                    if self.owns_local_host() {
                        log::error!(
                            "parent AUTH_PUSH failed after {ATTEMPTS} attempts (host may hard-expire): {err:#}"
                        );
                    } else {
                        log::warn!("parent AUTH_PUSH failed after {ATTEMPTS} attempts: {err:#}");
                    }
                }
                Err(err) => {
                    log::warn!("parent AUTH_PUSH attempt {attempt}/{ATTEMPTS} failed: {err:#}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    pub(super) fn same_room_auth_push(
        &self,
        auth_access_token: Option<&str>,
        auth_expires_in: Option<u64>,
    ) -> Result<()> {
        match same_room_auth_push_inner(
            parent_env_prefers_durable_auth(),
            auth_access_token,
            auth_expires_in,
        )? {
            SameRoomAuthAction::None => Ok(()),
            SameRoomAuthAction::Push { token, expires_in } => {
                self.push_access_token_retry(&token, expires_in);
                Ok(())
            }
        }
    }
}

pub(super) fn make_token() -> String {
    // Local IPC secret only. blake3 mixes pid / time / thread / stack address.
    // Cryptographic `getrandom` can replace this once a direct dependency is approved.
    let anchor = 0u8;
    let mix = format!(
        "alchemy-host-ipc-{}-{:?}-{:?}-{:p}",
        std::process::id(),
        Instant::now(),
        std::thread::current().id(),
        &anchor as *const u8
    );
    let hex = blake3::hash(mix.as_bytes()).to_hex();
    hex[..32].to_string()
}

/// Same-room Running: push when UI handoff has token+TTL; refuse token without TTL
/// (symmetric with ParentBroker spawn). Durable parent env skips push.
pub(super) fn same_room_auth_push_inner(
    prefers_durable: bool,
    auth_access_token: Option<&str>,
    auth_expires_in: Option<u64>,
) -> Result<SameRoomAuthAction> {
    let ui_tok = auth_access_token.map(str::trim).filter(|s| !s.is_empty());
    match (ui_tok, auth_expires_in) {
        (None, _) => Ok(SameRoomAuthAction::None),
        (Some(_), _) if prefers_durable => Ok(SameRoomAuthAction::None),
        (Some(tok), Some(exp)) if exp >= 1 => Ok(SameRoomAuthAction::Push {
            token: tok.to_string(),
            expires_in: exp,
        }),
        (Some(_), exp) => Err(anyhow::anyhow!(
            "same-room Host requires expires_in ≥ 1 to AUTH_PUSH ParentBroker child (got {exp:?})"
        )),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SameRoomAuthAction {
    None,
    Push { token: String, expires_in: u64 },
}

/// True when parent env already has a host login path — do **not** overlay a
/// short-lived UI access JWT as `ALCHEMY_AUTH_TOKEN` (host would prefer that and
/// skip `AUTH_USER` / debug seed password).
///
/// `AUTH_USER` alone counts (debug host fills seed password). `AUTH_PASSWORD` alone
/// does not — release host still needs a user, and UI token may be the only way in.
pub(crate) fn parent_env_prefers_durable_auth() -> bool {
    prefers_durable_auth(
        std::env::var("AUTH_USER").ok().as_deref(),
        std::env::var("AUTH_PASSWORD").ok().as_deref(),
        std::env::var("ALCHEMY_AUTH_TOKEN").ok().as_deref(),
    )
}

/// Pure durable-auth gate (testable without mutating process env).
pub(crate) fn prefers_durable_auth(
    auth_user: Option<&str>,
    auth_password: Option<&str>,
    alchemy_auth_token: Option<&str>,
) -> bool {
    let _ = auth_password; // documented: password alone is not enough to skip UI token
    let user = auth_user.map(str::trim).filter(|s| !s.is_empty());
    let tok = alchemy_auth_token.map(str::trim).filter(|s| !s.is_empty());
    user.is_some() || tok.is_some()
}
