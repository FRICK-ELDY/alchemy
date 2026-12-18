//! On-demand local `host-server` child (replaces alchemy-launcher PM).
//!
//! Guarantees:
//! - Spawn only on host path ([`HostSupervisor::ensure_running`]); Join leaves it idle
//! - Ready file `ipc=127.0.0.1:port` after host IPC bind (not after first frame)
//! - Windows: Job Object `KILL_ON_JOB_CLOSE` when child is the real host binary
//! - Linux: `PR_SET_PDEATHSIG` on the spawned process image, forked from a
//!   **process-lifetime** helper thread (PDEATHSIG tracks the forking *thread*,
//!   not the process — ephemeral `auth-http` callers must not fork; see #425)
//! - Graceful stop: localhost IPC `SHUTDOWN` then wait (exit 0)
//! - `ensure_running` does **not** hold the state mutex across ready-wait; Exit can cancel
//! - [`Self::latch_exit_and_shutdown`] sticks an exit latch that `ensure_running` never clears
//!   (so Exit during Start's HTTP phase cannot be undone by a later ensure clearing cancel)
//!
//! Non-guarantees:
//! - Exit Client only / host kept after client exit (abolished)
//! - host crash auto-restart / launcher discovery LOOKUP
//! - Handover success (see [`request_handover_stub`]; MVP fails → room ends)
//! - macOS hard-kill orphan prevention (Drop best-effort kill only)
//! - Crash 道連れ when spawning via `cargo run -p host-server` (PDEATHSIG/Job attach to
//!   cargo, not the eventual host binary — use `ALCHEMY_HOST_BIN` or adjacent exe)
//! - Dev (`target/debug|release` sibling): always spawn the **exe**. If the sibling is
//!   already present, use it without running `cargo build` (a workspace build often links
//!   `host-server` before `alchemy-client`, so `host.mtime < client.mtime` is normal and
//!   must not trigger a rebuild on every launch; see #433). Only when the sibling is
//!   **missing** does [`spawn_warm_dev_host_bin`] / `host_command` run one
//!   `cargo build -p host-server` (not `cargo run`). Non-artifact dirs (shipped bundles)
//!   never run `cargo build`, and when an adjacent `host-server` exe is present they never
//!   invoke `cargo` at all. (**no timeout / Enter progress** on missing-sibling sync build
//!   — accepted for local target/dev only; ship with `ALCHEMY_HOST_BIN` or an adjacent exe)
//! - Leave/Logout do **not** stop the supervised host (only Exit / failed Start / Drop)
//! - UI access JWT handoff (`ALCHEMY_AUTH_TOKEN` on child): **only when** parent env lacks
//!   `AUTH_USER` (password optional — debug host may seed it) and lacks `ALCHEMY_AUTH_TOKEN`.
//!   Injected path sets `ALCHEMY_AUTH_BROKER=1` + `ALCHEMY_AUTH_EXPIRES_IN` and parent
//!   pushes refreshed access JWT via IPC `AUTH_PUSH` (x009f) before hard expiry.
//! - `refresh_token` is **never** passed to the child (parent broker owns refresh).
//! - Durable env `AUTH_USER`(+password) / long-lived parent `ALCHEMY_AUTH_TOKEN` skip broker.

use alchemy_protocol::host_ipc::{self, ENV_AUTH_BROKER, ENV_AUTH_EXPIRES_IN, ENV_TOKEN};
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const READY_TIMEOUT: Duration = Duration::from_secs(180);

/// Legacy no-op log (x0080 real path is `api::world::handover` from Desktop Leave/Exit).
#[allow(dead_code)] // retained for unit test + API stability
pub fn request_handover_stub() {
    log::debug!("host handover stub retained for tests; prefer api::world::handover");
}

/// Process-manager for a single local host-server child.
///
/// Interior mutex is held only for short state transitions. Ready-wait runs unlocked so
/// [`Self::shutdown_graceful`] can set [`Self::cancel_spawn`] and reclaim the child.
#[derive(Default)]
pub struct HostSupervisor {
    /// Aborts an in-flight Reserved/Starting start (and reclaim). Cleared on a fresh Idle
    /// claim so a failed Start can retry. Exit stickiness lives in [`Self::exit_latched`]
    /// (this flag alone is not sticky — Exit always sets both).
    cancel_spawn: AtomicBool,
    /// Set by [`Self::latch_exit_and_shutdown`] only. Never cleared — blocks later ensure.
    exit_latched: AtomicBool,
    state: Mutex<SupervisorState>,
}

#[derive(Default)]
struct SupervisorState {
    phase: Phase,
    /// Room the running / in-flight host was spawned for (x007c retarget).
    active_room_id: Option<String>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    /// Claim taken under lock; OS spawn in progress (no child handle yet).
    Reserved,
    /// Child spawned; ready wait may be in progress on another thread.
    Starting {
        child: Child,
        ipc_token: String,
        ready_path: PathBuf,
        #[cfg(windows)]
        job: JobObject,
    },
    Running {
        child: Child,
        ipc_token: String,
        ipc_addr: String,
        ready_path: PathBuf,
        #[cfg(windows)]
        job: JobObject,
    },
}

impl HostSupervisor {
    pub fn is_running(&self) -> bool {
        let Ok(mut g) = self.state.lock() else {
            return false;
        };
        g.refresh_exited();
        matches!(g.phase, Phase::Running { .. })
    }

    /// True when this supervisor owns Reserved / Starting / Running (not Idle).
    pub fn owns_local_host(&self) -> bool {
        let Ok(mut g) = self.state.lock() else {
            return false;
        };
        g.refresh_exited();
        !matches!(g.phase, Phase::Idle)
    }

    /// True after [`Self::latch_exit_and_shutdown`] (client Exit). Never cleared.
    pub fn is_exit_latched(&self) -> bool {
        self.exit_latched.load(Ordering::SeqCst)
    }

    /// Spawn host-server for the current process `ROOM_ID` (or `"local"`).
    ///
    /// Prefer [`Self::ensure_running_for_room`] after Worlds retarget so the child
    /// always matches the catalog selection.
    pub fn ensure_running(&self) -> Result<()> {
        let room = std::env::var("ROOM_ID").unwrap_or_else(|_| "local".into());
        self.ensure_running_for_room(&room, None, None)
    }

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

    /// Spawn host-server for `room_id` if not already running for that room.
    ///
    /// `auth_access_token` + `auth_expires_in`: UI-login access JWT. Injected as child
    /// `ALCHEMY_AUTH_TOKEN` with ParentBroker env **only** when parent env has neither
    /// `AUTH_USER` nor `ALCHEMY_AUTH_TOKEN` (see [`prefers_durable_auth`]). Not written
    /// into the parent process env. `refresh_token` is never forwarded.
    ///
    /// When a host is already Running/Starting for a **different** room, shut it
    /// down and respawn with `ROOM_ID=room_id` (x007c). Same-room Running (x009f):
    /// - UI token + `expires_in ≥ 1` → [`Self::push_access_token_retry`] then Ok
    /// - UI token without usable `expires_in` (and not durable parent env) → **Err**
    ///   (same fail-closed rule as ParentBroker spawn; do not pretend Host succeeded)
    /// - no UI token / durable parent env → Ok without push
    ///
    /// Reservation is taken under the state mutex. Ready-wait runs unlocked so
    /// [`Self::shutdown_graceful`] can cancel via [`Self::cancel_spawn`].
    pub fn ensure_running_for_room(
        &self,
        room_id: &str,
        auth_access_token: Option<&str>,
        auth_expires_in: Option<u64>,
    ) -> Result<()> {
        if room_id.is_empty() {
            bail!("empty room_id for local host-server");
        }
        if self.exit_latched.load(Ordering::SeqCst) {
            bail!("client exit latched — not starting host");
        }

        let mut retarget = false;
        {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                // Same room already up: keep child; push fresh JWT if provided (x009f).
                // Token without expires_in must fail like ParentBroker spawn — not silent Ok.
                Phase::Running { .. } if g.active_room_id.as_deref() == Some(room_id) => {
                    drop(g);
                    return self.same_room_auth_push(auth_access_token, auth_expires_in);
                }
                Phase::Running { .. } => retarget = true,
                Phase::Starting { .. } | Phase::Reserved
                    if g.active_room_id.as_deref() == Some(room_id) =>
                {
                    bail!("local host-server start already in progress")
                }
                Phase::Starting { .. } | Phase::Reserved => retarget = true,
                Phase::Idle => {}
            }
        }
        if retarget {
            log::info!("host supervisor: retarget room_id={room_id} — restarting local host");
            self.shutdown_graceful();
        }

        // Child inherits env; also pass explicitly in spawn_host.
        std::env::set_var("ROOM_ID", room_id);

        // Claim under lock so a second ensure_running cannot orphan a first child.
        {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.refresh_exited();
            match &g.phase {
                Phase::Running { .. } if g.active_room_id.as_deref() == Some(room_id) => {
                    return Ok(());
                }
                Phase::Running { .. } | Phase::Starting { .. } | Phase::Reserved => {
                    bail!("local host-server start already in progress")
                }
                Phase::Idle => {
                    // Re-check latch under lock (Exit may have raced).
                    if self.exit_latched.load(Ordering::SeqCst) {
                        bail!("client exit latched — not starting host");
                    }
                    // Clear in-flight cancel from a prior *failed* Start / retarget shutdown.
                    // exit_latched is never cleared here.
                    self.cancel_spawn.store(false, Ordering::SeqCst);
                    g.active_room_id = Some(room_id.to_string());
                    g.phase = Phase::Reserved;
                }
            }
        }

        if self.exit_latched.load(Ordering::SeqCst) || self.cancel_spawn.load(Ordering::SeqCst) {
            let mut g = self.state.lock().expect("host_supervisor state");
            if matches!(g.phase, Phase::Reserved) {
                g.phase = Phase::Idle;
                g.active_room_id = None;
            }
            bail!("local host-server start cancelled");
        }

        let token = make_token();
        let ready_path =
            std::env::temp_dir().join(format!("alchemy-host-ready-{}.txt", std::process::id()));
        let _ = fs::remove_file(&ready_path);

        let finish_fail = |err: anyhow::Error| -> Result<()> {
            let mut g = self.state.lock().expect("host_supervisor state");
            if matches!(g.phase, Phase::Reserved) {
                g.phase = Phase::Idle;
                g.active_room_id = None;
            }
            Err(err)
        };

        #[cfg(windows)]
        let job = match JobObject::create() {
            Ok(j) => j,
            Err(err) => return finish_fail(err),
        };

        let mut child = match spawn_host(
            &token,
            &ready_path,
            room_id,
            auth_access_token,
            auth_expires_in,
        ) {
            Ok(c) => c,
            Err(err) => {
                let _ = fs::remove_file(&ready_path);
                return finish_fail(err.context("spawn host-server"));
            }
        };
        log::info!("host-server spawned pid={}", child.id());

        #[cfg(windows)]
        if let Err(err) = job.assign_pid(child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&ready_path);
            return finish_fail(err);
        }

        {
            let mut g = self.state.lock().expect("host_supervisor state");
            if self.exit_latched.load(Ordering::SeqCst)
                || self.cancel_spawn.load(Ordering::SeqCst)
                || !matches!(g.phase, Phase::Reserved)
            {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&ready_path);
                if matches!(g.phase, Phase::Reserved) {
                    g.phase = Phase::Idle;
                    g.active_room_id = None;
                }
                bail!("local host-server start cancelled");
            }
            g.phase = Phase::Starting {
                child,
                ipc_token: token.clone(),
                ready_path: ready_path.clone(),
                #[cfg(windows)]
                job,
            };
        }

        // Unlocked wait — shutdown may cancel and/or take the child.
        let wait_result = wait_ready_polling(&ready_path, &self.cancel_spawn, || {
            let mut g = self.state.lock().expect("host_supervisor state");
            match &mut g.phase {
                Phase::Starting { child, .. } => child.try_wait().context("host try_wait"),
                Phase::Idle | Phase::Reserved => bail!("host start cancelled (state cleared)"),
                Phase::Running { .. } => bail!("host became running during wait"),
            }
        });

        let mut g = self.state.lock().expect("host_supervisor state");
        if self.exit_latched.load(Ordering::SeqCst) || self.cancel_spawn.load(Ordering::SeqCst) {
            g.force_kill_clear();
            bail!("local host-server start cancelled");
        }

        let Phase::Starting {
            child,
            ipc_token,
            ready_path,
            #[cfg(windows)]
            job,
        } = std::mem::replace(&mut g.phase, Phase::Idle)
        else {
            g.active_room_id = None;
            return wait_result.and(Err(anyhow::anyhow!(
                "local host-server start cancelled after ready"
            )));
        };

        let ipc_addr = match wait_result {
            Ok(addr) => addr,
            Err(err) => {
                g.active_room_id = None;
                kill_child(child);
                let _ = fs::remove_file(&ready_path);
                #[cfg(windows)]
                drop(job);
                return Err(err);
            }
        };

        if !host_ipc::is_loopback_addr(&ipc_addr) {
            g.active_room_id = None;
            kill_child(child);
            let _ = fs::remove_file(&ready_path);
            #[cfg(windows)]
            drop(job);
            bail!("ready ipc addr not loopback: {ipc_addr}");
        }

        g.phase = Phase::Running {
            child,
            ipc_token,
            ipc_addr: ipc_addr.clone(),
            ready_path,
            #[cfg(windows)]
            job,
        };
        log::info!("host-server ready; ipc={ipc_addr} room_id={room_id}");
        drop(g);
        // Immediate AUTH_PUSH so bootstrap TTL and parent clock stay aligned (x009f).
        if let (Some(tok), Some(exp)) = (auth_access_token, auth_expires_in) {
            self.push_access_token_retry(tok, exp);
        }
        Ok(())
    }

    /// Client Exit: sticky latch + cancel + stop. Later [`Self::ensure_running`] will refuse.
    pub fn latch_exit_and_shutdown(&self) {
        self.exit_latched.store(true, Ordering::SeqCst);
        self.shutdown_graceful();
    }

    /// Always sets cancel first (so Reserved/Starting abort), then stops any owned child.
    /// Does **not** set [`Self::exit_latched`] — failed Start may retry ensure afterward.
    /// IPC wait runs **outside** the state mutex.
    pub fn shutdown_graceful(&self) {
        self.cancel_spawn.store(true, Ordering::SeqCst);
        let taken = {
            let mut g = self.state.lock().expect("host_supervisor state");
            g.active_room_id = None;
            std::mem::replace(&mut g.phase, Phase::Idle)
        };
        match taken {
            Phase::Idle | Phase::Reserved => {}
            Phase::Starting {
                mut child,
                ready_path,
                #[cfg(windows)]
                job,
                ..
            } => {
                log::info!("host supervisor: cancelling in-flight start");
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(ready_path);
                #[cfg(windows)]
                drop(job);
            }
            Phase::Running {
                mut child,
                ipc_token,
                ipc_addr,
                ready_path,
                #[cfg(windows)]
                job,
            } => {
                if host_ipc::is_loopback_addr(&ipc_addr) {
                    match host_ipc::request_shutdown(&ipc_addr, &ipc_token) {
                        Ok(()) => log::info!("host supervisor: IPC shutdown → {ipc_addr}"),
                        Err(err) => log::warn!("host supervisor: IPC shutdown failed: {err}"),
                    }
                }
                wait_child_exit(&mut child, Duration::from_secs(10));
                let _ = fs::remove_file(ready_path);
                #[cfg(windows)]
                drop(job);
            }
        }
    }
}

impl Drop for HostSupervisor {
    fn drop(&mut self) {
        self.exit_latched.store(true, Ordering::SeqCst);
        self.cancel_spawn.store(true, Ordering::SeqCst);
        if let Ok(mut g) = self.state.lock() {
            g.force_kill_clear();
        }
    }
}

impl SupervisorState {
    fn refresh_exited(&mut self) {
        let exited = match &mut self.phase {
            Phase::Starting { child, .. } | Phase::Running { child, .. } => {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        log::warn!("local host-server exited unexpectedly ({status})");
                        true
                    }
                    Ok(None) => false,
                    Err(err) => {
                        log::warn!("host try_wait: {err}");
                        false
                    }
                }
            }
            Phase::Idle | Phase::Reserved => false,
        };
        if exited {
            self.force_kill_clear();
        }
    }

    fn force_kill_clear(&mut self) {
        self.active_room_id = None;
        match std::mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Idle | Phase::Reserved => {}
            Phase::Starting {
                mut child,
                ready_path,
                #[cfg(windows)]
                job,
                ..
            } => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(ready_path);
                #[cfg(windows)]
                drop(job);
            }
            Phase::Running {
                mut child,
                ready_path,
                #[cfg(windows)]
                job,
                ..
            } => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(ready_path);
                #[cfg(windows)]
                drop(job);
            }
        }
    }
}

fn kill_child(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_child_exit(child: &mut Child, budget: Duration) {
    let deadline = Instant::now() + budget;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                log::info!("host-server exited after shutdown ({status})");
                return;
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) | Err(_) => {
                log::warn!("host-server did not exit in time; killing");
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

fn make_token() -> String {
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
fn same_room_auth_push_inner(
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
enum SameRoomAuthAction {
    None,
    Push { token: String, expires_in: u64 },
}

impl HostSupervisor {
    fn same_room_auth_push(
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

fn spawn_host(
    ipc_token: &str,
    ready_path: &Path,
    room_id: &str,
    auth_access_token: Option<&str>,
    auth_expires_in: Option<u64>,
) -> Result<Child> {
    let mut cmd = host_command();
    cmd.env(ENV_TOKEN, ipc_token)
        .env("ALCHEMY_HOST_READY_FILE", ready_path)
        .env("ROOM_ID", room_id)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    // Durable AUTH_* / existing ALCHEMY_AUTH_TOKEN win; UI access JWT is last resort only.
    let ui_tok = auth_access_token.map(str::trim).filter(|s| !s.is_empty());
    if parent_env_prefers_durable_auth() {
        if ui_tok.is_some() {
            log::info!(
                "host spawn: skipping UI access JWT inject (parent AUTH_USER and/or ALCHEMY_AUTH_TOKEN set)"
            );
        }
        cmd.env_remove(ENV_AUTH_BROKER);
        cmd.env_remove(ENV_AUTH_EXPIRES_IN);
    } else if let Some(tok) = ui_tok {
        // Inject and post-ready AUTH_PUSH share the same prerequisite: expires_in ≥ 1.
        // Never invent TTL=1 — that hard-expires the child ~immediately without a push.
        let Some(expires_in) = auth_expires_in.filter(|&e| e >= 1) else {
            bail!(
                "UI access JWT handoff requires expires_in ≥ 1 (got {:?}); refuse ParentBroker spawn",
                auth_expires_in
            );
        };
        cmd.env("ALCHEMY_AUTH_TOKEN", tok);
        cmd.env(ENV_AUTH_BROKER, "1");
        cmd.env(ENV_AUTH_EXPIRES_IN, expires_in.to_string());
        log::info!(
            "host spawn: injecting UI access JWT as ParentBroker (expires_in={expires_in}s; refresh stays on parent)"
        );
    }
    cmd.env_remove(alchemy_protocol::host_ipc::ENV_ADDR);
    cmd.env_remove("ALCHEMY_HOST_CONTROL");
    cmd.env_remove(alchemy_protocol::host_ipc::ENV_DISCOVERY_ADDR);

    #[cfg(target_os = "linux")]
    {
        spawn_linux_with_pdeathsig(cmd)
    }

    #[cfg(not(target_os = "linux"))]
    {
        cmd.spawn().context("spawn host process")
    }
}

/// Linux: set `PR_SET_PDEATHSIG` and `Command::spawn` on a process-lifetime thread.
///
/// `PR_SET_PDEATHSIG` delivers when the **forking thread** exits, not when the
/// parent process exits. Host start runs on ephemeral `auth-http` workers; if those
/// threads forked, the child got SIGTERM as soon as the worker returned (#425).
#[cfg(target_os = "linux")]
fn spawn_linux_with_pdeathsig(mut cmd: Command) -> Result<Child> {
    use std::os::unix::process::CommandExt;
    use std::sync::mpsc;
    use std::sync::OnceLock;

    // SAFETY: `pre_exec` runs in the forked child before exec. `PR_SET_PDEATHSIG`
    // survives execve of the *immediate* image only (cargo when using `cargo run`,
    // not the eventual host-server binary).
    unsafe {
        cmd.pre_exec(|| {
            let rc = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if rc != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    struct SpawnReq {
        cmd: Command,
        reply: mpsc::Sender<std::io::Result<Child>>,
    }

    // `OnceLock::get_or_try_init` is still unstable on CI's toolchain; use get/set.
    static SPAWN_TX: OnceLock<Mutex<mpsc::Sender<SpawnReq>>> = OnceLock::new();
    let tx = if let Some(tx) = SPAWN_TX.get() {
        tx
    } else {
        let (tx, rx) = mpsc::channel::<SpawnReq>();
        std::thread::Builder::new()
            .name("host-pdeathsig-spawn".into())
            .spawn(move || {
                while let Ok(mut req) = rx.recv() {
                    let result = req.cmd.spawn();
                    // If the caller dropped before recv, SendError carries the Child —
                    // reap so we do not leave an unsupervised process.
                    if let Err(mpsc::SendError(Ok(mut child))) = req.reply.send(result) {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            })
            .context("spawn host-pdeathsig-spawn helper thread")?;
        // Peer may have won the race; dropping our unused Sender ends the spare helper.
        let _ = SPAWN_TX.set(Mutex::new(tx));
        SPAWN_TX
            .get()
            .expect("host-pdeathsig-spawn OnceLock set by us or peer")
    };

    let (reply_tx, reply_rx) = mpsc::channel();
    tx.lock()
        .map_err(|_| anyhow::anyhow!("host-pdeathsig-spawn tx poisoned"))?
        .send(SpawnReq {
            cmd,
            reply: reply_tx,
        })
        .context("host-pdeathsig-spawn helper thread died")?;
    reply_rx
        .recv()
        .context("host-pdeathsig-spawn helper dropped reply")?
        .context("spawn host process")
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

/// True when `dir` looks like a Cargo artifact folder (`target/debug`, `target/release`, …).
pub(crate) fn is_cargo_artifact_dir(dir: &Path) -> bool {
    let mut saw_target = false;
    for c in dir.components() {
        let s = c.as_os_str();
        if s == "target" {
            saw_target = true;
            continue;
        }
        if saw_target {
            // `target/<profile>` or `target/<triple>/<profile>`
            if s == "debug" || s == "release" || s == "tmp" {
                return true;
            }
        }
    }
    false
}

fn sibling_host_bin(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) {
        "host-server.exe"
    } else {
        "host-server"
    })
}

fn env_host_bin() -> Option<String> {
    std::env::var("ALCHEMY_HOST_BIN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Pure gate for whether dev warm/build should run `cargo build -p host-server` (#433).
///
/// Only build when no `ALCHEMY_HOST_BIN` override is set, the client runs from a Cargo
/// artifact directory (`target/{debug,release,...}`), and the sibling `host-server`
/// binary does not already exist. Existing siblings are reused without mtime-based
/// rebuilds so workspace builds and isolated release environments never invoke `cargo`
/// on every launch.
pub(crate) fn should_build_dev_host_bin(
    env_host_bin: Option<&str>,
    artifact_dir: &Path,
    sibling_exists: bool,
) -> bool {
    let has_override = env_host_bin.map(str::trim).is_some_and(|s| !s.is_empty());
    !has_override && is_cargo_artifact_dir(artifact_dir) && !sibling_exists
}

fn artifact_dir_wants_release(dir: &Path) -> bool {
    dir.components().any(|c| c.as_os_str() == "release")
}

/// Serializes warm + spawn-path builds so two `cargo build`s do not race.
fn host_build_lock() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

/// Build sibling host when missing; no-op if warm already created it under the same lock.
fn ensure_dev_host_bin_present(artifact_dir: &Path) -> Result<()> {
    let _guard = host_build_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let sibling = sibling_host_bin(artifact_dir);
    if sibling.is_file() {
        return Ok(());
    }
    cargo_build_host_server_unlocked(artifact_dir)
}

/// `cargo build -p host-server` into the same profile as the running client (exe, not `run`).
/// Caller must hold [`host_build_lock`].
fn cargo_build_host_server_unlocked(artifact_dir: &Path) -> Result<()> {
    let client_dir = resolve_client_dir();
    let release = artifact_dir_wants_release(artifact_dir);
    log::info!(
        "cargo build -p host-server{} (missing sibling under {})",
        if release { " --release" } else { "" },
        artifact_dir.display()
    );
    let mut cmd = Command::new("cargo");
    cmd.arg("build").arg("-p").arg("host-server");
    if release {
        cmd.arg("--release");
    }
    cmd.arg("--manifest-path")
        .arg(client_dir.join("Cargo.toml"))
        .current_dir(&client_dir);
    let status = cmd.status().context("spawn cargo build -p host-server")?;
    if !status.success() {
        bail!("cargo build -p host-server failed ({status})");
    }
    Ok(())
}

/// Background build of missing sibling `host-server` when running from `target/{debug,release}`.
/// Call once at Desktop surface start so Enter/Host rarely hits a cold sync build.
pub fn spawn_warm_dev_host_bin() {
    match std::thread::Builder::new()
        .name("warm-host-bin".into())
        .spawn(|| {
            if let Err(err) = warm_dev_host_bin() {
                log::warn!("warm host-server: {err:#}");
            }
        }) {
        Ok(_) => {}
        Err(err) => log::warn!("warm host-server thread spawn failed: {err}"),
    }
}

fn warm_dev_host_bin() -> Result<()> {
    let override_bin = env_host_bin();
    let exe = std::env::current_exe().context("current_exe for warm host")?;
    let Some(dir) = exe.parent() else {
        bail!("current_exe has no parent");
    };
    let sibling = sibling_host_bin(dir);
    let sibling_exists = sibling.is_file();
    if !should_build_dev_host_bin(override_bin.as_deref(), dir, sibling_exists) {
        log::debug!(
            "warm host-server skipped (override={} artifact={} sibling_exists={} sibling={})",
            override_bin.is_some(),
            is_cargo_artifact_dir(dir),
            sibling_exists,
            sibling.display()
        );
        return Ok(());
    }
    ensure_dev_host_bin_present(dir)?;
    log::info!("warmed host-server at {}", sibling.display());
    Ok(())
}

fn host_command() -> Command {
    if let Some(bin) = env_host_bin() {
        return Command::new(bin);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = sibling_host_bin(dir);
            if sibling.is_file() {
                return Command::new(sibling);
            }
            if is_cargo_artifact_dir(dir) {
                // Prefer warm thread; still build here if Enter races warm or warm failed.
                log::warn!(
                    "host-server sibling missing under {} — sync cargo build (may take minutes; prefer waiting for warm-host-bin)",
                    dir.display()
                );
                match ensure_dev_host_bin_present(dir) {
                    Ok(()) => {
                        if sibling.is_file() {
                            return Command::new(sibling);
                        }
                        log::error!(
                            "cargo build -p host-server ok but {} missing",
                            sibling.display()
                        );
                    }
                    Err(err) => log::error!("host-server build failed: {err:#}"),
                }
            }
        }
    }
    log::warn!(
        "spawning host via `cargo run` — crash 道連れ (Job/PDEATHSIG) attaches to cargo, not host-server; set ALCHEMY_HOST_BIN for full guarantee"
    );
    let client_dir = resolve_client_dir();
    let mut cmd = Command::new("cargo");
    cmd.arg("run")
        .arg("-p")
        .arg("host-server")
        .arg("--manifest-path")
        .arg(client_dir.join("Cargo.toml"))
        .current_dir(&client_dir);
    cmd
}

fn resolve_client_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ALCHEMY_CLIENT_DIR") {
        return PathBuf::from(p);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Error text for a host process that exited before writing its ready file.
///
/// Exit code [`host_ipc::EXIT_TOS_RECONSENT_REQUIRED`] (x014a: world refused the host Room Token
/// for a stale Terms version) is surfaced with the world error code intact so the UI can open the
/// re-consent prompt instead of a generic failure.
fn host_exit_message(status: std::process::ExitStatus) -> String {
    if status.code() == Some(host_ipc::EXIT_TOS_RECONSENT_REQUIRED) {
        return format!(
            "{} (403): host could not start - agree to the updated Terms of Service ({status})",
            crate::api::tos_gate::WORLD_ERROR_CODE
        );
    }
    format!("host exited before ready ({status})")
}

fn wait_ready_polling(
    ready_path: &Path,
    cancel: &AtomicBool,
    mut try_wait_host: impl FnMut() -> Result<Option<std::process::ExitStatus>>,
) -> Result<String> {
    let start = Instant::now();
    while start.elapsed() < READY_TIMEOUT {
        if cancel.load(Ordering::SeqCst) {
            bail!("shutdown requested while waiting for host ready");
        }
        if ready_path.is_file() {
            let body = fs::read_to_string(ready_path).context("read ready file")?;
            let Some(addr) = host_ipc::parse_ready_ipc_addr(&body) else {
                std::thread::sleep(Duration::from_millis(50));
                if start.elapsed() > Duration::from_secs(5) {
                    bail!("ready file missing ipc= line (host IPC not bound?)");
                }
                continue;
            };
            if !host_ipc::is_loopback_addr(&addr) {
                bail!("ready ipc addr not loopback: {addr}");
            }
            return Ok(addr);
        }
        match try_wait_host()? {
            Some(status) => bail!("{}", host_exit_message(status)),
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    bail!(
        "timed out waiting for ALCHEMY_HOST_READY_FILE ({})",
        ready_path.display()
    )
}

/// Windows Job Object that kills members when the last handle closes (parent crash).
#[cfg(windows)]
struct JobObject {
    handle: winjob::Handle,
}

// SAFETY: exclusive ownership of the job HANDLE; CloseHandle/assign are thread-safe for our use.
#[cfg(windows)]
unsafe impl Send for JobObject {}

#[cfg(windows)]
impl JobObject {
    fn create() -> Result<Self> {
        Ok(Self {
            handle: winjob::create_kill_on_close_job()
                .context("create Windows Job Object for host-server")?,
        })
    }

    fn assign_pid(&self, pid: u32) -> Result<()> {
        winjob::assign_pid(self.handle, pid).context("AssignProcessToJobObject(host)")
    }
}

#[cfg(windows)]
impl Drop for JobObject {
    fn drop(&mut self) {
        // Prefer CloseHandle only after KILL_ON_JOB_CLOSE is cleared. If disarm
        // fails, **leak** the handle until process exit instead of closing with
        // the flag still set (same class of exit AV we saw on Windows).
        if winjob::disarm_kill_on_close(self.handle) {
            winjob::close(self.handle);
        } else {
            log::warn!(
                "host supervisor: leaving job handle open (disarm failed; avoid CloseHandle+KILL_ON_JOB_CLOSE)"
            );
        }
        self.handle = std::ptr::null_mut();
    }
}

#[cfg(windows)]
#[allow(
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    dead_code
)]
mod winjob {
    use anyhow::{bail, Result};
    use std::mem;

    pub type Handle = *mut core::ffi::c_void;
    type BOOL = i32;
    type DWORD = u32;

    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: DWORD = 0x0000_2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: DWORD = 9;
    const PROCESS_TERMINATE: DWORD = 0x0001;
    const PROCESS_SET_QUOTA: DWORD = 0x0100;
    const SYNCHRONIZE: DWORD = 0x0010_0000;

    #[repr(C)]
    struct IO_COUNTERS {
        ReadOperationCount: u64,
        WriteOperationCount: u64,
        OtherOperationCount: u64,
        ReadTransferCount: u64,
        WriteTransferCount: u64,
        OtherTransferCount: u64,
    }

    #[repr(C)]
    struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
        PerProcessUserTimeLimit: i64,
        PerJobUserTimeLimit: i64,
        LimitFlags: DWORD,
        MinimumWorkingSetSize: usize,
        MaximumWorkingSetSize: usize,
        ActiveProcessLimit: DWORD,
        Affinity: usize,
        PriorityClass: DWORD,
        SchedulingClass: DWORD,
    }

    #[repr(C)]
    struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION,
        IoInfo: IO_COUNTERS,
        ProcessMemoryLimit: usize,
        JobMemoryLimit: usize,
        PeakProcessMemoryUsed: usize,
        PeakJobMemoryUsed: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *mut core::ffi::c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            info_class: DWORD,
            info: *mut core::ffi::c_void,
            info_len: DWORD,
        ) -> BOOL;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> BOOL;
        fn OpenProcess(access: DWORD, inherit: BOOL, pid: DWORD) -> Handle;
        fn CloseHandle(handle: Handle) -> BOOL;
        fn QueryInformationJobObject(
            job: Handle,
            info_class: DWORD,
            info: *mut core::ffi::c_void,
            info_len: DWORD,
            return_len: *mut DWORD,
        ) -> BOOL;
    }

    pub fn create_kill_on_close_job() -> Result<Handle> {
        // SAFETY: CreateJobObjectW with null name; failure → null handle.
        let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if handle.is_null() {
            bail!(
                "CreateJobObjectW failed: {}",
                std::io::Error::last_os_error()
            );
        }
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                PerProcessUserTimeLimit: 0,
                PerJobUserTimeLimit: 0,
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                MinimumWorkingSetSize: 0,
                MaximumWorkingSetSize: 0,
                ActiveProcessLimit: 0,
                Affinity: 0,
                PriorityClass: 0,
                SchedulingClass: 0,
            },
            IoInfo: IO_COUNTERS {
                ReadOperationCount: 0,
                WriteOperationCount: 0,
                OtherOperationCount: 0,
                ReadTransferCount: 0,
                WriteTransferCount: 0,
                OtherTransferCount: 0,
            },
            ProcessMemoryLimit: 0,
            JobMemoryLimit: 0,
            PeakProcessMemoryUsed: 0,
            PeakJobMemoryUsed: 0,
        };
        // SAFETY: valid job handle; info matches JobObjectExtendedLimitInformation layout.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut _,
                mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: handle from CreateJobObjectW on this failure path.
            unsafe { CloseHandle(handle) };
            bail!("SetInformationJobObject(KILL_ON_JOB_CLOSE): {err}");
        }
        Ok(handle)
    }

    pub fn assign_pid(job: Handle, pid: u32) -> Result<()> {
        // SAFETY: OpenProcess with SYNCHRONIZE|PROCESS_SET_QUOTA|PROCESS_TERMINATE for job assign.
        let proc =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE | SYNCHRONIZE, 0, pid) };
        if proc.is_null() {
            bail!(
                "OpenProcess(host pid={pid}): {}",
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: both handles valid; AssignProcessToJobObject.
        let ok = unsafe { AssignProcessToJobObject(job, proc) };
        let assign_err = if ok == 0 {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };
        // SAFETY: process handle from OpenProcess above.
        unsafe { CloseHandle(proc) };
        if let Some(err) = assign_err {
            bail!("AssignProcessToJobObject: {err}");
        }
        Ok(())
    }

    /// Clear `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Returns `true` when the flag is
    /// believed cleared and `CloseHandle` is safe to call.
    pub fn disarm_kill_on_close(job: Handle) -> bool {
        if job.is_null() {
            return true;
        }
        // SAFETY: POD Win32 struct; zeroed before QueryInformationJobObject fills it.
        let mut info = unsafe { mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() };
        // SAFETY: valid job handle; buffer size matches JobObjectExtendedLimitInformation.
        let queried = unsafe {
            QueryInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut _,
                mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        } != 0;
        if !queried {
            log::warn!(
                "QueryInformationJobObject(job) failed: {} — not SetInformation (preserve other limits)",
                std::io::Error::last_os_error()
            );
            return false;
        }
        info.BasicLimitInformation.LimitFlags &= !JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: same layout / handle as create path; only LimitFlags bit cleared.
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut _,
                mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            log::warn!(
                "SetInformationJobObject(clear KILL_ON_JOB_CLOSE) failed: {}",
                std::io::Error::last_os_error()
            );
            return false;
        }
        true
    }

    pub fn close(handle: Handle) {
        if !handle.is_null() {
            // SAFETY: handle owned by caller.
            unsafe { CloseHandle(handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exit_status(code: i32) -> std::process::ExitStatus {
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code as u32)
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code << 8)
        }
    }

    #[test]
    fn host_exit_tos_reconsent_code_reaches_the_ui_marker() {
        let msg = host_exit_message(exit_status(host_ipc::EXIT_TOS_RECONSENT_REQUIRED));
        assert!(crate::api::tos_gate::is_reconsent_error(&msg), "{msg}");

        for code in [1, 78] {
            let msg = host_exit_message(exit_status(code));
            assert!(msg.starts_with("host exited before ready"), "{msg}");
            assert!(!crate::api::tos_gate::is_reconsent_error(&msg));
        }
    }

    #[test]
    fn make_token_is_hex32() {
        let t = make_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn prefers_durable_auth_pure() {
        assert!(!prefers_durable_auth(None, None, None));
        assert!(!prefers_durable_auth(None, Some("Password1"), None));
        assert!(prefers_durable_auth(Some("alice"), None, None));
        assert!(prefers_durable_auth(Some("alice"), Some("Password1"), None));
        assert!(prefers_durable_auth(None, None, Some("tok")));
        assert!(!prefers_durable_auth(Some("  "), None, None));
    }

    #[test]
    fn same_room_auth_push_refuses_token_without_expires_in() {
        assert_eq!(
            same_room_auth_push_inner(false, None, None).unwrap(),
            SameRoomAuthAction::None
        );
        assert_eq!(
            same_room_auth_push_inner(true, Some("jwt"), None).unwrap(),
            SameRoomAuthAction::None
        );
        assert_eq!(
            same_room_auth_push_inner(false, Some("jwt"), Some(900)).unwrap(),
            SameRoomAuthAction::Push {
                token: "jwt".into(),
                expires_in: 900,
            }
        );
        let err = same_room_auth_push_inner(false, Some("jwt"), None).unwrap_err();
        assert!(err.to_string().contains("expires_in"));
        let err0 = same_room_auth_push_inner(false, Some("jwt"), Some(0)).unwrap_err();
        assert!(err0.to_string().contains("expires_in"));
    }

    #[test]
    fn handover_stub_does_not_panic() {
        request_handover_stub();
    }

    #[test]
    fn idle_shutdown_is_noop() {
        let s = HostSupervisor::default();
        s.shutdown_graceful();
        assert!(!s.is_running());
        assert!(!s.owns_local_host());
        assert!(!s.is_exit_latched());
    }

    #[test]
    fn exit_latch_blocks_ensure_even_after_cancel_would_clear() {
        let s = HostSupervisor::default();
        // Simulate Exit during Start HTTP (before ensure): latch then a later ensure.
        s.latch_exit_and_shutdown();
        assert!(s.is_exit_latched());
        let err = s
            .ensure_running()
            .expect_err("latched exit must block ensure");
        assert!(
            err.to_string().contains("exit latched"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn failed_start_shutdown_does_not_latch() {
        let s = HostSupervisor::default();
        s.shutdown_graceful();
        assert!(
            !s.is_exit_latched(),
            "failed-Start shutdown must allow a later ensure (cancel may clear; latch must not)"
        );
    }

    #[test]
    fn cargo_artifact_dir_detects_target_profiles() {
        assert!(is_cargo_artifact_dir(Path::new(
            "D:/github/frick/alchemy/client/target/debug"
        )));
        assert!(is_cargo_artifact_dir(Path::new(
            "/home/u/alchemy/client/target/release"
        )));
        assert!(is_cargo_artifact_dir(Path::new(
            "D:/repo/client/target/x86_64-pc-windows-msvc/debug"
        )));
        assert!(!is_cargo_artifact_dir(Path::new(
            "D:/github/frick/alchemy/dist/alchemy-windows-x64-v0.0.0-dev"
        )));
        assert!(!is_cargo_artifact_dir(Path::new("/usr/local/bin")));
    }

    #[test]
    fn should_build_dev_host_bin_rules() {
        let release_dir = Path::new("/home/u/alchemy/client/target/release");
        let dist_dir = Path::new("/opt/alchemy/bin");

        assert!(
            should_build_dev_host_bin(None, release_dir, false),
            "missing sibling in target/release should trigger build"
        );
        assert!(
            !should_build_dev_host_bin(None, release_dir, true),
            "existing sibling in target/release must not trigger cargo build (#433)"
        );
        assert!(
            !should_build_dev_host_bin(Some("/custom/host-server"), release_dir, false),
            "ALCHEMY_HOST_BIN override skips dev warm build"
        );
        assert!(
            should_build_dev_host_bin(Some("   "), release_dir, false),
            "blank ALCHEMY_HOST_BIN does not count as override"
        );
        assert!(
            !should_build_dev_host_bin(None, dist_dir, false),
            "distributed bundle directory must never run cargo build"
        );
        assert!(
            !should_build_dev_host_bin(None, dist_dir, true),
            "distributed bundle directory with sibling must never run cargo build"
        );
    }

    /// Regression #425: PDEATHSIG must not fire when the *caller* thread exits.
    #[cfg(target_os = "linux")]
    #[test]
    fn pdeathsig_child_survives_ephemeral_caller_thread() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel();
        let caller = std::thread::Builder::new()
            .name("ephemeral-host-caller".into())
            .spawn(move || {
                let mut cmd = Command::new("/bin/sleep");
                cmd.arg("30")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let child = spawn_linux_with_pdeathsig(cmd).expect("spawn sleep");
                tx.send(child).expect("send child");
            })
            .expect("spawn ephemeral caller");
        let mut child = rx.recv().expect("recv child");
        caller.join().expect("join ephemeral caller");
        // If PDEATHSIG were tied to the caller thread, SIGTERM arrives here.
        std::thread::sleep(Duration::from_millis(300));
        match child.try_wait().expect("try_wait") {
            None => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Some(status) => panic!(
                "child exited after ephemeral caller ended ({status}); PDEATHSIG must track the helper thread (#425)"
            ),
        }
    }
}
