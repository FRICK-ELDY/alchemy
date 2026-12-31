//! Worlds compute-host start, rescue, takeover, handover, and host-authority conflict handling.
//!
//! Guarantees: runs owner reclaim / takeover / accept_handover + supervised host spawn + join
//! on the auth worker, dormants before leave/exit via bounded handover, and handles 409 host
//! authority conflicts without wiping the user's access session.
//! Non-guarantees: server-side host lease / CAS authority (world server decides).

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::api::world;
use crate::join_room_with_access;
use crate::room::install_host_inventory_token;
use crate::scene::SharedState;
use crate::system_ui::SystemUi;

use super::enter_join::begin_enter_ui;
use super::logout::queue_leave_before_enter;
use super::session_tick::clear_worlds_session_shell;
use super::session_worker::{ResumeEnter, SessionAsync};
use crate::surface::desktop::job::{
    arm_auth_job, send_enter_progress, spawn_auth_http, stop_host_if_job_current, AuthJobOutcome,
};
use crate::surface::desktop::support::stop_supervised_host;

/// Packed Host start so the worker resume path stays under clippy's argument limit.
pub(super) struct HostStart {
    pub(super) room_id: String,
    pub(super) kind: HostStartKind,
    pub(super) resume: ResumeEnter,
}

/// How local host spawn claims compute-host authority (x0080).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostStartKind {
    /// Owner create/PUT path (Organizing / Host Rescue as owner).
    Owner,
    /// CAS takeover while dormant / lease-expired.
    Takeover,
    /// Handover candidate — must `accept_handover` before host Token (x00a1).
    Nominated,
}

/// Worlds Host for an owned room (Server Operator only).
pub(in crate::surface::desktop) fn worlds_host_room(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
) {
    if !ui.state.server_operator {
        ui.state.room.worlds_status = "Enable Server Operator in Settings to host".into();
        ui.rebuild();
        return;
    }
    let room_id = match ui.state.room.worlds_selected.as_ref().and_then(|sel| {
        ui.state
            .room
            .worlds_rooms
            .iter()
            .find(|row| &row.room_id == sel)
    }) {
        Some(row) if row.role_hint == "owner" => row.room_id.clone(),
        Some(_) => {
            ui.state.room.worlds_status = "Only the owner can host this room".into();
            ui.rebuild();
            return;
        }
        None => {
            ui.state.room.worlds_status = "Select a room to host".into();
            ui.rebuild();
            return;
        }
    };
    start_worlds_host(
        ui,
        shared,
        zenoh,
        auth_job,
        session,
        HostStart {
            room_id,
            kind: HostStartKind::Owner,
            resume: ResumeEnter::WorldsHost,
        },
    );
}

/// Host Rescue for the joined room (owner, or nominated handover candidate).
pub(in crate::surface::desktop) fn worlds_host_rescue(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
) {
    // Ignore catalog selection — always the actually joined room.
    if !ui.state.server_operator {
        ui.state.room.worlds_status = "Enable Server Operator in Settings to host this room".into();
        ui.rebuild();
        return;
    }
    // Prefer accept when local is the nominated candidate (even if also owner).
    let kind = if ui.state.room.worlds_nominated_host {
        HostStartKind::Nominated
    } else if ui.state.room.worlds_can_host_rescue {
        HostStartKind::Owner
    } else {
        ui.state.room.worlds_status = "Not allowed to host this room".into();
        ui.rebuild();
        return;
    };
    let room_id = shared.get_room_id().to_string();
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Not in a room to host".into();
        ui.rebuild();
        return;
    }
    start_worlds_host(
        ui,
        shared,
        zenoh,
        auth_job,
        session,
        HostStart {
            room_id,
            kind,
            resume: ResumeEnter::HostRescue,
        },
    );
}

/// Take over a dormant room's compute host (x0080).
pub(in crate::surface::desktop) fn worlds_takeover(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
) {
    if !ui.state.server_operator {
        ui.state.room.worlds_status = "Enable Server Operator in Settings to take over host".into();
        ui.rebuild();
        return;
    }
    if !ui.state.room.worlds_can_takeover {
        ui.state.room.worlds_status = "Takeover unavailable (session still active)".into();
        ui.rebuild();
        return;
    }
    let room_id = shared.get_room_id().to_string();
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Not in a room to take over".into();
        ui.rebuild();
        return;
    }
    start_worlds_host(
        ui,
        shared,
        zenoh,
        auth_job,
        session,
        HostStart {
            room_id,
            kind: HostStartKind::Takeover,
            resume: ResumeEnter::Takeover,
        },
    );
}

/// x0080 / x00a1: Leave always dormants with `target_sub: nil` (no auto-nominate).
///
/// Auto-nominating the first Presence peer handed host to strangers in public rooms
/// (candidate then auto-accepted). Explicit nominate remains a separate, consented flow.
/// Runs ureq off this thread but waits up to 3s so stop-host does not race the CAS.
pub(in crate::surface::desktop) fn maybe_handover_before_leave(shared: &SharedState) {
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        log::warn!("handover skipped: no access token");
        return;
    };
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        return;
    }
    let world_url = shared.get_world_url();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = world::handover(&world_url, &access, room_id.as_ref(), None);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(summary)) => {
            log::info!(
                "handover ok room={} state={} active_host={:?} candidate={:?}",
                summary.room_id,
                summary.state,
                summary.active_host_sub,
                summary.handover_candidate_sub
            );
        }
        Ok(Err(err)) => log::warn!("handover before Leave failed: {err:#}"),
        Err(_) => log::warn!("handover before Leave timed out (3s)"),
    }
}

/// x0080: world 409 host claim/lease race — keep access JWT; stop local host / stay Waiting.
pub(super) fn is_host_authority_conflict(err: &str) -> bool {
    err.contains("host_claim_conflict")
        || err.contains("host_lease_conflict")
        || err.contains("takeover_conflict")
}

pub(super) fn apply_host_authority_conflict(ui: &mut SystemUi, shared: &SharedState, err: &str) {
    stop_supervised_host(shared);
    ui.state.room.worlds_nominated_host = false;
    // Stay in-room Waiting when already joined; otherwise clear enter shell only.
    // Do not invent Takeover CTA — pending candidate still yields server 409 until poll.
    if ui.state.room.worlds_in_room {
        ui.state.room.worlds_waiting_host = true;
        ui.state.room.worlds_can_takeover = false;
        ui.state.room.worlds_can_host_rescue = false;
        ui.state.room.session_enter_active = false;
        ui.state.room.session_enter_close_dash_on_live = false;
        ui.state.connection.home_status =
            "Host claim lost (409) — waiting; Takeover when dormant (no re-login)".into();
        ui.state.room.worlds_status = ui.state.connection.home_status.clone();
    } else {
        clear_worlds_session_shell(ui);
        ui.state.connection.home_status =
            "Host claim lost (409) — another host holds the room (no re-login)".into();
        ui.state.room.worlds_status = ui.state.connection.home_status.clone();
    }
    log::warn!("host authority conflict (session kept): {err}");
}

/// Client Exit: sticky exit latch + stop (Start HTTP 中の Exit でも後続 ensure を拒否).
pub(in crate::surface::desktop) fn exit_stop_supervised_host(shared: &SharedState) {
    shared.host_supervisor.latch_exit_and_shutdown();
}

/// Worlds Host / Host Rescue / Takeover path (leave → spawn → rejoin).
pub(super) fn start_worlds_host(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
    start: HostStart,
) {
    let HostStart {
        room_id,
        kind,
        resume,
    } = start;
    if auth_job.is_some() {
        ui.state.room.worlds_status = "Auth busy…".into();
        ui.rebuild();
        return;
    }
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Select a room to host".into();
        ui.rebuild();
        return;
    }
    let (access, access_expires_in) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.access_expires_in_remaining()))
        .unwrap_or((None, None));
    let Some(access) = access else {
        ui.state.room.worlds_status = "Sign in before hosting".into();
        ui.rebuild();
        return;
    };
    let level = ui.state.room.home_access_level;
    // Host / Rescue / Takeover never intend to create a room; if the row is gone and the POST
    // creates it anyway, it is `all_ages` regardless of any stale picker state (x0148).
    let rating = crate::prefs::content_rating::ContentRating::AllAges;
    if !session.prepare_for_enter() {
        ui.state.room.worlds_status = "Leaving previous session…".into();
        ui.rebuild();
        return;
    }
    // MVP vs slice: leave → spawn → rejoin (not stay-joined rescue).
    if queue_leave_before_enter(shared, zenoh, session, resume) {
        ui.state.room.worlds_status = "Leaving previous session…".into();
        ui.rebuild();
        return;
    }
    shared.set_room_id(Arc::<str>::from(room_id.as_str()));
    ui.state.room.home_room_id = room_id;
    clear_worlds_session_shell(ui);
    let shared_job = Arc::clone(shared);
    begin_enter_ui(
        ui,
        &format!("Starting host ({})…", level.as_str()),
        "Ensuring room visibility…",
    );
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        send_enter_progress(
            &tx,
            &shared_job,
            epoch,
            0.15,
            "Ensuring room…",
            "PUT/create room visibility",
        );
        let world_url = shared_job.get_world_url();
        let room_id = shared_job.get_room_id();
        let visibility =
            world::ensure_room_visibility(&world_url, room_id.as_ref(), &access, level, rating)
                .map_err(|e| format!("{e:#}"));
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        let claim = match kind {
            HostStartKind::Owner => match &visibility {
                Ok(world::VisibilityEnsure::Applied) => {
                    // Explicit reclaim only when another sub holds claim/candidate.
                    // Self live/claimed: keep overlay (#308) — do not wipe via handover(nil).
                    let local_sub = shared_job
                        .auth
                        .lock()
                        .ok()
                        .and_then(|g| g.local_sub.clone());
                    // Only clear dormant claims / pending candidates. Live hosts
                    // (incl. #445 nominate-while-active) stay fail-closed — do not wipe.
                    let need_reclaim = world::get_room(&world_url, &access, room_id.as_ref())
                        .ok()
                        .zip(local_sub)
                        .is_some_and(|(summary, me)| {
                            // Live (self or other, incl. #445 nominate-pending): do not wipe.
                            if summary.state == "active" {
                                return false;
                            }
                            let other_claimed_dormant = summary
                                .active_host_sub
                                .as_deref()
                                .is_some_and(|h| h != me.as_str());
                            let other_cand = summary
                                .handover_candidate_sub
                                .as_deref()
                                .is_some_and(|c| c != me.as_str());
                            // Self claimed-dormant + other candidate still needs cancel.
                            other_claimed_dormant || other_cand
                        });
                    if need_reclaim {
                        send_enter_progress(
                            &tx,
                            &shared_job,
                            epoch,
                            0.28,
                            "Reclaiming host…",
                            "POST /rooms/:id/handover target_sub=null",
                        );
                        world::handover(&world_url, &access, room_id.as_ref(), None)
                            .map(|_| ())
                            .map_err(|e| format!("{e:#}"))
                    } else {
                        Ok(())
                    }
                }
                Ok(world::VisibilityEnsure::LeftExisting) => {
                    Err("cannot host: not room owner (visibility unchanged)".into())
                }
                Err(e) => Err(e.clone()),
            },
            HostStartKind::Takeover => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.28,
                    "Claiming host…",
                    "POST /rooms/:id/takeover",
                );
                world::takeover(&world_url, &access, room_id.as_ref())
                    .map(|_| ())
                    .map_err(|e| format!("{e:#}"))
            }
            HostStartKind::Nominated => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.28,
                    "Accepting handover…",
                    "POST /rooms/:id/handover/accept",
                );
                // #308: skip re-accept when claim TTL still holds (same helper as Waiting CTA).
                let local_sub = shared_job
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.local_sub.clone());
                let already_claimed = local_sub.as_ref().is_some_and(|sub| {
                    world::get_room(&world_url, &access, room_id.as_ref())
                        .ok()
                        .is_some_and(|s| world::waiting_claimed_by_local(&s, sub))
                });
                if already_claimed {
                    Ok(())
                } else {
                    world::accept_handover(&world_url, &access, room_id.as_ref())
                        .map(|_| ())
                        .map_err(|e| format!("{e:#}"))
                }
            }
        };
        let mut host_started = false;
        let join = match claim {
            Ok(()) => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.40,
                    "Starting local host…",
                    "Spawning host-server",
                );
                match shared_job.host_supervisor.ensure_running_for_room(
                    room_id.as_ref(),
                    Some(access.as_str()),
                    access_expires_in,
                ) {
                    Ok(()) => {
                        host_started = true;
                        send_enter_progress(
                            &tx,
                            &shared_job,
                            epoch,
                            0.72,
                            "Joining room…",
                            "host-server ready — fetching Room Token",
                        );
                        if !shared_job.auth_work_is_current(epoch) {
                            // Stale: Leave keeps host; do not stop a possible re-Host.
                            Err("host start aborted: signed out".into())
                        } else {
                            match join_room_with_access(&shared_job, &access, epoch) {
                                Ok(()) => {
                                    if let Err(err) =
                                        install_host_inventory_token(&shared_job, &access)
                                    {
                                        log::warn!(
                                            "host inventory Token after Host join failed: {err:#}"
                                        );
                                    }
                                    Ok(())
                                }
                                Err(e) => Err(format!("{e:#}")),
                            }
                        }
                    }
                    Err(err) => Err(format!("local host-server start failed: {err:#}")),
                }
            }
            Err(err) => Err(err),
        };
        if join.is_err() && host_started {
            stop_host_if_job_current(&shared_job, epoch);
        }
        if join.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.85,
                "Binding session…",
                "Room Token OK — opening Zenoh bus",
            );
        }
        // Non-owner Takeover/Nominated often get LeftExisting on visibility PUT; UI Host path
        // still needs Applied once claim+join succeeded (x0080).
        let visibility = match kind {
            HostStartKind::Owner => visibility,
            HostStartKind::Takeover | HostStartKind::Nominated if join.is_ok() => {
                Ok(world::VisibilityEnsure::Applied)
            }
            HostStartKind::Takeover | HostStartKind::Nominated => visibility,
        };
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::StartSession { visibility, join });
        }
        // Stale: Leave/Logout already bumped epoch and owns teardown — do not stop a newer host.
    });
}
