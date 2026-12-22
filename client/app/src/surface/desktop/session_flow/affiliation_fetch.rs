//! Non-blocking `GET /api/v1/auth/me` fetch with epoch and `user_id` guards (s-964).
//!
//! Guarantees:
//! - Queries only the `auth_url` used for the current signed-in session.
//! - Applies results to `ui.state.connection.home_affiliation` only when both
//!   `auth_work_epoch` and the signed-in `user_id` match the request.
//! - Clears affiliation immediately on sign-out / operator switch so stale responses
//!   never restore a previous operator's display.
//! - Falls back to `AffiliationState::Unconfirmed { endpoint }` on fetch failure or
//!   missing `operator` field (legacy/unconfigured server).
//!
//! Non-guarantees:
//! - Pre-connect operator verification before sending credentials (s-966).
//! - Persistent `operator_id` binding in `OnboardingPrefs` / `RefreshVault` (s-965).

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::api::auth::{self, AffiliationState, MeAffiliation};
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
        ui.state.connection.home_affiliation = next_state;
        ui.mark_dash_logic_dirty();
        ui.rebuild();
    }
}
