//! Room create/start and guest join entry flows on the auth worker.
//!
//! Guarantees: gates on auth before queueing Leave + `set_room_id`, clamps room
//! `content_rating` to the token's age tier, opens the enter overlay, and runs visibility/host/
//! Room Token HTTP on the worker thread.
//! Non-guarantees: deferred room-bus binding (see `room_bind.rs`) or Worlds Host/Takeover.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::api::world;
use crate::join_room_with_access;
use crate::room::install_host_inventory_token;
use crate::scene::SharedState;
use crate::system_ui::{DashTab, OnboardingShell, SystemUi};

use super::logout::queue_leave_before_enter;
use super::session_tick::clear_worlds_session_shell;
use super::session_worker::{ResumeEnter, SessionAsync};
use crate::surface::desktop::job::{
    arm_auth_job, send_enter_progress, spawn_auth_http, stop_host_if_job_current, AuthJobOutcome,
};

/// x0148: `content_rating` to send on room create.
///
/// The picker selection counts only while the Home create panel is actually open; every other
/// route (Settings Advanced Start, Worlds Host) creates `all_ages`. The value is then clamped
/// to what the **token's** age tier may hold (minor → `all_ages`). World still gates (x0146).
pub(super) fn create_rating_for(
    ui: &SystemUi,
    access_token: &str,
) -> crate::prefs::content_rating::ContentRating {
    let tier = crate::api::jwt_sub::age_tier_unverified(access_token);
    let panel_open = ui.state.room.home_create_open
        && ui.state.tab == DashTab::Home
        && ui.state.connection.shell == OnboardingShell::Dash;
    resolve_create_rating(panel_open, ui.state.room.home_content_rating, tier)
}

/// Pure core of [`create_rating_for`] (unit-tested).
pub(super) fn resolve_create_rating(
    panel_open: bool,
    selected: crate::prefs::content_rating::ContentRating,
    tier: crate::prefs::content_rating::AgeTier,
) -> crate::prefs::content_rating::ContentRating {
    if panel_open {
        selected.clamp_for(tier)
    } else {
        crate::prefs::content_rating::ContentRating::AllAges
    }
}

/// Show enter modal on the dash (Create / Join / Host until first frame).
pub(super) fn begin_enter_ui(ui: &mut SystemUi, title: &str, first_log: &str) {
    ui.state.begin_session_enter(title);
    if !first_log.is_empty() {
        ui.state.push_session_enter_log(first_log);
    }
    ui.state.mirror_session_enter_title_to_status();
    ui.state.open = true;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.mark_dash_chrome_dirty();
    ui.rebuild();
}

/// Home Create / Start: visibility ensure, local host when owner, then join (worker).
pub(in crate::surface::desktop) fn start_session(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
) {
    if !ui.state.server_operator {
        ui.state.connection.home_status =
            "Enable Server Operator in Settings to start a host".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        ui.state.connection.home_status = "Auth busy…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Create panel must not reuse an existing room (e.g. `local`) — that keeps
    // prior take-out/despawn scene. Mint once more if the field was never refreshed.
    if ui.state.room.home_create_open {
        let cur = ui.state.room.home_room_id.trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("local") {
            ui.state.room.home_room_id = crate::system_ui::fresh_create_room_id();
        }
    }
    let room = ui.state.room.home_room_id.trim().to_string();
    if room.is_empty() {
        ui.state.connection.home_status =
            "Set room_id before Start (Settings Advanced or create panel)".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Auth gate before Leave (same order as Worlds Join/Host).
    let (access, access_expires_in) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.access_expires_in_remaining()))
        .unwrap_or((None, None));
    let Some(access) = access else {
        ui.state.connection.home_status = "Sign in before starting a session".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    };
    if !session.prepare_for_enter() {
        ui.state.connection.home_status = "Leaving previous session…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Contract: Leave before set_room_id. Zenoh close runs on the session worker.
    if queue_leave_before_enter(shared, zenoh, session, ResumeEnter::Start) {
        ui.state.connection.home_status = "Leaving previous session…".into();
        ui.rebuild();
        return;
    }
    clear_worlds_session_shell(ui);
    shared.set_room_id(Arc::<str>::from(room.as_str()));
    ui.state.room.home_room_id = room;
    let level = ui.state.room.home_access_level;
    let rating = create_rating_for(ui, &access);
    let shared_job = Arc::clone(shared);
    begin_enter_ui(
        ui,
        &format!("Starting host + session ({})…", level.as_str()),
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
        let visibility = world::ensure_room_visibility(
            &world_url,
            &shared_job.get_room_id(),
            &access,
            level,
            rating,
        )
        .map_err(|e| format!("{e:#}"));
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        // Spawn local host only when we own/create the room. Existing rooms → guest Join.
        let room_id = shared_job.get_room_id();
        let mut host_started = false;
        let join = match &visibility {
            Ok(world::VisibilityEnsure::Applied) => {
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
                            Err("start aborted: signed out".into())
                        } else {
                            match join_room_with_access(&shared_job, &access, epoch) {
                                Ok(()) => {
                                    if let Err(err) =
                                        install_host_inventory_token(&shared_job, &access)
                                    {
                                        log::warn!(
                                            "host inventory Token after StartSession host failed: {err:#}"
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
            Ok(world::VisibilityEnsure::LeftExisting) => {
                send_enter_progress(
                    &tx,
                    &shared_job,
                    epoch,
                    0.55,
                    "Joining existing room…",
                    "Not owner — guest Join path",
                );
                if !shared_job.auth_work_is_current(epoch) {
                    Err("join aborted: signed out".into())
                } else {
                    join_room_with_access(&shared_job, &access, epoch).map_err(|e| format!("{e:#}"))
                }
            }
            Err(_) => Err("skipped join (visibility step failed)".into()),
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
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::StartSession { visibility, join });
        }
        // Stale: do not leave_room / stop host — same access Leave→re-Host must stay intact.
    });
}

/// Home / Settings Advanced Join by `room_id` (guest Room Token on the worker).
pub(in crate::surface::desktop) fn join_room(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
) {
    if auth_job.is_some() {
        ui.state.connection.home_status = "Auth busy…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let room = ui.state.room.home_room_id.trim().to_string();
    if room.is_empty() {
        ui.state.connection.home_status = "Set room_id before Join (Settings Advanced)".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Auth gate before Leave (same order as Worlds Join/Host).
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.connection.home_status = "Sign in before joining".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    };
    // Owner Rescue CTA only if catalog already marked this room as ours.
    let catalog_role = ui
        .state
        .room
        .worlds_rooms
        .iter()
        .find(|row| row.room_id == room)
        .map(|row| row.role_hint.as_str());
    let can_host_rescue_on_ok = catalog_role == Some("owner");
    // Tip only when ownership is unknown (room missing from loaded catalog).
    let ownership_unknown = catalog_role.is_none();
    if !session.prepare_for_enter() {
        ui.state.connection.home_status = "Leaving previous session…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    // Contract: Leave before set_room_id. Zenoh close runs on the session worker.
    if queue_leave_before_enter(shared, zenoh, session, ResumeEnter::Join) {
        ui.state.connection.home_status = "Leaving previous session…".into();
        ui.rebuild();
        return;
    }
    clear_worlds_session_shell(ui);
    shared.set_room_id(Arc::<str>::from(room.as_str()));
    ui.state.room.home_room_id = room;
    let shared_job = Arc::clone(shared);
    let tip = if ownership_unknown {
        "Joining… (Refresh catalog if you need Host Rescue as owner)"
    } else {
        "Fetching guest Room Token…"
    };
    begin_enter_ui(ui, "Joining room…", tip);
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
            0.35,
            "Joining room…",
            "Requesting guest Room Token + mTLS",
        );
        let result =
            join_room_with_access(&shared_job, &access, epoch).map_err(|e| format!("{e:#}"));
        if result.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.80,
                "Binding session…",
                "Ticket OK — opening Zenoh bus",
            );
        }
        if shared_job.auth_work_is_current(epoch) {
            // Align with Worlds Join: Waiting/Live shell after ticket OK.
            let _ = tx.send(AuthJobOutcome::JoinRoom {
                result,
                enter_waiting_shell: true,
                can_host_rescue_on_ok,
            });
        }
    });
}

/// Worlds catalog Join as guest for the selected room.
pub(in crate::surface::desktop) fn worlds_join_guest(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut SessionAsync,
) {
    if auth_job.is_some() {
        ui.state.room.worlds_status = "Auth busy…".into();
        ui.rebuild();
        return;
    }
    let Some(room_id) = ui.state.room.worlds_selected.clone() else {
        ui.state.room.worlds_status = "Select a room first".into();
        ui.rebuild();
        return;
    };
    let Some(role_hint) = ui
        .state
        .room
        .worlds_rooms
        .iter()
        .find(|row| row.room_id == room_id)
        .map(|row| row.role_hint.clone())
    else {
        ui.state.room.worlds_status = "Select a room first".into();
        ui.rebuild();
        return;
    };
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.room.worlds_status = "Sign in before joining".into();
        ui.rebuild();
        return;
    };
    let can_host_rescue_on_ok = role_hint == "owner";
    if !session.prepare_for_enter() {
        ui.state.room.worlds_status = "Leaving previous session…".into();
        ui.rebuild();
        return;
    }
    if queue_leave_before_enter(shared, zenoh, session, ResumeEnter::WorldsJoin) {
        ui.state.room.worlds_status = "Leaving previous session…".into();
        ui.rebuild();
        return;
    }
    shared.set_room_id(Arc::<str>::from(room_id.as_str()));
    ui.state.room.home_room_id = room_id;
    // Only set can_host_rescue after successful join (see AuthJobOutcome::JoinRoom).
    clear_worlds_session_shell(ui);
    let shared_job = Arc::clone(shared);
    begin_enter_ui(ui, "Joining as guest…", "Fetching guest Room Token…");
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
            0.35,
            "Joining as guest…",
            "Requesting guest Room Token + mTLS",
        );
        let result =
            join_room_with_access(&shared_job, &access, epoch).map_err(|e| format!("{e:#}"));
        if result.is_ok() {
            send_enter_progress(
                &tx,
                &shared_job,
                epoch,
                0.80,
                "Binding session…",
                "Ticket OK — opening Zenoh bus",
            );
        }
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::JoinRoom {
                result,
                enter_waiting_shell: true,
                can_host_rescue_on_ok,
            });
        }
    });
}
