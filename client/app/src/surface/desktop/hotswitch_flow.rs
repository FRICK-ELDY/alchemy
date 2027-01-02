//! Desktop side of the x0053 hotswitch: Dash mirror of the presentation gate, F8 manual
//! flip, Dash auto toggle, and XR-requested leave / rejoin / host shutdown.
//!
//! Guarantees: the presentation gate is the SoT for auto / suppressed (Dash only mirrors
//! it or stores the toggle); XR leave / rejoin / exit run from any poll; Step1 endpoints /
//! auth HTTP run only after Dash pull (Redraw) because Desktop owns Zenoh + HTTP
//! (x00d5 / companion auth).
//! Non-guarantee: input-ownership edges (look / Grab / Intent reset, window title) stay on
//! `App` in `mod.rs`.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use crate::prefs;
use crate::scene::SharedState;
use crate::surface::hotswitch::DesktopRole;
use crate::system_ui::{DashTab, OnboardingShell, SystemUi};

use super::job::{discard_auth_job, AuthJobOutcome};
use super::session_flow::{
    apply_operator_endpoints, auth_login, auth_register, clear_operator_runtime_caches,
    retry_connection_probe, start_session, worlds_host_rescue, worlds_leave, worlds_rejoin,
    RoomBindDefer,
};

/// Mirror the presentation gate's hotswitch state into Dash. Returns true when the
/// visible hotswitch view changed (caller rebuilds while the dash is open).
pub(super) fn sync_hotswitch_ui_state(
    ui: &mut SystemUi,
    shared: &SharedState,
    role: DesktopRole,
) -> bool {
    let auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    let suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    let prev_auto = ui.state.hotswitch_auto;
    let prev_suppressed = ui.state.hotswitch_suppressed;
    let prev_available = ui.state.hotswitch_available;
    let prev_label = ui.state.hotswitch_label.clone();
    // Hotswitch controls only after READY (same gate as F8). Local gate only.
    // PresentationGate is SoT for auto/suppressed — not SharedDashLogic.
    ui.state.hotswitch_available =
        role == DesktopRole::Companion && shared.presentation.xr_session_started();
    ui.state.hotswitch_auto = auto;
    ui.state.hotswitch_suppressed = suppressed;
    ui.state.refresh_hotswitch_label();
    prev_auto != auto
        || prev_suppressed != suppressed
        || prev_available != ui.state.hotswitch_available
        || ui.state.hotswitch_label != prev_label
}

/// XR-requested AuthLogout / Room Leave / Rejoin / host shutdown (Desktop owns Zenoh).
///
/// Safe from `about_to_wait` (no SharedDash form dependency). Operator / auth HTTP
/// live in [`poll_presentation_auth_requests`] after a Dash pull (Redraw only).
pub(super) fn poll_presentation_requests(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
    session: &mut super::session_flow::SessionAsync,
) {
    if session.exit_teardown_started {
        let _ = shared.presentation.take_leave_requested();
        let _ = shared.presentation.take_session_leave_requested();
        let _ = shared.presentation.take_rejoin_requested();
        let _ = shared.presentation.take_host_shutdown_requested();
        return;
    }
    if shared.presentation.take_reset_operator_mismatch_requested() {
        super::session_flow::reset_operator_mismatch(
            ui, shared, zenoh, auth_job, room_bind, session,
        );
        log::info!("hotswitch: Desktop performed reset_operator_mismatch for XR");
        let _ = shared.presentation.take_leave_requested();
        let _ = shared.presentation.take_session_leave_requested();
        let _ = shared.presentation.take_rejoin_requested();
        return;
    }
    if shared.presentation.take_leave_requested() {
        let had_zenoh = zenoh.is_some();
        if !had_zenoh {
            log::warn!(
                "hotswitch: leave requested but Zenoh is None — clearing auth without Leave put"
            );
        }
        // Bump epoch before Leave so in-flight join cannot commit past this point.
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
        super::session_flow::queue_logout_leave(shared, zenoh, session);
        clear_operator_runtime_caches(ui, shared);
        let key = prefs::operator::clear_session_rmw();
        prefs::operator::delete_refresh_vault_key(key, &crate::api::refresh_vault::OsRefreshVault);
        super::session_flow::reproject_persisted_mismatch(ui, shared);
        ui.state.connection.shell = OnboardingShell::Step1Operator;
        ui.state.connection.home_status = if had_zenoh {
            "Signed out — Leave sent; choose where to connect".into()
        } else {
            "Signed out — local only; choose where to connect".into()
        };
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        ui.state.reload_connection_profiles();
        ui.mark_dash_logic_dirty();
        ui.rebuild();
        log::info!("hotswitch: Desktop performed leave_room for XR AuthLogout");
        // Full logout wins over session leave / rejoin in the same poll.
        let _ = shared.presentation.take_session_leave_requested();
        let _ = shared.presentation.take_rejoin_requested();
    } else if shared.presentation.take_session_leave_requested() {
        worlds_leave(ui, shared, zenoh, auth_job, room_bind, session);
        log::info!("hotswitch: Desktop performed worlds_leave for XR WorldsLeave");
        let _ = shared.presentation.take_rejoin_requested();
        return;
    } else if shared.presentation.take_rejoin_requested() {
        worlds_rejoin(ui, shared, zenoh, auth_job, room_bind, session);
        log::info!("hotswitch: Desktop performed worlds_rejoin for XR WorldsRejoin");
        return;
    }
    if shared.presentation.take_host_shutdown_requested() {
        super::session_flow::teardown_session_for_exit(shared, zenoh, session);
        log::info!("hotswitch: Desktop queued session Leave for XR Exit");
        shared.presentation.request_exit();
    }
}

/// XR Step1 / Login / Register / StartSession / HostRescue (Redraw only · x0123).
///
/// StartSession pulls SharedDash **form** before take (create fields). HostRescue
/// uses Desktop-local `worlds_*` eligibility; XR should have pushed chrome
/// (`server_operator`) before setting the flag. Must not run from `about_to_wait`.
pub(super) fn poll_presentation_auth_requests(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    session: &mut super::session_flow::SessionAsync,
) {
    // Pull before take: lock failure must leave the flag so the next Redraw retries.
    if shared.presentation.apply_operator_endpoints_requested() {
        if session.busy_for_new_session_op() {
            log::info!("hotswitch: defer ApplyOperatorEndpoints — session transition in flight");
        } else if !ui.force_pull_dash_form(&shared.dash) {
            log::warn!("hotswitch: defer ApplyOperatorEndpoints — dash lock failed (flag kept)");
        } else if shared
            .presentation
            .take_apply_operator_endpoints_requested()
        {
            session.invalidate();
            apply_operator_endpoints(ui, shared, zenoh, session);
            log::info!("hotswitch: Desktop applied operator endpoints for XR Step1");
        }
    }
    if shared.presentation.retry_connection_probe_requested() {
        if !ui.force_pull_dash_form(&shared.dash) {
            log::warn!("hotswitch: defer RetryConnectionProbe — dash lock failed (flag kept)");
        } else if shared.presentation.take_retry_connection_probe_requested() {
            retry_connection_probe(ui, shared);
            log::info!("hotswitch: Desktop retried connection probe for XR");
        }
    }
    if shared.presentation.start_session_requested() {
        if !ui.force_pull_dash_form(&shared.dash) {
            log::warn!("hotswitch: defer StartSession — dash lock failed (flag kept)");
        } else if shared.presentation.take_start_session_requested() {
            // Form pull covers create fields; chrome (server_operator) via prior XR push.
            let _ = ui.pull_dash_store(&shared.dash);
            start_session(ui, shared, zenoh, auth_job, session);
            log::info!("hotswitch: Desktop start_session for XR Create/Start");
        }
    }
    if shared.presentation.take_host_rescue_requested() {
        // Eligibility is Desktop-local; adopt peer chrome for server_operator if present.
        let _ = ui.pull_dash_store(&shared.dash);
        worlds_host_rescue(ui, shared, zenoh, auth_job, session);
        log::info!("hotswitch: Desktop worlds_host_rescue for XR Host Rescue");
    }
    if shared.presentation.take_auth_login_requested() {
        let handoff = shared
            .xr_auth_handoff
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        match handoff {
            Some(crate::surface::XrAuthHandoff::Login {
                identifier,
                password,
                remember,
            }) => {
                ui.state.connection.home_identifier = identifier;
                ui.state.connection.home_password = password;
                ui.state.connection.home_remember_me = remember;
                auth_login(ui, shared, auth_job, session);
                log::info!("hotswitch: Desktop auth_login for XR");
            }
            other => {
                let detail = if other.is_some() {
                    "wrong handoff kind"
                } else {
                    "missing handoff"
                };
                log::warn!("hotswitch: auth_login requested but {detail} — skipped");
                publish_xr_auth_miss(ui, shared, "Sign-in failed — retry from VR");
            }
        }
    }
    if shared.presentation.take_auth_register_requested() {
        let handoff = shared
            .xr_auth_handoff
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        match handoff {
            Some(crate::surface::XrAuthHandoff::Register {
                username,
                email,
                birthday,
                password,
                remember,
                tos_agreed,
            }) => {
                ui.state.connection.home_username = username;
                ui.state.connection.home_email = email;
                ui.state.connection.home_birthday = birthday;
                ui.state.connection.home_password = password;
                ui.state.connection.home_remember_me = remember;
                ui.state.connection.home_tos_agreed = tos_agreed;
                auth_register(ui, shared, auth_job, session);
                log::info!("hotswitch: Desktop auth_register for XR");
            }
            other => {
                let detail = if other.is_some() {
                    "wrong handoff kind"
                } else {
                    "missing handoff"
                };
                log::warn!("hotswitch: auth_register requested but {detail} — skipped");
                publish_xr_auth_miss(ui, shared, "Register failed — retry from VR");
            }
        }
    }
}

/// Clear XR "Signing in…" by pushing a failure status through SharedDashStore.
fn publish_xr_auth_miss(ui: &mut SystemUi, shared: &Arc<SharedState>, status: &str) {
    ui.state.connection.home_status = status.into();
    ui.mark_dash_form_dirty();
    ui.rebuild();
    ui.push_dash_logic(shared);
}

/// F8 is allowed only for Companion after XR READY (same gate as Dash hotswitch controls).
pub(super) fn hotswitch_manual_allowed(role: DesktopRole, xr_session_started: bool) -> bool {
    role == DesktopRole::Companion && xr_session_started
}

/// F8 manual present flip (Companion + XR READY only). Returns true when `vr_active`
/// flipped; the caller then runs its input-ownership edge.
pub(super) fn toggle_hotswitch_manual(role: DesktopRole, shared: &SharedState) -> bool {
    if !hotswitch_manual_allowed(role, shared.presentation.xr_session_started()) {
        if role == DesktopRole::Companion {
            log::info!("hotswitch: F8 ignored (XR not READY yet)");
        }
        return false;
    }
    let now_vr = shared.presentation.toggle_vr_active();
    log::info!("hotswitch: F8 → {}", if now_vr { "VR" } else { "Desktop" });
    true
}

/// Dash `HotswitchAutoChanged`: store auto into the presentation gate (SoT).
pub(super) fn apply_hotswitch_auto_changed(ui: &mut SystemUi, shared: &SharedState) {
    shared
        .presentation
        .set_hotswitch_auto(ui.state.hotswitch_auto);
    // Clearing suppress lets the user re-enable auto after a bad sensor episode.
    if ui.state.hotswitch_auto {
        shared
            .presentation
            .auto_suppressed
            .store(false, std::sync::atomic::Ordering::SeqCst);
        ui.state.hotswitch_suppressed = false;
        ui.state.refresh_hotswitch_label();
    }
    ui.rebuild();
    log::info!("hotswitch auto stored → {}", ui.state.hotswitch_auto);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f8_gate_requires_companion_and_ready() {
        assert!(!hotswitch_manual_allowed(DesktopRole::Solo, true));
        assert!(!hotswitch_manual_allowed(DesktopRole::Solo, false));
        assert!(!hotswitch_manual_allowed(DesktopRole::Companion, false));
        assert!(hotswitch_manual_allowed(DesktopRole::Companion, true));
    }
}
