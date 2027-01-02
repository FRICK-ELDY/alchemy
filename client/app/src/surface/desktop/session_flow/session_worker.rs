//! Dedicated Desktop worker for room-session state transitions (s-1217).
//!
//! Guarantees: bind / rejoin join / kick / leave teardown / mTLS reopen / leftover Zenoh
//! close run on one `room-session` thread; the UI only sends commands and polls outcomes
//! tagged with a generation. Outcomes for a bumped generation are dropped by the poller.
//! Kick in flight keeps generation so evict stays fenced. A stale bind/rejoin/reopen
//! returns the worker-held Zenoh so Leave can handover then put Leave Intent in the
//! original order.
//! Non-guarantees: aborting an in-flight Zenoh open or HTTP call; those finish and are
//! discarded.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::api::world;
use crate::room::install_host_inventory_token;
use crate::scene::SharedState;
use crate::{bind_room_after_join, join_room_with_access, leave_room};

use super::session_gen::session_result_is_current;
use super::worlds_host::maybe_handover_before_leave;

const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<zenoh::Session>();
};

/// Command executed on the dedicated session thread.
pub(in crate::surface::desktop) enum SessionCmd {
    Bind {
        gen: u64,
        shared: Arc<SharedState>,
        zenoh: Option<zenoh::Session>,
    },
    RejoinJoin {
        gen: u64,
        shared: Arc<SharedState>,
        zenoh: Option<zenoh::Session>,
        access: String,
        restore_host_inventory: bool,
        epoch: u64,
    },
    Kick {
        gen: u64,
        shared: Arc<SharedState>,
        world_url: String,
        access: String,
        room_id: String,
        target: String,
    },
    Leave {
        gen: u64,
        shared: Arc<SharedState>,
        zenoh: Option<zenoh::Session>,
        handover: bool,
        stop_host: bool,
    },
    Reopen {
        gen: u64,
        shared: Arc<SharedState>,
        zenoh: Option<zenoh::Session>,
    },
    /// Drop a leftover Zenoh session off the UI thread (`close().wait()`).
    CloseZenoh {
        gen: u64,
        zenoh: Option<zenoh::Session>,
    },
}

/// After a worker Leave finishes, re-enter the room the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::surface::desktop) enum ResumeEnter {
    Start,
    Join,
    WorldsJoin,
    WorldsHost,
    HostRescue,
    Takeover,
}

/// Outcome polled on the UI thread.
pub(in crate::surface::desktop) enum SessionOutcome {
    Bind {
        gen: u64,
        zenoh: Option<zenoh::Session>,
        result: Result<(), String>,
    },
    RejoinJoin {
        gen: u64,
        zenoh: Option<zenoh::Session>,
        join: Result<(), String>,
    },
    Kick {
        gen: u64,
        target: String,
        result: Result<(), String>,
    },
    Leave {
        gen: u64,
    },
    Reopen {
        gen: u64,
        zenoh: Option<zenoh::Session>,
        result: Result<(), String>,
    },
    CloseZenoh {
        gen: u64,
    },
}

impl SessionOutcome {
    pub(in crate::surface::desktop) fn gen(&self) -> u64 {
        match self {
            Self::Bind { gen, .. }
            | Self::RejoinJoin { gen, .. }
            | Self::Kick { gen, .. }
            | Self::Leave { gen }
            | Self::Reopen { gen, .. }
            | Self::CloseZenoh { gen } => *gen,
        }
    }
}

/// UI-owned handle: generation fence + worker channels + in-flight flags.
pub(in crate::surface::desktop) struct SessionAsync {
    pub gen: u64,
    pub clear_auth_on_leave: bool,
    live_gen: Arc<AtomicU64>,
    cmd_tx: Sender<SessionCmd>,
    outcome_rx: Receiver<SessionOutcome>,
    #[cfg(test)]
    outcome_tx: Sender<SessionOutcome>,
    pub bind_in_flight: bool,
    pub leave_in_flight: bool,
    pub rejoin_in_flight: bool,
    pub kick_in_flight: bool,
    pub reopen_in_flight: bool,
    pub close_in_flight: bool,
    pub reopen_backoff: super::session_gen::ReopenBackoff,
    pub pending_bind: Option<super::room_bind::PendingRoomBind>,
    pub defer_leave: bool,
    pub defer_leave_handover: bool,
    pub defer_leave_stop_host: bool,
    pub resume_enter: Option<ResumeEnter>,
    pub drop_app_pending_bind: bool,
    pub exit_teardown_started: bool,
    pub exit_leave_queued: bool,
    pub exit_teardown_complete: bool,
}

impl SessionAsync {
    pub(in crate::surface::desktop) fn start() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (outcome_tx, outcome_rx) = mpsc::channel();
        let live_gen = Arc::new(AtomicU64::new(1));
        let worker_gen = Arc::clone(&live_gen);
        let worker_tx = outcome_tx.clone();
        if let Err(err) = thread::Builder::new()
            .name("room-session".into())
            .spawn(move || session_worker_loop(cmd_rx, worker_tx, worker_gen))
        {
            log::error!("spawn room-session worker failed: {err}");
        }
        Self {
            gen: 1,
            clear_auth_on_leave: false,
            live_gen,
            cmd_tx,
            outcome_rx,
            #[cfg(test)]
            outcome_tx,
            bind_in_flight: false,
            leave_in_flight: false,
            rejoin_in_flight: false,
            kick_in_flight: false,
            reopen_in_flight: false,
            close_in_flight: false,
            reopen_backoff: super::session_gen::ReopenBackoff::default(),
            pending_bind: None,
            defer_leave: false,
            defer_leave_handover: false,
            defer_leave_stop_host: false,
            resume_enter: None,
            drop_app_pending_bind: false,
            exit_teardown_started: false,
            exit_leave_queued: false,
            exit_teardown_complete: false,
        }
    }

    /// Bump generation so in-flight bind/reopen/kick cannot commit. Does not join the worker.
    /// Leave teardown keeps its generation and flags so Join / Login stay blocked until
    /// the Leave outcome lands. Kick in flight also keeps generation so `request_kick_evict`
    /// stays fenced by the worker, not only by caller busy checks. Bind / rejoin / reopen /
    /// close flags stay set until the worker returns the session, so Leave can wait instead
    /// of sending `zenoh: None`.
    pub(in crate::surface::desktop) fn invalidate(&mut self) {
        if self.leave_in_flight || self.kick_in_flight {
            self.resume_enter = None;
            return;
        }
        self.bump_generation();
    }

    fn bump_generation(&mut self) {
        self.gen = self.gen.wrapping_add(1);
        self.live_gen.store(self.gen, Ordering::SeqCst);
        self.kick_in_flight = false;
        self.pending_bind = None;
        self.clear_auth_on_leave = false;
        self.defer_leave = false;
        self.resume_enter = None;
        self.reopen_backoff.reset();
    }

    pub(in crate::surface::desktop) fn send(&self, cmd: SessionCmd) -> Result<(), SessionCmd> {
        self.cmd_tx.send(cmd).map_err(|err| {
            log::error!("room-session worker send failed: {}", err);
            err.0
        })
    }

    pub(in crate::surface::desktop) fn try_recv(&self) -> Result<SessionOutcome, TryRecvError> {
        self.outcome_rx.try_recv()
    }

    /// Always bump generation, including during Leave / Kick, so Exit/Close can cancel in-flight bind.
    pub(in crate::surface::desktop) fn force_invalidate(&mut self) {
        let kick = self.kick_in_flight;
        let close = self.close_in_flight;
        self.leave_in_flight = false;
        self.clear_auth_on_leave = false;
        self.kick_in_flight = false;
        self.bump_generation();
        // Worker may still be finishing Kick / Close; keep flags so Exit waits for the outcome.
        self.kick_in_flight = kick;
        self.close_in_flight = close;
    }

    pub(in crate::surface::desktop) fn busy_for_new_session_op(&self) -> bool {
        self.bind_in_flight
            || self.leave_in_flight
            || self.rejoin_in_flight
            || self.reopen_in_flight
            || self.kick_in_flight
            || self.close_in_flight
            || self.exit_teardown_started
    }

    /// In-flight session transitions must finish before Join / Start / Login / Apply.
    /// Otherwise bump gen so an older bind/reopen cannot land on the new enter.
    pub(in crate::surface::desktop) fn prepare_for_enter(&mut self) -> bool {
        if self.busy_for_new_session_op() {
            return false;
        }
        self.invalidate();
        true
    }

    #[cfg(test)]
    pub(in crate::surface::desktop) fn inject_outcome(&self, outcome: SessionOutcome) {
        let _ = self.outcome_tx.send(outcome);
    }
}

fn session_worker_loop(
    cmd_rx: Receiver<SessionCmd>,
    outcome_tx: Sender<SessionOutcome>,
    live_gen: Arc<AtomicU64>,
) {
    while let Ok(cmd) = cmd_rx.recv() {
        let outcome = match cmd {
            SessionCmd::Bind {
                gen,
                shared,
                mut zenoh,
            } => {
                let result = if session_result_is_current(live_gen.load(Ordering::SeqCst), gen) {
                    bind_room_after_join(&shared, &mut zenoh).map_err(|e| format!("{e:#}"))
                } else {
                    Err("session generation cancelled".into())
                };
                SessionOutcome::Bind { gen, zenoh, result }
            }
            SessionCmd::RejoinJoin {
                gen,
                shared,
                mut zenoh,
                access,
                restore_host_inventory,
                epoch,
            } => {
                let join = if !session_result_is_current(live_gen.load(Ordering::SeqCst), gen)
                    || !shared.auth_work_is_current(epoch)
                {
                    Err("session generation cancelled".into())
                } else {
                    leave_room(&shared, &mut zenoh);
                    match join_room_with_access(&shared, &access, epoch) {
                        Ok(()) => {
                            if restore_host_inventory {
                                if let Err(err) = install_host_inventory_token(&shared, &access) {
                                    log::warn!("host inventory Token after Rejoin failed: {err:#}");
                                }
                            }
                            Ok(())
                        }
                        Err(e) => Err(format!("{e:#}")),
                    }
                };
                SessionOutcome::RejoinJoin { gen, zenoh, join }
            }
            SessionCmd::Kick {
                gen,
                shared,
                world_url,
                access,
                room_id,
                target,
            } => {
                let result = if session_result_is_current(live_gen.load(Ordering::SeqCst), gen) {
                    kick_with_timeout(&world_url, &access, &room_id, &target)
                } else {
                    Err("session generation cancelled".into())
                };
                if result.is_ok() && session_result_is_current(live_gen.load(Ordering::SeqCst), gen)
                {
                    if let Err(err) = shared.host_supervisor.request_kick_evict(&target) {
                        log::warn!("KICK_EVICT after kick HTTP failed (probe fallback): {err:#}");
                    }
                }
                SessionOutcome::Kick {
                    gen,
                    target,
                    result,
                }
            }
            SessionCmd::Leave {
                gen,
                shared,
                mut zenoh,
                handover,
                stop_host,
            } => {
                if handover {
                    maybe_handover_before_leave(&shared);
                }
                leave_room(&shared, &mut zenoh);
                if stop_host {
                    shared.host_supervisor.shutdown_graceful();
                }
                SessionOutcome::Leave { gen }
            }
            SessionCmd::Reopen {
                gen,
                shared,
                mut zenoh,
            } => {
                let result = if session_result_is_current(live_gen.load(Ordering::SeqCst), gen) {
                    bind_room_after_join(&shared, &mut zenoh).map_err(|e| format!("{e:#}"))
                } else {
                    Err("session generation cancelled".into())
                };
                SessionOutcome::Reopen { gen, zenoh, result }
            }
            SessionCmd::CloseZenoh { gen, mut zenoh } => {
                crate::close_zenoh(&mut zenoh);
                SessionOutcome::CloseZenoh { gen }
            }
        };
        if outcome_tx.send(outcome).is_err() {
            break;
        }
    }
}

fn kick_with_timeout(
    world_url: &str,
    access: &str,
    room_id: &str,
    target: &str,
) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let world_url = world_url.to_string();
    let access = access.to_string();
    let room_id = room_id.to_string();
    let target_job = target.to_string();
    thread::spawn(move || {
        let result = world::kick_member(&world_url, &access, &room_id, &target_job);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(format!("{err:#}")),
        Err(RecvTimeoutError::Timeout) => Err("Kick timed out (5s)".into()),
        Err(RecvTimeoutError::Disconnected) => Err("Kick worker dropped".into()),
    }
}

pub(in crate::surface::desktop) fn outcome_is_current(
    current: u64,
    outcome: &SessionOutcome,
) -> bool {
    session_result_is_current(current, outcome.gen())
}
