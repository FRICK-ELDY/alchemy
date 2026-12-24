//! Desktop sign-out and explicit operator-mismatch reset flows (x002e / s-965 / s-1101).
//!
//! Guarantees: bumps auth epoch before touching Zenoh, tears down any active room / local host,
//! clears local session and vault keys, and keeps `AssetsOperatorGate` synchronized with any
//! persisted `OperatorMismatchRecord` for the active endpoint.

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
) {
    let (access, refresh) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.refresh_token.clone()))
        .unwrap_or((None, None));
    // Bump epoch first so in-flight join cannot commit past Logout.
    // HTTP logout is best-effort on a worker (does not gate UI).
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    leave_room(shared, zenoh);
    stop_supervised_host(shared);
    if let Ok(mut gate) = shared.auth.lock() {
        gate.clear_session();
    }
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
    log::info!("auth logout — Leave + local session cleared; back to connection select");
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
) {
    let auth_url = shared.get_auth_url();
    prefs::operator::update_prefs(|prefs| {
        prefs.reset_operator_binding(&auth_url);
    });
    shared.assets_operator_gate.clear_persisted_mismatch();
    auth_logout(ui, shared, zenoh, auth_job, room_bind);
    ui.state.connection.home_status =
        "Operator binding reset - confirm endpoint and sign in again".into();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
    log::info!("operator mismatch binding reset for {auth_url}");
}
