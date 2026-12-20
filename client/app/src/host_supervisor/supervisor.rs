//! Core [`HostSupervisor`] process lifecycle state machine (Idle / Reserved / Starting / Running).

use alchemy_protocol::host_ipc;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::auth_ipc::make_token;
use super::spawn::{spawn_host, wait_ready_polling};
#[cfg(windows)]
use super::winjob::JobObject;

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
    pub(super) state: Mutex<SupervisorState>,
}

#[derive(Default)]
pub(super) struct SupervisorState {
    pub(super) phase: Phase,
    /// Room the running / in-flight host was spawned for (x007c retarget).
    active_room_id: Option<String>,
}

#[derive(Default)]
pub(super) enum Phase {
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

    /// Spawn host-server for `room_id` if not already running for that room.
    ///
    /// `auth_access_token` + `auth_expires_in`: UI-login access JWT. Injected as child
    /// `ALCHEMY_AUTH_TOKEN` with ParentBroker env **only** when parent env has neither
    /// `AUTH_USER` nor `ALCHEMY_AUTH_TOKEN` (see [`super::auth_ipc::prefers_durable_auth`]). Not written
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
    pub(super) fn refresh_exited(&mut self) {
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
