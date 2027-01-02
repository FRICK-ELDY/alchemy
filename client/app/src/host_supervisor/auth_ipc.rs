//! Pipe IPC operations (`AUTH_PUSH`, `KICK_EVICT`) and ParentBroker durable-auth gating.

use alchemy_protocol::host_ipc;
use anyhow::{bail, Context, Result};
use std::time::Duration;

use super::supervisor::{HostSupervisor, Phase};

impl HostSupervisor {
    /// Push a fresh access JWT to a Running supervised host (x009f ParentBroker).
    ///
    /// No-op when Idle / not broker path / missing pipe IPC. A timed-out or
    /// unexpected pipe reply desynchronizes IPC; this path then restarts the
    /// supervised host instead of sending another AUTH_PUSH on the same pipe.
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
        let (pipe, ipc_token) = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running {
                    pipe, ipc_token, ..
                } => (std::sync::Arc::clone(pipe), ipc_token.clone()),
                _ => return Ok(()),
            }
        };
        self.remember_broker(token, expires_in);
        if pipe.is_desynced() {
            return self.restart_after_pipe_desync(Some(token), Some(expires_in));
        }
        match pipe.request_auth_push(&ipc_token, expires_in, token) {
            Ok(()) => {
                log::info!("host supervisor: AUTH_PUSH ok (expires_in={expires_in}s)");
                Ok(())
            }
            Err(err) if pipe.is_desynced() => {
                log::warn!(
                    "host supervisor: AUTH_PUSH pipe desynchronized; restarting host: {err:#}"
                );
                self.restart_after_pipe_desync(Some(token), Some(expires_in))
            }
            Err(err) => Err(err).context("AUTH_PUSH to host"),
        }
    }

    /// After a timed-out or unexpected pipe reply, respawn the supervised host.
    ///
    /// Nested restart is refused (`pipe_recovery`). Success requires a Running child
    /// whose fresh pipe accepts AUTH_PUSH when ParentBroker credentials are present.
    fn restart_after_pipe_desync(
        &self,
        access_token: Option<&str>,
        expires_in: Option<u64>,
    ) -> Result<()> {
        if self.is_exit_latched() {
            bail!("client exit latched — not restarting host after pipe desync");
        }
        if self
            .pipe_recovery
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            bail!("pipe desync recovery already in progress");
        }
        let _guard = PipeRecoveryGuard(&self.pipe_recovery);
        let room = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            g.active_room_id.clone()
        };
        let Some(room) = room else {
            bail!("no active room to restart host after pipe desync");
        };
        log::warn!("host supervisor: restarting local host after pipe IPC desync room_id={room}");
        self.ensure_running_for_room(&room, access_token, expires_in)
            .context("restart host after pipe IPC desync")?;
        if !self.is_running() {
            bail!("host not running after pipe desync restart");
        }
        if parent_env_prefers_durable_auth() {
            return Ok(());
        }
        match (access_token, expires_in) {
            (Some(tok), Some(exp)) if exp >= 1 => self.push_access_token_synced(tok, exp),
            _ => Ok(()),
        }
    }

    /// AUTH_PUSH on the current Running pipe. Never restarts the host.
    fn push_access_token_synced(&self, access_token: &str, expires_in: u64) -> Result<()> {
        let token = access_token.trim();
        let (pipe, ipc_token) = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running {
                    pipe, ipc_token, ..
                } => (std::sync::Arc::clone(pipe), ipc_token.clone()),
                _ => bail!("host not running for AUTH_PUSH after pipe desync restart"),
            }
        };
        if pipe.is_desynced() {
            bail!("host pipe still desynchronized after restart");
        }
        pipe.request_auth_push(&ipc_token, expires_in, token)
            .context("AUTH_PUSH to host after pipe desync restart")?;
        log::info!(
            "host supervisor: AUTH_PUSH ok after pipe desync restart (expires_in={expires_in}s)"
        );
        Ok(())
    }

    fn remember_broker(&self, access_token: &str, expires_in: u64) {
        if let Ok(mut slot) = self.last_broker.lock() {
            *slot = Some((
                access_token.to_string(),
                expires_in,
                std::time::Instant::now(),
            ));
        }
    }

    /// Remaining ParentBroker TTL for a desync restart. `None` if missing or expired.
    fn broker_for_restart(&self) -> Option<(String, u64)> {
        let slot = self.last_broker.lock().ok()?;
        let (tok, exp, remembered_at) = slot.as_ref()?;
        let elapsed = remembered_at.elapsed().as_secs();
        if *exp <= elapsed {
            return None;
        }
        Some((tok.clone(), exp - elapsed))
    }

    /// After owner kick HTTP success: ask the local host to reclaim Presence and sync keys (#405).
    ///
    /// No-op when Idle / missing pipe IPC. Failures are logged by callers; world deny+rotate
    /// still holds — host epoch probe (~3s) is the fallback for API-only kicks.
    /// A timed-out or unexpected reply desynchronizes the pipe; this path then restarts
    /// the supervised host and retries KICK_EVICT on the fresh pipe.
    pub fn request_kick_evict(&self, sub: &str) -> Result<()> {
        let sub = sub.trim();
        if sub.is_empty() {
            bail!("empty sub for KICK_EVICT");
        }
        if sub.contains(char::is_whitespace) {
            bail!("kick sub must not contain whitespace");
        }
        let (pipe, ipc_token) = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running {
                    pipe, ipc_token, ..
                } => (std::sync::Arc::clone(pipe), ipc_token.clone()),
                _ => return Ok(()),
            }
        };
        if pipe.is_desynced() {
            return self.recover_kick_after_desync(sub);
        }
        match pipe.request_kick_evict(&ipc_token, sub) {
            Ok(()) => {
                log::info!("host supervisor: KICK_EVICT ok sub={sub}");
                Ok(())
            }
            Err(err) if pipe.is_desynced() => {
                log::warn!(
                    "host supervisor: KICK_EVICT pipe desynchronized; restarting host: {err:#}"
                );
                self.recover_kick_after_desync(sub)
            }
            Err(err) => Err(err).context("KICK_EVICT to host"),
        }
    }

    /// Restart after KICK_EVICT desync, then retry the kick on the fresh host.
    ///
    /// ParentBroker restart needs the last AUTH_PUSH credentials. Durable parent env
    /// can respawn without a UI JWT. World deny+rotate still holds if restart fails.
    fn recover_kick_after_desync(&self, sub: &str) -> Result<()> {
        let broker = self.broker_for_restart();
        if parent_env_prefers_durable_auth() {
            self.restart_after_pipe_desync(None, None)?;
        } else if let Some((tok, exp)) = broker.as_ref() {
            self.restart_after_pipe_desync(Some(tok.as_str()), Some(*exp))?;
        } else {
            bail!("KICK_EVICT pipe desynchronized; restart requires ParentBroker token");
        }
        let (pipe, ipc_token) = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running {
                    pipe, ipc_token, ..
                } => (std::sync::Arc::clone(pipe), ipc_token.clone()),
                _ => bail!("host not running after KICK_EVICT desync restart"),
            }
        };
        pipe.request_kick_evict(&ipc_token, sub)
            .context("KICK_EVICT to host after pipe desync restart")?;
        log::info!("host supervisor: KICK_EVICT ok after pipe desync restart sub={sub}");
        Ok(())
    }

    /// Best-effort AUTH_PUSH with short retries (ParentBroker hard-expiry is sensitive).
    ///
    /// Callers that hold `auth` must **clone** token + `expires_in` and drop the lock
    /// before calling — IPC timeouts can take seconds. Do not add `&AuthGate` helpers
    /// that invite holding `MutexGuard` across this path.
    pub fn push_access_token_retry(&self, access_token: &str, expires_in: u64) {
        const ATTEMPTS: u32 = 3;
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 1..=ATTEMPTS {
            match self.push_access_token(access_token, expires_in) {
                Ok(()) => {
                    // A failed desync restart leaves Idle; later AUTH_PUSH is a no-op Ok.
                    // Do not treat that as recovery success — try to spawn again.
                    if last_err.is_some() && !self.is_running() {
                        let room = std::env::var("ROOM_ID").unwrap_or_else(|_| "local".into());
                        match self.ensure_running_for_room(
                            &room,
                            Some(access_token),
                            Some(expires_in),
                        ) {
                            Ok(()) if self.is_running() => return,
                            Ok(()) => {
                                last_err = Some(anyhow::anyhow!(
                                    "host not running after AUTH_PUSH recovery respawn"
                                ));
                            }
                            Err(err) => last_err = Some(err),
                        }
                    } else {
                        return;
                    }
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
            if attempt < ATTEMPTS {
                if let Some(err) = last_err.as_ref() {
                    log::warn!("parent AUTH_PUSH attempt {attempt}/{ATTEMPTS} failed: {err:#}");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if let Some(err) = last_err {
            if self.owns_local_host() {
                log::error!(
                    "parent AUTH_PUSH failed after {ATTEMPTS} attempts (host may hard-expire): {err:#}"
                );
            } else {
                log::warn!("parent AUTH_PUSH failed after {ATTEMPTS} attempts: {err:#}");
            }
        } else if !self.is_running() {
            log::warn!(
                "parent AUTH_PUSH failed after {ATTEMPTS} attempts: host not running after recovery"
            );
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
    host_ipc::make_ipc_token()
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

struct PipeRecoveryGuard<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for PipeRecoveryGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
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
