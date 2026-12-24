//! Non-blocking `GET /api/v1/auth/me` fetch with epoch, `user_id`, and `operator_id` guards (s-964 / s-965).
//!
//! Guarantees:
//! - Queries only the `auth_url` used for the current signed-in session.
//! - Applies results to `ui.state.connection.home_affiliation` only when both
//!   `auth_work_epoch` and the signed-in `user_id` match the request.
//! - Reconciles the observed `operator_id` against saved prefs for `auth_url` (s-965):
//!   first observation binds `(auth_url, operator_id)` and upgrades any active Remember Me
//!   vault key; mismatch halts automatic credential resend (clears `refresh_token`,
//!   `access_deadline`, Remember Me, and OS vault entry), clears old-operator RAM state,
//!   and surfaces an explicit confirm/reset prompt without re-linking old data.
//! - Applies operator-scoped persistent voice blocks (`(operator_id, user_id)`) only
//!   after `/me` confirms a matching `operator_id`.
//! - Clears affiliation immediately on sign-out / operator switch so stale responses
//!   never restore a previous operator's display.
//! - Falls back to `AffiliationState::Unconfirmed { endpoint }` on fetch failure or
//!   missing `operator` field (legacy/unconfigured server).
//!
//! Non-guarantees:
//! - Pre-connect operator verification before sending credentials (handled in `crate::api::operator`, s-966).

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::api::auth::{self, AffiliationState, MeAffiliation};
use crate::api::refresh_vault::{OsRefreshVault, RefreshVault};
use crate::prefs::operator::{self, OperatorBindingCheck};
use crate::scene::SharedState;
use crate::surface::desktop::job::spawn_auth_http;
use crate::system_ui::SystemUi;

/// In-flight `GET /api/v1/auth/me` job bound to a specific auth epoch and `user_id`.
pub(in crate::surface::desktop) struct AffiliationJob {
    pub(crate) epoch: u64,
    pub(crate) expected_user_id: String,
    pub(crate) auth_url: String,
    pub(crate) rx: Receiver<Result<MeAffiliation, ()>>,
}

/// Immediately clear any visible affiliation and drop any in-flight `/me` job.
pub(in crate::surface::desktop) fn clear_affiliation(
    ui: &mut SystemUi,
    job: &mut Option<AffiliationJob>,
) {
    *job = None;
    ui.state.connection.home_affiliation = AffiliationState::Pending;
}

/// Start an asynchronous `GET /api/v1/auth/me` fetch for the currently signed-in session.
pub(in crate::surface::desktop) fn start_affiliation_fetch(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    job: &mut Option<AffiliationJob>,
) {
    clear_affiliation(ui, job);
    let (access_token, user_id) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.access_token.clone(), g.user_id.clone()))
        .unwrap_or((None, None));
    let (Some(access_token), Some(expected_user_id)) = (access_token, user_id) else {
        return;
    };
    if access_token.is_empty() || expected_user_id.trim().is_empty() {
        return;
    }
    let epoch = shared.auth_work_epoch();
    let auth_url = shared.get_auth_url();
    let fetch_url = auth_url.clone();
    let shared_job = Arc::clone(shared);
    let (tx, rx) = mpsc::channel();
    *job = Some(AffiliationJob {
        epoch,
        expected_user_id,
        auth_url,
        rx,
    });
    spawn_auth_http(move || {
        if !shared_job.auth_work_is_current(epoch) {
            return;
        }
        let outcome = match auth::fetch_me(&fetch_url, &access_token) {
            Ok(me) => Ok(me),
            Err(err) => {
                // Log only the error summary, never any response body or email.
                log::warn!("auth /me fetch failed for {fetch_url}: {err}");
                Err(())
            }
        };
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(outcome);
        }
    });
}

/// Apply a guarded [`AffiliationState`] result with s-965 `operator_id` reconciliation.
///
/// Accepts a [`RefreshVault`] trait object so unit tests can inject `MemoryRefreshVault`.
pub(in crate::surface::desktop) fn apply_affiliation_with_isolation(
    ui: &mut SystemUi,
    shared: &SharedState,
    auth_url: &str,
    next_state: AffiliationState,
    vault: &dyn RefreshVault,
) {
    match next_state {
        AffiliationState::Confirmed(member) => {
            let op_id = member.operator.operator_id.clone();
            let handle_domain = member.operator.handle_domain.clone();
            let check = operator::update_prefs(|prefs| {
                prefs.reconcile_observed_operator(auth_url, &op_id, &handle_domain)
            });
            match check {
                OperatorBindingCheck::BoundFirstTime | OperatorBindingCheck::Matched => {
                    let _ = operator::rebind_remember_me_operator(
                        auth_url,
                        &op_id,
                        &member.username,
                        vault,
                    );
                    shared
                        .voice
                        .apply_persisted_blocks_for_member(&op_id, member.member_id.user_id());
                    ui.state.connection.home_affiliation = AffiliationState::Confirmed(member);
                    super::resume::refresh_home_resume_room(ui, shared);
                    ui.state.clamp_worlds_catalog_scroll();
                    crate::surface::desktop::support::publish_worlds_mirror_from_ui(ui, shared);
                    ui.state.reload_connection_profiles();
                }
                OperatorBindingCheck::Mismatch {
                    expected_operator_id,
                    observed_operator_id,
                } => {
                    log::warn!(
                        "operator_id mismatch detected for {auth_url}: expected={expected_operator_id} observed={observed_operator_id}; halting auto-resend"
                    );
                    // Bump epoch and clear the active auth session first so in-flight catalog /
                    // token refresh / friend-check jobs cannot repopulate state or keep sending
                    // credentials to the mismatched endpoint (s-965).
                    shared.bump_auth_work_epoch();
                    if let Ok(mut gate) = shared.auth.lock() {
                        gate.clear_session();
                    }
                    operator::halt_auto_resend_on_mismatch(
                        auth_url,
                        &expected_operator_id,
                        &observed_operator_id,
                        Some(&handle_domain),
                        vault,
                    );
                    shared.assets_operator_gate.block_persisted_mismatch(
                        auth_url,
                        &shared.get_world_url(),
                        &shared.get_assets_url(),
                        &expected_operator_id,
                        &observed_operator_id,
                    );
                    super::auth_actions::clear_operator_runtime_caches(ui, shared);
                    ui.state.connection.home_affiliation = AffiliationState::OperatorMismatch {
                        endpoint: auth_url.to_string(),
                        expected_operator_id,
                        observed_operator_id,
                        observed_display_name: member.operator.display_name,
                        observed_handle_domain: handle_domain,
                    };
                    ui.state.connection.home_status =
                        "Operator ID mismatch detected - auto-resend halted (confirm & reset)"
                            .into();
                    ui.state.reload_connection_profiles();
                }
            }
        }
        other => {
            ui.state.connection.home_affiliation = other;
            ui.state.room.home_resume_room = None;
            ui.state.clamp_worlds_catalog_scroll();
            crate::surface::desktop::support::publish_worlds_mirror_from_ui(ui, shared);
        }
    }
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

/// Non-blocking poll of the in-flight `/me` job. Safe to call every frame.
pub(in crate::surface::desktop) fn poll_affiliation_job(
    ui: &mut SystemUi,
    shared: &SharedState,
    job: &mut Option<AffiliationJob>,
) {
    let Some(active) = job.as_ref() else {
        return;
    };
    if !shared.auth_work_is_current(active.epoch) {
        *job = None;
        return;
    }
    let outcome = match active.rx.try_recv() {
        Ok(res) => res,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err(()),
    };
    let Some(done) = job.take() else {
        return;
    };
    let current_epoch = shared.auth_work_epoch();
    let current_user_id = shared.auth.lock().ok().and_then(|g| g.user_id.clone());
    if let Some(next_state) = auth::resolve_affiliation_outcome(
        done.epoch,
        current_epoch,
        &done.expected_user_id,
        current_user_id.as_deref(),
        &done.auth_url,
        outcome,
    ) {
        apply_affiliation_with_isolation(ui, shared, &done.auth_url, next_state, &OsRefreshVault);
    }
}
