//! Desktop Terms re-consent flow (x014a).
//!
//! Guarantees: the prompt opens only when world answered `tos_reconsent_required`; the Terms
//! are fetched from auth (`GET /tos`) and consent is sent **only** after an explicit agree
//! click, for the version that was on screen. There is no automatic retry of the failed join:
//! the user presses Join again. HTTP runs on the auth worker; a result from a discarded epoch
//! (Leave / Logout) is dropped by [`super::session_flow::poll_auth_job`].
//! Non-guarantees: Room Tokens already issued are not revoked or re-checked (world gates
//! issuance only); Room Token auto-refresh failures keep their existing handling.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::api::auth::{self, TosAccept};
use crate::api::tos_gate::{self, TosInfo, TosPrompt};
use crate::scene::SharedState;
use crate::system_ui::SystemUi;

use super::job::{arm_auth_job, spawn_auth_http, AuthJobOutcome, TosAcceptOutcome};

type AuthJobSlot = Option<(u64, Receiver<AuthJobOutcome>)>;

const PROMPT_STATUS: &str = "Terms of Service updated - review and agree to continue";

fn refresh_ui(ui: &mut SystemUi) {
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

fn access_token(shared: &SharedState) -> Option<String> {
    shared.auth.lock().ok().and_then(|g| g.access_token.clone())
}

/// Open the prompt when a join / host error carries world's re-consent code.
/// Returns true if it did (the caller's generic "failed" status is replaced).
pub(super) fn note_join_error(ui: &mut SystemUi, err: &str) -> bool {
    if !tos_gate::is_reconsent_error(err) {
        return false;
    }
    if ui.state.room.tos_reconsent.is_none() {
        ui.state.room.tos_reconsent = Some(TosPrompt::pending());
        ui.state.tos_control_focus = None;
    }
    ui.state.connection.home_status = PROMPT_STATUS.into();
    ui.state.room.worlds_status = PROMPT_STATUS.into();
    true
}

/// Per-frame upkeep (called while the auth slot is idle): recover an orphaned in-flight phase,
/// then start the Terms fetch if the prompt is waiting for it.
pub(super) fn tick_idle(ui: &mut SystemUi, shared: &Arc<SharedState>, auth_job: &mut AuthJobSlot) {
    // Every sign-out route (Logout, XR sign-out, hotswitch, endpoint switch) ends up here: a
    // prompt must never survive into the next account / auth server.
    if drop_prompt_if_signed_out(ui) {
        return;
    }
    if auth_job.is_some() {
        return;
    }
    let Some(prompt) = ui.state.room.tos_reconsent.as_mut() else {
        return;
    };
    let recovered = prompt.recover_without_job();
    if prompt.needs_fetch() {
        start_info_fetch(ui, shared, auth_job);
    } else if recovered {
        refresh_ui(ui);
    }
}

/// Drops a prompt that outlived its signed-in user (any sign-out route: Logout, XR sign-out,
/// hotswitch, endpoint switch) and redraws. Returns true if it dropped one.
pub(super) fn drop_prompt_if_signed_out(ui: &mut SystemUi) -> bool {
    if prompt_orphaned(ui) {
        ui.state.room.tos_reconsent = None;
        ui.state.tos_control_focus = None;
        refresh_ui(ui);
        return true;
    }
    false
}

fn prompt_orphaned(ui: &SystemUi) -> bool {
    ui.state.connection.home_logged_in_as.is_none() && ui.state.room.tos_reconsent.is_some()
}

fn start_info_fetch(ui: &mut SystemUi, shared: &Arc<SharedState>, auth_job: &mut AuthJobSlot) {
    let Some(access) = access_token(shared) else {
        if let Some(p) = ui.state.room.tos_reconsent.as_mut() {
            p.fail("Sign in to review the Terms");
        }
        refresh_ui(ui);
        return;
    };
    if let Some(p) = ui.state.room.tos_reconsent.as_mut() {
        p.mark_loading();
    }
    refresh_ui(ui);
    let auth_url = shared.get_auth_url();
    let shared_job = Arc::clone(shared);
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let result = auth::fetch_tos_info(&auth_url, &access).map_err(|e| format!("{e:#}"));
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::TosInfo(result));
        }
    });
}

/// Reports a worker-side failure through the normal outcome channel (current epoch only).
fn send_failure(shared: &SharedState, epoch: u64, tx: &mpsc::Sender<AuthJobOutcome>, msg: &str) {
    if shared.auth_work_is_current(epoch) {
        let _ = tx.send(AuthJobOutcome::TosAccepted(Err(msg.into())));
    }
}

/// User pressed "I agree": record consent for the displayed version on the auth worker.
pub(super) fn accept(ui: &mut SystemUi, shared: &Arc<SharedState>, auth_job: &mut AuthJobSlot) {
    if auth_job.is_some() {
        if let Some(p) = ui.state.room.tos_reconsent.as_mut() {
            p.notice = "Auth busy - try again in a moment".into();
        }
        refresh_ui(ui);
        return;
    }
    let Some(prompt) = ui.state.room.tos_reconsent.as_mut() else {
        return;
    };
    // `None` unless the Terms are on screen and agreeable (ignores double clicks).
    let Some(version) = prompt.begin_accept() else {
        return;
    };
    let Some(access) = access_token(shared) else {
        prompt.accept_failed("Sign in first");
        refresh_ui(ui);
        return;
    };
    refresh_ui(ui);
    let auth_url = shared.get_auth_url();
    let shared_job = Arc::clone(shared);
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let outcome = match auth::accept_tos(&auth_url, &access, &version) {
            Ok(TosAccept::Accepted(session)) => {
                // Auth revoked the presented access token (swap, not renewal), so the new one
                // must be applied even if Leave / Rejoin bumped the epoch meanwhile. The only
                // thing that may stop it is the session being gone or replaced: Logout clears
                // the gate (never resurrect it), a background refresh swapped the access token
                // (keep that one; the next join re-asks consent, which is idempotent).
                // Clone push payload under lock, then release before IPC retry (x009f).
                let push = {
                    let Ok(mut gate) = shared_job.auth.lock() else {
                        return send_failure(&shared_job, epoch, &tx, "auth state unavailable");
                    };
                    if gate.access_token.as_deref() != Some(access.as_str()) {
                        // Session replaced (background refresh / sign-out): report instead of
                        // dropping the channel; consent is idempotent, so agreeing again is safe.
                        return send_failure(
                            &shared_job,
                            epoch,
                            &tx,
                            "session changed - press agree again",
                        );
                    }
                    gate.apply_reconsent_session(session);
                    gate.access_token
                        .clone()
                        .zip(gate.access_expires_in_remaining())
                };
                // A supervised host keeps the previous JWT (old tos_version) otherwise.
                if let Some((tok, exp)) = push {
                    shared_job
                        .host_supervisor
                        .push_access_token_retry(&tok, exp);
                }
                // Unlike login / register there is **no rollback** here: the gate already held a
                // valid session for this user (access + refresh) before the swap. A stale epoch
                // only drops the UI outcome below (the new token stays applied).
                Ok(TosAcceptOutcome::Accepted)
            }
            Ok(TosAccept::Stale(info)) => Ok(TosAcceptOutcome::Stale(info)),
            Err(err) => Err(format!("{err:#}")),
        };
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::TosAccepted(outcome));
        }
    });
}

pub(super) fn apply_info(ui: &mut SystemUi, result: Result<TosInfo, String>) {
    if let Some(p) = ui.state.room.tos_reconsent.as_mut() {
        match result {
            Ok(info) => p.show_info(info, "Review the updated Terms, then agree to continue"),
            Err(err) => {
                log::warn!("tos info failed: {err}");
                p.fail(format!("Could not load the Terms: {err}"));
            }
        }
    }
    refresh_ui(ui);
}

pub(super) fn apply_accepted(ui: &mut SystemUi, result: Result<TosAcceptOutcome, String>) {
    match result {
        Ok(TosAcceptOutcome::Accepted) => {
            // No prompt = it was dropped (sign-out / endpoint switch): stay silent.
            if ui.state.room.tos_reconsent.take().is_some() {
                ui.state.tos_control_focus = None;
                let status = "Terms accepted - join the room again";
                ui.state.connection.home_status = status.into();
                ui.state.room.worlds_status = status.into();
            }
            log::info!("tos re-consent recorded");
        }
        Ok(TosAcceptOutcome::Stale(info)) => {
            // Consent was NOT recorded: show the newer version and ask again explicitly.
            if let Some(p) = ui.state.room.tos_reconsent.as_mut() {
                let notice = format!(
                    "Terms changed again (version {}) - review and agree again",
                    info.tos_version
                );
                p.show_info(info, notice);
            }
        }
        Err(err) => {
            log::warn!("tos accept failed: {err}");
            if let Some(p) = ui.state.room.tos_reconsent.as_mut() {
                p.accept_failed(format!("Could not record consent: {err}"));
            }
        }
    }
    refresh_ui(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_join_error_opens_prompt_only_for_reconsent() {
        let mut ui = SystemUi::new();
        assert!(!note_join_error(&mut ui, "room access denied (sub_denied)"));
        assert!(ui.state.room.tos_reconsent.is_none());

        assert!(note_join_error(
            &mut ui,
            "tos_reconsent_required (403): agree to the updated Terms"
        ));
        assert!(ui
            .state
            .room
            .tos_reconsent
            .as_ref()
            .is_some_and(|p| p.needs_fetch()));
        assert!(ui.state.connection.home_status.contains("Terms of Service"));
    }

    #[test]
    fn stale_accept_reshows_new_terms_and_never_closes_the_prompt() {
        let mut ui = SystemUi::new();
        note_join_error(&mut ui, "tos_reconsent_required");
        apply_info(
            &mut ui,
            Ok(TosInfo {
                tos_version: "A".into(),
                tos_url: "https://x/A".into(),
            }),
        );
        let sent = ui
            .state
            .room
            .tos_reconsent
            .as_mut()
            .and_then(TosPrompt::begin_accept);
        assert_eq!(sent.as_deref(), Some("A"));

        apply_accepted(
            &mut ui,
            Ok(TosAcceptOutcome::Stale(TosInfo {
                tos_version: "B".into(),
                tos_url: "https://x/B".into(),
            })),
        );
        let p = ui
            .state
            .room
            .tos_reconsent
            .as_ref()
            .expect("prompt stays open");
        assert!(p.can_accept());
        assert_eq!(p.info.as_ref().map(|i| i.tos_version.as_str()), Some("B"));
    }

    #[test]
    fn accepted_closes_prompt_and_failure_keeps_it_agreeable() {
        let mut ui = SystemUi::new();
        note_join_error(&mut ui, "tos_reconsent_required");
        apply_info(
            &mut ui,
            Ok(TosInfo {
                tos_version: "A".into(),
                tos_url: "https://x/A".into(),
            }),
        );
        let _ = ui
            .state
            .room
            .tos_reconsent
            .as_mut()
            .and_then(TosPrompt::begin_accept);
        apply_accepted(&mut ui, Err("HTTP 500".into()));
        assert!(ui
            .state
            .room
            .tos_reconsent
            .as_ref()
            .is_some_and(|p| p.can_accept()));

        apply_accepted(&mut ui, Ok(TosAcceptOutcome::Accepted));
        assert!(ui.state.room.tos_reconsent.is_none());
        assert!(ui
            .state
            .connection
            .home_status
            .contains("join the room again"));
    }

    #[test]
    fn prompt_is_dropped_once_signed_out() {
        let mut ui = SystemUi::new();
        note_join_error(&mut ui, "tos_reconsent_required");

        ui.state.connection.home_logged_in_as = Some("alice".into());
        assert!(
            !drop_prompt_if_signed_out(&mut ui),
            "signed-in user keeps it"
        );
        assert!(ui.state.room.tos_reconsent.is_some());

        ui.state.connection.home_logged_in_as = None;
        assert!(drop_prompt_if_signed_out(&mut ui));
        assert!(ui.state.room.tos_reconsent.is_none());
        assert!(!drop_prompt_if_signed_out(&mut ui), "nothing left to drop");
    }

    #[test]
    fn info_failure_is_not_agreeable() {
        let mut ui = SystemUi::new();
        note_join_error(&mut ui, "tos_reconsent_required");
        apply_info(&mut ui, Err("network".into()));
        assert!(ui
            .state
            .room
            .tos_reconsent
            .as_ref()
            .is_some_and(|p| !p.can_accept()));
    }
}
