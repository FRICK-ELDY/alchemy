//! Desktop sign-out and explicit operator-mismatch reset flows (x002e / s-965 / s-1101).
//!
//! Guarantees: bumps auth epoch before touching Zenoh, queues Leave / host stop on the session
//! worker, clears persisted vault keys immediately, and clears the in-memory auth session when
//! that Leave outcome lands (or immediately on worker send failure). Join / Start / Login wait
//! until Leave finishes. Keeps `AssetsOperatorGate` synchronized with any persisted
//! `OperatorMismatchRecord` for the active endpoint.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use crate::api::auth;
use crate::prefs;
use crate::room::leave_room;
use crate::scene::SharedState;
use crate::surface::desktop::job::{discard_auth_job, spawn_auth_http, AuthJobOutcome};
use crate::surface::desktop::support::stop_supervised_host;
use crate::system_ui::{DashTab, SystemUi};

use super::auth_actions::clear_operator_runtime_caches;
use super::room_bind::RoomBindDefer;
use super::session_worker::{SessionAsync, SessionCmd};

/// Queue Leave teardown on the session worker. Auth is cleared when the Leave outcome lands.
pub(in crate::surface::desktop) fn queue_logout_leave(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
) {
    session.clear_auth_on_leave = true;
    if session.leave_in_flight || session.exit_teardown_started {
        return;
    }
    let local_host = shared.host_supervisor.owns_local_host();
    if session.bind_in_flight
        || session.rejoin_in_flight
        || session.reopen_in_flight
        || session.kick_in_flight
        || session.close_in_flight
    {
        session.defer_leave = true;
        session.defer_leave_handover = local_host;
        session.defer_leave_stop_host = true;
        session.leave_in_flight = true;
        return;
    }
    if !queue_session_leave(shared, zenoh, session, local_host, true) {
        session.clear_auth_on_leave = false;
        if let Ok(mut gate) = shared.auth.lock() {
            gate.clear_session();
        }
    }
}

/// True when Join / Start / Host must Leave the current bus before `set_room_id`.
pub(in crate::surface::desktop) fn queue_leave_before_enter(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
    resume: super::session_worker::ResumeEnter,
) -> bool {
    let joined = shared.auth.lock().ok().is_some_and(|g| g.is_joined());
    if zenoh.is_none() && !joined {
        return false;
    }
    session.resume_enter = Some(resume);
    session.drop_app_pending_bind = true;
    // Host Leave still needs handover → stop, even when the next step is Join/Start.
    let local_host = shared.host_supervisor.owns_local_host();
    if queue_session_leave(shared, zenoh, session, local_host, local_host) {
        return true;
    }
    session.resume_enter = None;
    false
}

/// Queue Leave on the session worker. Returns false after a sync fallback teardown.
pub(in crate::surface::desktop) fn queue_session_leave(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
    handover: bool,
    stop_host: bool,
) -> bool {
    session.leave_in_flight = true;
    let taken = zenoh.take();
    if let Err(SessionCmd::Leave {
        zenoh: mut returned,
        ..
    }) = session.send(SessionCmd::Leave {
        gen: session.gen,
        shared: Arc::clone(shared),
        zenoh: taken,
        handover,
        stop_host,
    }) {
        session.leave_in_flight = false;
        if handover {
            super::worlds_host::maybe_handover_before_leave(shared);
        }
        leave_room(shared, &mut returned);
        if stop_host {
            stop_supervised_host(shared);
        }
        *zenoh = returned;
        return false;
    }
    true
}

/// Re-project any persisted `OperatorMismatchRecord` for the current `auth_url` into both
/// `AssetsOperatorGate` and `SystemUi::state.connection.home_affiliation`.
pub(in crate::surface::desktop) fn reproject_persisted_mismatch(
    ui: &mut SystemUi,
    shared: &SharedState,
) {
    if let Some(rec) = prefs::operator::load().mismatch_record_for(&shared.get_auth_url()) {
        shared.assets_operator_gate.block_persisted_mismatch(
            &rec.auth_url,
            &shared.get_world_url(),
            &shared.get_assets_url(),
            &rec.expected_operator_id,
            &rec.observed_operator_id,
        );
        ui.state.connection.home_affiliation =
            crate::api::auth::AffiliationState::OperatorMismatch {
                endpoint: rec.auth_url.clone(),
                expected_operator_id: rec.expected_operator_id.clone(),
                observed_operator_id: rec.observed_operator_id.clone(),
                observed_display_name: String::new(),
                observed_handle_domain: rec.observed_handle_domain.clone().unwrap_or_default(),
            };
    }
}

/// Sign out: bump epoch, Leave, stop supervised host, clear session + refresh vault key.
pub(in crate::surface::desktop) fn auth_logout(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
    session: &mut SessionAsync,
) {
    let (access, refresh) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.refresh_token.clone()))
        .unwrap_or((None, None));
    // Bump epoch first so in-flight join cannot commit past Logout.
    // HTTP logout is best-effort on a worker (does not gate UI).
    // Stop refresh immediately; keep access + room tokens until Leave handover / Intent.
    if let Ok(mut gate) = shared.auth.lock() {
        gate.refresh_token = None;
        gate.access_deadline = None;
        gate.access_hard_expire = None;
    }
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    if !session.kick_in_flight {
        session.invalidate();
    }
    queue_logout_leave(shared, zenoh, session);
    clear_operator_runtime_caches(ui, shared);
    let key = prefs::operator::clear_session_rmw();
    prefs::operator::delete_refresh_vault_key(key, &crate::api::refresh_vault::OsRefreshVault);
    // Re-project any active mismatch halt for the current endpoint so Step1 still offers
    // the explicit confirm/reset banner after a normal logout (reset_operator_mismatch clears
    // the binding before calling auth_logout, so this stays Pending after explicit reset).
    reproject_persisted_mismatch(ui, shared);
    ui.state.reset_auth_to_step1_login();
    ui.state.connection.home_status = "Signed out — choose where to connect".into();
    ui.state.tab = DashTab::Home;
    ui.state.reload_connection_profiles();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
    log::info!("auth logout — Leave queued; in-memory session clears when Leave finishes");
    if let Some(access) = access {
        let auth_url = shared.get_auth_url();
        spawn_auth_http(move || {
            let _ = auth::logout(&auth_url, &access, refresh.as_deref());
        });
    }
}

/// Explicit user confirmation after `operator_id` mismatch (s-965): clear saved operator binding
/// and mismatch halt for the current `auth_url`, then perform a full sign-out to Step1.
pub(in crate::surface::desktop) fn reset_operator_mismatch(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    room_bind: RoomBindDefer<'_>,
    session: &mut SessionAsync,
) {
    let auth_url = shared.get_auth_url();
    prefs::operator::update_prefs(|prefs| {
        prefs.reset_operator_binding(&auth_url);
    });
    shared.assets_operator_gate.clear_persisted_mismatch();
    auth_logout(ui, shared, zenoh, auth_job, room_bind, session);
    ui.state.connection.home_status =
        "Operator binding reset - confirm endpoint and sign in again".into();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
    log::info!("operator mismatch binding reset for {auth_url}");
}
