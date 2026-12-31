//! Graceful host-server stop, including the UI-safe async wait (s-1217).
//!
//! Guarantees: cancel is set before reclaiming the child; async stop returns without the
//! ≤10s wait; `ensure_running` / Drop wait for in-flight async stops so a new spawn cannot
//! race a dying child. Non-guarantees: handover success; host crash auto-restart.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::supervisor::{wait_child_exit, HostSupervisor, Phase};

/// Outstanding async shutdown helpers. Shared with the helper thread via `Arc`.
#[derive(Default)]
pub(super) struct ShutdownGate {
    outstanding: Mutex<u32>,
    cv: Condvar,
}

impl ShutdownGate {
    fn begin(&self) {
        if let Ok(mut n) = self.outstanding.lock() {
            *n = n.saturating_add(1);
        }
    }

    fn finish(&self) {
        if let Ok(mut n) = self.outstanding.lock() {
            *n = n.saturating_sub(1);
        }
        self.cv.notify_all();
    }

    pub(super) fn wait(&self) {
        let Ok(mut n) = self.outstanding.lock() else {
            return;
        };
        while *n > 0 {
            n = match self.cv.wait(n) {
                Ok(g) => g,
                Err(_) => return,
            };
        }
    }

    pub(super) fn outstanding(&self) -> u32 {
        match self.outstanding.lock() {
            Ok(n) => *n,
            Err(_) => 0,
        }
    }
}

pub(super) fn shutdown_graceful(supervisor: &HostSupervisor) {
    supervisor.shutdown_gate.wait();
    supervisor
        .cancel_spawn
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Same outstanding gate as async stop so ensure_running cannot spawn over a dying child.
    supervisor.shutdown_gate.begin();
    let taken = take_phase_idle(supervisor);
    finish_taken_phase(taken);
    supervisor.shutdown_gate.finish();
}

pub(super) fn shutdown_graceful_async(supervisor: &HostSupervisor) {
    supervisor
        .cancel_spawn
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Latch before releasing the child so ensure_running cannot spawn over a dying process.
    supervisor.shutdown_gate.begin();
    let taken = take_phase_idle(supervisor);
    match taken {
        Phase::Idle | Phase::Reserved => {
            supervisor.shutdown_gate.finish();
        }
        other => {
            let gate = Arc::clone(&supervisor.shutdown_gate);
            // Hold the child in a slot so a failed spawn can still reclaim it on this thread.
            let slot = Arc::new(Mutex::new(Some(other)));
            let worker_slot = Arc::clone(&slot);
            if let Err(err) = std::thread::Builder::new()
                .name("host-shutdown".into())
                .spawn(move || {
                    if let Some(taken) = worker_slot.lock().ok().and_then(|mut g| g.take()) {
                        finish_taken_phase(taken);
                    }
                    gate.finish();
                })
            {
                log::error!("spawn host-shutdown helper failed: {err}");
                if let Some(taken) = slot.lock().ok().and_then(|mut g| g.take()) {
                    finish_taken_phase(taken);
                }
                supervisor.shutdown_gate.finish();
            }
        }
    }
}

fn take_phase_idle(supervisor: &HostSupervisor) -> Phase {
    let mut g = supervisor.state.lock().expect("host_supervisor state");
    g.active_room_id = None;
    std::mem::replace(&mut g.phase, Phase::Idle)
}

fn finish_taken_phase(taken: Phase) {
    match taken {
        Phase::Idle | Phase::Reserved => {}
        Phase::Starting {
            mut child,
            #[cfg(windows)]
            job,
            ..
        } => {
            log::info!("host supervisor: cancelling in-flight start");
            let _ = child.kill();
            let _ = child.wait();
            #[cfg(windows)]
            drop(job);
        }
        Phase::Running {
            mut child,
            ipc_token,
            pipe,
            #[cfg(windows)]
            job,
        } => {
            match pipe.request_shutdown(&ipc_token) {
                Ok(()) => log::info!("host supervisor: pipe IPC shutdown"),
                Err(err) => log::warn!("host supervisor: pipe IPC shutdown failed: {err}"),
            }
            wait_child_exit(&mut child, Duration::from_secs(10));
            #[cfg(windows)]
            drop(job);
        }
    }
}
