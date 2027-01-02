//! UI-thread poll/apply for the room-session worker (s-1217).
//!
//! Guarantees: current-generation outcomes only. Non-guarantees: worker internals.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

use crate::scene::SharedState;
use crate::system_ui::SystemUi;

use super::leave_rejoin::apply_rejoin_join_result;
use super::room_bind::{complete_pending_room_bind, RoomBindDefer};
use super::session_worker::{outcome_is_current, SessionAsync, SessionCmd, SessionOutcome};
use crate::surface::desktop::job::AuthJobOutcome;

/// Drain every ready session-worker outcome. Safe to call every frame.
pub(in crate::surface::desktop) fn poll_session_worker(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
    mut room_bind: RoomBindDefer<'_>,
) -> SessionPollEffect {
    let mut effect = SessionPollEffect::default();
    loop {
        match session.try_recv() {
            Ok(outcome) => apply_outcome(
                &mut ApplyOutcomeCtx {
                    ui,
                    shared,
                    zenoh,
                    auth_job,
                    session,
                    room_bind: &mut room_bind,
                    effect: &mut effect,
                },
                outcome,
            ),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                log::error!("room-session worker disconnected");
                recover_disconnected_worker(
                    ui,
                    shared,
                    zenoh,
                    auth_job,
                    session,
                    &mut room_bind,
                    &mut effect,
                );
                break;
            }
        }
    }
    if session.exit_teardown_started && !session.exit_teardown_complete {
        super::session_exit::teardown_session_for_exit(shared, zenoh, session);
    }
    effect
}

#[derive(Default)]
pub(in crate::surface::desktop) struct SessionPollEffect {
    pub bind_finished: bool,
    pub bind_in_room: bool,
}

struct ApplyOutcomeCtx<'a, 'b> {
    ui: &'a mut SystemUi,
    shared: &'a Arc<SharedState>,
    zenoh: &'a mut Option<zenoh::Session>,
    auth_job: &'a mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &'a mut SessionAsync,
    room_bind: &'a mut RoomBindDefer<'b>,
    effect: &'a mut SessionPollEffect,
}

fn apply_outcome(ctx: &mut ApplyOutcomeCtx<'_, '_>, outcome: SessionOutcome) {
    if !outcome_is_current(ctx.session.gen, &outcome) {
        clear_stale_in_flight(ctx.session, &outcome);
        apply_stale_session_outcome(ctx, outcome);
        return;
    }
    match outcome {
        SessionOutcome::Bind {
            zenoh: worker_zenoh,
            result,
            ..
        } => {
            ctx.session.bind_in_flight = false;
            replace_ui_zenoh(ctx.zenoh, worker_zenoh);
            if ctx.session.defer_leave && !ctx.session.exit_teardown_started {
                finish_deferred_leave(ctx);
            } else if !ctx.session.exit_teardown_started {
                if let Some(pending) = ctx.session.pending_bind.take() {
                    complete_pending_room_bind(ctx.ui, ctx.shared, ctx.auth_job, pending, result);
                    ctx.effect.bind_finished = true;
                    ctx.effect.bind_in_room = ctx.ui.state.room.worlds_in_room;
                }
            }
        }
        SessionOutcome::RejoinJoin {
            zenoh: worker_zenoh,
            join,
            ..
        } => {
            ctx.session.rejoin_in_flight = false;
            replace_ui_zenoh(ctx.zenoh, worker_zenoh);
            if ctx.session.defer_leave && !ctx.session.exit_teardown_started {
                finish_deferred_leave(ctx);
            } else if !ctx.session.exit_teardown_started {
                apply_rejoin_join_result(ctx.ui, ctx.room_bind, join);
            }
        }
        SessionOutcome::Kick { target, result, .. } => {
            ctx.session.kick_in_flight = false;
            let leaving = ctx.session.defer_leave
                || ctx.session.leave_in_flight
                || ctx.session.exit_teardown_started;
            match result {
                Ok(()) if leaving => {
                    ctx.ui.state.room_kick_status =
                        format!("Kicked {target} (leaving; skip reconnect)");
                }
                Ok(()) => {
                    ctx.ui.state.room_kick_status =
                        format!("Kicked {target} (key rotated; Rejoin if needed)");
                    // Drive Rejoin via shared; tick_worlds_session_ui mirrors key_stale() each frame.
                    // Do not set worlds_key_stale here — that would hide the false→true transition.
                    ctx.shared.set_key_stale(true);
                    ctx.ui.state.room_kick_sub.clear();
                }
                Err(err) if err.contains("timed out") => {
                    ctx.ui.state.room_kick_status = "Kick timed out (5s)".into();
                }
                Err(err) => {
                    ctx.ui.state.room_kick_status = format!("Kick failed: {err}");
                }
            }
            ctx.ui.mark_dash_form_dirty();
            ctx.ui.rebuild();
            if ctx.session.defer_leave && !ctx.session.exit_teardown_started {
                finish_deferred_leave(ctx);
            }
        }
        SessionOutcome::Leave { .. } => {
            ctx.session.leave_in_flight = false;
            if ctx.session.exit_teardown_started {
                if ctx.zenoh.is_some() {
                    start_close_zenoh_on_worker(ctx.zenoh, ctx.session);
                    return;
                }
                crate::leave_room(ctx.shared, ctx.zenoh);
                ctx.session.exit_teardown_complete = true;
            } else if ctx.session.clear_auth_on_leave {
                ctx.session.clear_auth_on_leave = false;
                if let Ok(mut gate) = ctx.shared.auth.lock() {
                    gate.clear_session();
                }
            } else if let Some(resume) = ctx.session.resume_enter.take() {
                resume_enter_after_leave(ctx, resume);
            }
        }
        SessionOutcome::Reopen {
            zenoh: worker_zenoh,
            result,
            ..
        } => {
            ctx.session.reopen_in_flight = false;
            replace_ui_zenoh(ctx.zenoh, worker_zenoh);
            if ctx.session.defer_leave && !ctx.session.exit_teardown_started {
                finish_deferred_leave(ctx);
            } else {
                match result {
                    Ok(()) => {
                        ctx.session.reopen_backoff.on_success();
                        log::info!(
                            "zenoh reopen while joined: session reopened + room bus rebound"
                        );
                    }
                    Err(err) => {
                        ctx.session
                            .reopen_backoff
                            .on_failure(std::time::Instant::now());
                        log::warn!(
                            "zenoh reopen while joined failed (will retry with backoff): {err}"
                        );
                    }
                }
            }
        }
        SessionOutcome::CloseZenoh { .. } => {
            ctx.session.close_in_flight = false;
            if !ctx.session.exit_teardown_started && ctx.session.defer_leave {
                finish_deferred_leave(ctx);
            }
        }
    }
}

fn finish_deferred_leave(ctx: &mut ApplyOutcomeCtx<'_, '_>) {
    ctx.session.defer_leave = false;
    let handover = ctx.session.defer_leave_handover;
    let stop_host = ctx.session.defer_leave_stop_host;
    let _ =
        super::logout::queue_session_leave(ctx.shared, ctx.zenoh, ctx.session, handover, stop_host);
}

fn clear_stale_in_flight(session: &mut SessionAsync, outcome: &SessionOutcome) {
    match outcome {
        SessionOutcome::Bind { .. } => session.bind_in_flight = false,
        SessionOutcome::RejoinJoin { .. } => session.rejoin_in_flight = false,
        SessionOutcome::Kick { .. } => session.kick_in_flight = false,
        SessionOutcome::Reopen { .. } => session.reopen_in_flight = false,
        SessionOutcome::CloseZenoh { .. } => session.close_in_flight = false,
        SessionOutcome::Leave { .. } => {}
    }
}

fn resume_enter_after_leave(
    ctx: &mut ApplyOutcomeCtx<'_, '_>,
    resume: super::session_worker::ResumeEnter,
) {
    use super::session_worker::ResumeEnter;
    match resume {
        ResumeEnter::Start => super::enter_join::start_session(
            ctx.ui,
            ctx.shared,
            ctx.zenoh,
            ctx.auth_job,
            ctx.session,
        ),
        ResumeEnter::Join => {
            super::enter_join::join_room(ctx.ui, ctx.shared, ctx.zenoh, ctx.auth_job, ctx.session)
        }
        ResumeEnter::WorldsJoin => super::enter_join::worlds_join_guest(
            ctx.ui,
            ctx.shared,
            ctx.zenoh,
            ctx.auth_job,
            ctx.session,
        ),
        ResumeEnter::WorldsHost => super::worlds_host::worlds_host_room(
            ctx.ui,
            ctx.shared,
            ctx.zenoh,
            ctx.auth_job,
            ctx.session,
        ),
        ResumeEnter::HostRescue => super::worlds_host::worlds_host_rescue(
            ctx.ui,
            ctx.shared,
            ctx.zenoh,
            ctx.auth_job,
            ctx.session,
        ),
        ResumeEnter::Takeover => super::worlds_host::worlds_takeover(
            ctx.ui,
            ctx.shared,
            ctx.zenoh,
            ctx.auth_job,
            ctx.session,
        ),
    }
}

fn apply_stale_session_outcome(ctx: &mut ApplyOutcomeCtx<'_, '_>, outcome: SessionOutcome) {
    match outcome {
        SessionOutcome::Bind {
            zenoh: worker_zenoh,
            ..
        }
        | SessionOutcome::RejoinJoin {
            zenoh: worker_zenoh,
            ..
        }
        | SessionOutcome::Reopen {
            zenoh: worker_zenoh,
            ..
        } => {
            apply_stale_zenoh_outcome(ctx, worker_zenoh);
        }
        SessionOutcome::Kick { .. } => {
            if ctx.session.defer_leave && !ctx.session.exit_teardown_started {
                finish_deferred_leave(ctx);
            }
        }
        SessionOutcome::CloseZenoh { .. } => {
            if !ctx.session.exit_teardown_started && ctx.session.defer_leave {
                finish_deferred_leave(ctx);
            }
        }
        SessionOutcome::Leave { .. } => {}
    }
}

fn apply_stale_zenoh_outcome(
    ctx: &mut ApplyOutcomeCtx<'_, '_>,
    worker_zenoh: Option<zenoh::Session>,
) {
    if ctx.session.exit_teardown_started {
        replace_ui_zenoh(ctx.zenoh, worker_zenoh);
        return;
    }
    if ctx.session.defer_leave {
        replace_ui_zenoh(ctx.zenoh, worker_zenoh);
        finish_deferred_leave(ctx);
    } else {
        let mut worker_zenoh = worker_zenoh;
        crate::leave_room(ctx.shared, &mut worker_zenoh);
    }
}

fn replace_ui_zenoh(slot: &mut Option<zenoh::Session>, incoming: Option<zenoh::Session>) {
    if slot.is_some() {
        crate::close_zenoh(slot);
    }
    *slot = incoming;
}

/// Hand the Zenoh slot to the session worker after "Binding…" painted.
pub(in crate::surface::desktop) fn start_room_bind_on_worker(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
    pending: super::room_bind::PendingRoomBind,
) -> Option<super::room_bind::PendingRoomBind> {
    session.bind_in_flight = true;
    session.pending_bind = Some(pending);
    let taken = zenoh.take();
    if let Err(SessionCmd::Bind {
        zenoh: returned, ..
    }) = session.send(SessionCmd::Bind {
        gen: session.gen,
        shared: Arc::clone(shared),
        zenoh: taken,
    }) {
        session.bind_in_flight = false;
        let pending = session.pending_bind.take();
        *zenoh = returned;
        crate::leave_room(shared, zenoh);
        return pending;
    }
    None
}

/// Start a joined-session reopen on the worker (caller already checked backoff / flags).
pub(in crate::surface::desktop) fn start_reopen_on_worker(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
) {
    session.reopen_in_flight = true;
    let taken = zenoh.take();
    if let Err(SessionCmd::Reopen {
        zenoh: returned, ..
    }) = session.send(SessionCmd::Reopen {
        gen: session.gen,
        shared: Arc::clone(shared),
        zenoh: taken,
    }) {
        session.reopen_in_flight = false;
        *zenoh = returned;
        session.reopen_backoff.on_failure(std::time::Instant::now());
    }
}

fn recover_disconnected_worker(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
    room_bind: &mut RoomBindDefer<'_>,
    effect: &mut SessionPollEffect,
) {
    session.bind_in_flight = false;
    session.rejoin_in_flight = false;
    session.kick_in_flight = false;
    session.reopen_in_flight = false;
    session.close_in_flight = false;
    if session.leave_in_flight {
        session.leave_in_flight = false;
        crate::leave_room(shared, zenoh);
        if session.exit_teardown_started {
            session.exit_teardown_complete = true;
        } else if session.clear_auth_on_leave {
            session.clear_auth_on_leave = false;
            if let Ok(mut gate) = shared.auth.lock() {
                gate.clear_session();
            }
        }
    } else if session.exit_teardown_started {
        crate::leave_room(shared, zenoh);
        session.exit_teardown_complete = true;
    }
    let pending = session
        .pending_bind
        .take()
        .or_else(|| room_bind.pending.take());
    if let Some(pending) = pending {
        *room_bind.painted = false;
        complete_pending_room_bind(
            ui,
            shared,
            auth_job,
            pending,
            Err("session worker unavailable".into()),
        );
        effect.bind_finished = true;
        effect.bind_in_room = ui.state.room.worlds_in_room;
    }
}

/// x0068 / #525: while joined, reopen + rebind on mTLS rotation or a closed session.
/// Join-time `None` is owned by deferred bind. Failed reopen waits exponential backoff.
pub(in crate::surface::desktop) fn poll_mtls_reopen(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
    pending_room_bind: bool,
) {
    let joined = shared
        .auth
        .lock()
        .ok()
        .map(|g| g.is_joined())
        .unwrap_or(false);
    if !joined {
        session.reopen_backoff.reset();
        return;
    }
    // Deferred bind owns the first open after Join. Starting reopen here would
    // race `poll_pending_room_bind` and double-open Zenoh on the worker.
    if pending_room_bind || session.busy_for_new_session_op() || session.leave_in_flight {
        return;
    }
    let mtls_pending = shared
        .mtls_reopen_pending
        .load(std::sync::atomic::Ordering::SeqCst);
    // Only `Some(closed)` — not bare `None`. Join leaves `None` until deferred bind
    // paints "Binding…"; treating None as dead would race that path every frame.
    // Failed closed-recovery restores `mtls_reopen_pending` so retry still works after
    // `close_zenoh` left None (see `bind_room_after_join`).
    let session_closed = zenoh.as_ref().is_some_and(zenoh::Session::is_closed);
    if !mtls_pending && !session_closed {
        return;
    }
    if !session
        .reopen_backoff
        .should_attempt(std::time::Instant::now())
    {
        return;
    }
    start_reopen_on_worker(shared, zenoh, session);
}

/// Close a leftover Zenoh session on the worker (`close().wait()` stays off UI).
pub(in crate::surface::desktop) fn start_close_zenoh_on_worker(
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
) {
    if zenoh.is_none() {
        return;
    }
    session.close_in_flight = true;
    let taken = zenoh.take();
    if let Err(SessionCmd::CloseZenoh {
        zenoh: mut returned,
        ..
    }) = session.send(SessionCmd::CloseZenoh {
        gen: session.gen,
        zenoh: taken,
    }) {
        session.close_in_flight = false;
        crate::close_zenoh(&mut returned);
    }
}
