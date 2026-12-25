//! Desktop UI polling and fenced commit for async boot Remember Me restore (s-974).
//!
//! Guarantees:
//! - Applies a completed boot restore **only** when `(generation, auth_url, world_url,
//!   assets_url, auth_work_epoch)` still match current state, exit is not requested, and the user has
//!   not already signed in or started a manual auth job.
//! - Rejects late / cancelled results with zero UI transition, zero `AuthGate` mutation,
//!   and zero prefs/vault persistence side effects.
//! - Keeps manual forms, connection switching, and the local garden responsive while
//!   `Checking sign-in...` is displayed.
//!
//! Non-guarantees:
//! - Automatic room join after restore (always lands on `MainHub`).
//! - Running blocking HTTP I/O on the UI thread (HTTP runs in `api::operator::async_restore`).

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use crate::api::operator::{apply_boot_restore_persistence, BootRestoreEvaluation};
use crate::api::refresh_vault::{OsRefreshVault, RefreshVault};
use crate::scene::SharedState;
use crate::system_ui::{MainHubTab, OnboardingShell, SystemUi};

#[cfg(not(test))]
use super::affiliation_fetch::start_affiliation_fetch;
use super::affiliation_fetch::AffiliationJob;
use super::auth_actions::sync_viewer_age_tier;
#[cfg(not(test))]
use super::worlds_catalog::start_worlds_catalog_refresh;
use crate::surface::desktop::job::AuthJobOutcome;

#[cfg(test)]
mod handoff_tests;
#[cfg(test)]
mod tests;

/// ASCII status shown while async boot Remember Me restore is active (Tier1 MSDF safe).
pub(in crate::surface::desktop) use crate::api::operator::CHECKING_SIGN_IN_STATUS;

/// Cancel an in-flight or queued-but-unconsumed boot Remember Me restore when the user
/// starts manual input or navigation.
pub(in crate::surface::desktop) fn cancel_boot_restore_for_manual_action(
    ui: &mut SystemUi,
    shared: &SharedState,
) {
    if !shared.boot_restore_active() {
        return;
    }
    shared.cancel_boot_restore();
    ui.state.connection.connection_status.cancel_in_flight();
    if ui.state.connection.home_status == CHECKING_SIGN_IN_STATUS {
        ui.state.connection.home_status =
            if ui.state.connection.shell == OnboardingShell::Step1Operator {
                "Choose where to connect".into()
            } else {
                "Sign in to continue".into()
            };
        ui.mark_dash_logic_dirty();
        ui.rebuild();
    }
}

/// Poll and commit the async boot Remember Me restore outcome on the UI thread.
///
/// `on_before_home_transition` runs immediately before switching `shell` to `MainHub` on a
/// successful restore so any held garden crystal drag is released before Home becomes active (s-984).
pub(in crate::surface::desktop) fn poll_boot_restore(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    affiliation_job: &mut Option<AffiliationJob>,
    on_before_home_transition: impl FnOnce(),
) {
    poll_boot_restore_with_vault_and_handoff(
        ui,
        shared,
        auth_job,
        affiliation_job,
        &OsRefreshVault,
        on_before_home_transition,
    );
}

#[cfg(test)]
pub(in crate::surface::desktop) fn poll_boot_restore_with_vault(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    affiliation_job: &mut Option<AffiliationJob>,
    vault: &dyn RefreshVault,
) {
    poll_boot_restore_with_vault_and_handoff(ui, shared, auth_job, affiliation_job, vault, || {});
}

pub(in crate::surface::desktop) fn poll_boot_restore_with_vault_and_handoff(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    affiliation_job: &mut Option<AffiliationJob>,
    vault: &dyn RefreshVault,
    on_before_home_transition: impl FnOnce(),
) {
    let Some(completed) = shared.take_boot_restore_if_current() else {
        return;
    };
    let restore_auth_url = completed.auth_url;
    let restore_world_url = completed.world_url;
    let restore_assets_url = completed.assets_url;
    let assets_gate_gen = completed.assets_gate_gen;
    let evaluation = completed.evaluation;
    if ui.state.connection.home_logged_in_as.is_some() || auth_job.is_some() {
        // User already signed in or started manual auth — drop with zero side effects.
        return;
    }
    match &evaluation {
        BootRestoreEvaluation::Cancelled => return,
        BootRestoreEvaluation::Restored { .. }
        | BootRestoreEvaluation::Blocked { .. }
        | BootRestoreEvaluation::VaultEmpty
        | BootRestoreEvaluation::RefreshFailed(_) => {
            apply_boot_restore_persistence(&restore_auth_url, vault, &evaluation);
        }
    }
    match evaluation {
        BootRestoreEvaluation::Restored {
            session, decision, ..
        } => {
            let _ = shared.record_assets_operator_decision(
                assets_gate_gen,
                &restore_auth_url,
                &restore_world_url,
                &restore_assets_url,
                &decision,
            );
            let username = session.user.username.clone();
            let push = {
                let Ok(mut gate) = shared.auth.lock() else {
                    return;
                };
                gate.apply_auth_session(session);
                gate.access_token
                    .clone()
                    .zip(gate.access_expires_in_remaining())
            };
            if let Some((tok, exp)) = push {
                shared.host_supervisor.push_access_token_retry(&tok, exp);
            }
            ui.state.room.tos_reconsent = None;
            ui.state.connection.home_logged_in_as = Some(username);
            ui.state.connection.connection_status.clear();
            sync_viewer_age_tier(ui, shared);
            ui.state.connection.home_password.clear();
            ui.state.connection.home_password_confirm.clear();
            ui.state.room.home_create_open = false;
            ui.state.clear_home_field_error();
            ui.state.clear_gateway_prefs_modal();
            // Release any held onboarding garden crystal grab BEFORE transitioning to Home (s-984).
            on_before_home_transition();
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = MainHubTab::Participation;
            ui.state.connection.home_status = "Signed in - join a public session".into();
            ui.mark_dash_logic_dirty();
            ui.rebuild();
            log::info!("onboarding: async remember-me restore succeeded (no auto-join)");
            #[cfg(not(test))]
            {
                start_affiliation_fetch(ui, shared, affiliation_job);
                start_worlds_catalog_refresh(ui, shared, auth_job);
            }
            #[cfg(test)]
            let _ = (affiliation_job, auth_job);
        }
        BootRestoreEvaluation::Blocked {
            decision, notice, ..
        } => {
            let _ = shared.record_assets_operator_decision(
                assets_gate_gen,
                &restore_auth_url,
                &restore_world_url,
                &restore_assets_url,
                &decision,
            );
            log::info!(
                "onboarding: async pre-connect verification blocked auto-restore ({:?}): {}",
                notice.category,
                notice.status_line
            );
            ui.state.connection.connection_status.apply_notice(
                &restore_auth_url,
                &restore_world_url,
                &restore_assets_url,
                &notice,
            );
            if let Some(aff) = notice.affiliation_override {
                let is_mismatch = matches!(
                    aff,
                    crate::api::auth::AffiliationState::OperatorMismatch { .. }
                );
                ui.state.connection.home_affiliation = aff;
                if is_mismatch {
                    ui.state.clear_gateway_prefs_modal();
                    ui.state.connection.shell = OnboardingShell::Step1Operator;
                    ui.state.connection.home_focus = None;
                    ui.state.connection.custom_host_focus = false;
                    ui.state.connection.custom_endpoint_focus = None;
                    ui.state.connection.field_select_all = false;
                    ui.state.reload_connection_profiles();
                }
            }
            ui.state.connection.home_status = notice.status_line;
            ui.mark_dash_logic_dirty();
            ui.rebuild();
        }
        BootRestoreEvaluation::VaultEmpty => {
            log::info!("onboarding: async remember-me key present but vault empty — scrubbed");
            ui.state.connection.connection_status.cancel_in_flight();
            restore_idle_status(ui);
        }
        BootRestoreEvaluation::RefreshFailed(err) => {
            log::info!("onboarding: async refresh restore failed ({err:#}) — UI login");
            ui.state.connection.connection_status.cancel_in_flight();
            restore_idle_status(ui);
        }
        BootRestoreEvaluation::Cancelled => {}
    }
}

fn restore_idle_status(ui: &mut SystemUi) {
    if ui.state.connection.home_status == CHECKING_SIGN_IN_STATUS {
        ui.state.connection.home_status =
            if ui.state.connection.shell == OnboardingShell::Step1Operator {
                "Choose where to connect".into()
            } else {
                "Sign in to continue".into()
            };
    }
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}
