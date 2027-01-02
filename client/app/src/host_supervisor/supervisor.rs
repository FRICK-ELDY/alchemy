//! Core [`HostSupervisor`] process lifecycle state machine (Idle / Reserved / Starting / Running).

use anyhow::{bail, Context, Result};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::auth_ipc::{make_token, parent_env_prefers_durable_auth};
use super::pipe::HostPipeIpc;
use super::spawn::spawn_host;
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
pub struct HostSupervisor {
    /// Aborts an in-flight Reserved/Starting start (and reclaim). Cleared on a fresh Idle
    /// claim so a failed Start can retry. Exit stickiness lives in [`Self::exit_latched`]
    /// (this flag alone is not sticky — Exit always sets both).
    pub(super) cancel_spawn: AtomicBool,
    /// Set by [`Self::latch_exit_and_shutdown`] only. Never cleared — blocks later ensure.
    exit_latched: AtomicBool,
    pub(super) state: Mutex<SupervisorState>,
    pub(super) shutdown_gate: Arc<super::shutdown::ShutdownGate>,
    /// True while a desync restart is in flight so AUTH_PUSH cannot nest another restart.
    pub(super) pipe_recovery: AtomicBool,
    /// Last ParentBroker access JWT, expires_in at remember time, and Instant.
    /// Memory-only; never logged. Durable-auth children skip broker push.
    pub(super) last_broker: Mutex<Option<(String, u64, Instant)>>,
}

impl Default for HostSupervisor {
    fn default() -> Self {
        Self {
            cancel_spawn: AtomicBool::new(false),
            exit_latched: AtomicBool::new(false),
            state: Mutex::new(SupervisorState::default()),
            shutdown_gate: Arc::new(super::shutdown::ShutdownGate::default()),
            pipe_recovery: AtomicBool::new(false),
            last_broker: Mutex::new(None),
        }
    }
}

#[derive(Default)]
pub(super) struct SupervisorState {
    pub(super) phase: Phase,
    /// Room the running / in-flight host was spawned for (x007c retarget).
    pub(super) active_room_id: Option<String>,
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
        pipe: Arc<HostPipeIpc>,
        #[cfg(windows)]
        job: JobObject,
    },
    Running {
        child: Child,
        ipc_token: String,
        pipe: Arc<HostPipeIpc>,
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
    /// `auth_access_token` + `auth_expires_in`: UI-login access JWT. Delivered on the
    /// supervised pipe as ParentBroker **only** when parent env has neither `AUTH_USER`
    /// nor `ALCHEMY_AUTH_TOKEN`. Not written into the parent or child process env.
    /// `refresh_token` is never forwarded.
    ///
    /// When a host is already Running/Starting for a **different** room, shut it
    /// down and respawn with `ROOM_ID=room_id` (x007c). Same-room Running (x009f):
    /// - pipe desynced and (durable parent env or UI token + `expires_in ≥ 1`) → restart
    /// - pipe desynced without those credentials → **Err** (stay desynced; no silent respawn)
    /// - UI token + `expires_in ≥ 1` → [`Self::push_access_token_retry`] then Ok
    /// - UI token without usable `expires_in` (and not durable parent env) → **Err**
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
            let mut g = loop {
                self.shutdown_gate.wait();
                let g = self.state.lock().expect("host_supervisor state");
                if self.shutdown_gate.outstanding() == 0 {
                    break g;
                }
            };
            g.refresh_exited();
            match &g.phase {
                Phase::Running { pipe, .. } if g.active_room_id.as_deref() == Some(room_id) => {
                    if pipe.is_desynced() {
                        // Reply lines have no request id; restart instead of resyncing in place.
                        let has_broker = auth_access_token
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .is_some()
                            && auth_expires_in.is_some_and(|e| e >= 1);
                        if parent_env_prefers_durable_auth() || has_broker {
                            log::warn!(
                                "host supervisor: pipe IPC desynchronized; restarting local host"
                            );
                            retarget = true;
                        } else {
                            bail!(
                                "host pipe IPC desynchronized; restart requires ParentBroker token and expires_in ≥ 1"
                            );
                        }
                    } else {
                        drop(g);
                        self.same_room_auth_push(auth_access_token, auth_expires_in)?;
                        return self.require_synced_running();
                    }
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

        std::env::set_var("ROOM_ID", room_id);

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
                    if self.exit_latched.load(Ordering::SeqCst) {
                        bail!("client exit latched — not starting host");
                    }
                    if self.shutdown_gate.outstanding() > 0 {
                        bail!("local host-server shutdown still in progress");
                    }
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

        let finish_fail = |err: anyhow::Error| -> Result<()> {
            let mut g = self.state.lock().expect("host_supervisor state");
            if matches!(g.phase, Phase::Reserved) {
                g.phase = Phase::Idle;
                g.active_room_id = None;
            }
            Err(err)
        };

        let token = make_token();
        let pipe_broker = match parent_broker_for_pipe(auth_access_token, auth_expires_in) {
            Ok(v) => v,
            Err(err) => return finish_fail(err),
        };

        #[cfg(windows)]
        let job = match JobObject::create() {
            Ok(j) => j,
            Err(err) => return finish_fail(err),
        };

        let spawned = match spawn_host(room_id, auth_access_token, auth_expires_in) {
            Ok(s) => s,
            Err(err) => return finish_fail(err.context("spawn host-server")),
        };
        let mut child = spawned.child;
        let pipe = Arc::new(HostPipeIpc::start(spawned.stdin, spawned.stdout));
        log::info!("host-server spawned pid={}", child.id());

        #[cfg(windows)]
        if let Err(err) = job.assign_pid(child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            return finish_fail(err);
        }

        if let Err(err) = pipe.write_bootstrap(
            &token,
            pipe_broker.as_ref().map(|(exp, jwt)| (*exp, jwt.as_str())),
        ) {
            let _ = child.kill();
            let _ = child.wait();
            return finish_fail(err.context("supervised pipe bootstrap"));
        }

        {
            let mut g = self.state.lock().expect("host_supervisor state");
            if self.exit_latched.load(Ordering::SeqCst)
                || self.cancel_spawn.load(Ordering::SeqCst)
                || !matches!(g.phase, Phase::Reserved)
            {
                let _ = child.kill();
                let _ = child.wait();
                if matches!(g.phase, Phase::Reserved) {
                    g.phase = Phase::Idle;
                    g.active_room_id = None;
                }
                bail!("local host-server start cancelled");
            }
            g.phase = Phase::Starting {
                child,
                ipc_token: token.clone(),
                pipe: Arc::clone(&pipe),
                #[cfg(windows)]
                job,
            };
        }

        // Unlocked wait — shutdown may cancel and/or take the child.
        let wait_result = pipe.wait_ready(&self.cancel_spawn, || {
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
            pipe,
            #[cfg(windows)]
            job,
        } = std::mem::replace(&mut g.phase, Phase::Idle)
        else {
            g.active_room_id = None;
            return wait_result.and(Err(anyhow::anyhow!(
                "local host-server start cancelled after ready"
            )));
        };

        if let Err(err) = wait_result {
            g.active_room_id = None;
            kill_child(child);
            #[cfg(windows)]
            drop(job);
            return Err(err);
        }

        g.phase = Phase::Running {
            child,
            ipc_token,
            pipe,
            #[cfg(windows)]
            job,
        };
        log::info!("host-server ready; pipe IPC room_id={room_id}");
        drop(g);
        if let (Some(tok), Some(exp)) = (auth_access_token, auth_expires_in) {
            self.push_access_token_retry(tok, exp);
        }
        self.require_synced_running()
    }

    /// After same-room AUTH_PUSH or start, the child must still be Running on a synced pipe.
    fn require_synced_running(&self) -> Result<()> {
        let mut g = self.state.lock().expect("host_supervisor state");
        g.refresh_exited();
        match &g.phase {
            Phase::Running { pipe, .. } if pipe.is_desynced() => {
                bail!("host pipe desynchronized after AUTH_PUSH");
            }
            Phase::Running { .. } => Ok(()),
            _ => bail!("host not running after AUTH_PUSH"),
        }
    }

    /// Client Exit: sticky latch + cancel + stop. Later [`Self::ensure_running`] will refuse.
    pub fn latch_exit_and_shutdown(&self) {
        self.exit_latched.store(true, Ordering::SeqCst);
        self.shutdown_graceful_async();
    }

    /// Always sets cancel first (so Reserved/Starting abort), then stops any owned child.
    /// Does **not** set [`Self::exit_latched`] — failed Start may retry ensure afterward.
    /// IPC wait runs **outside** the state mutex.
    pub fn shutdown_graceful(&self) {
        super::shutdown::shutdown_graceful(self);
    }

    /// Same wait as [`Self::shutdown_graceful`], but the ≤10s child wait runs off the caller
    /// thread (s-1217). Later [`Self::ensure_running_for_room`] waits until it finishes.
    pub fn shutdown_graceful_async(&self) {
        super::shutdown::shutdown_graceful_async(self);
    }
}

impl Drop for HostSupervisor {
    fn drop(&mut self) {
        self.exit_latched.store(true, Ordering::SeqCst);
        self.cancel_spawn.store(true, Ordering::SeqCst);
        self.shutdown_gate.wait();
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
                #[cfg(windows)]
                job,
                ..
            }
            | Phase::Running {
                mut child,
                #[cfg(windows)]
                job,
                ..
            } => {
                let _ = child.kill();
                let _ = child.wait();
                #[cfg(windows)]
                drop(job);
            }
        }
    }
}

fn parent_broker_for_pipe(
    auth_access_token: Option<&str>,
    auth_expires_in: Option<u64>,
) -> Result<Option<(u64, String)>> {
    if parent_env_prefers_durable_auth() {
        return Ok(None);
    }
    let Some(tok) = auth_access_token.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(expires_in) = auth_expires_in.filter(|&e| e >= 1) else {
        bail!(
            "UI access JWT handoff requires expires_in ≥ 1 (got {:?}); refuse ParentBroker spawn",
            auth_expires_in
        );
    };
    Ok(Some((expires_in, tok.to_string())))
}

fn kill_child(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub(super) fn wait_child_exit(child: &mut Child, budget: Duration) {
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
