//! Persistence application and background worker spawn for async boot Remember Me restore
//! (s-974 / s-1101).
//!
//! Guarantees:
//! - [`apply_boot_restore_persistence`] mutates prefs / OS vault via atomic RMW only when called
//!   after the UI thread has verified restore generation, 3-endpoint scope, auth epoch, and exit
//!   flag.
//! - [`spawn_boot_restore_worker`] runs 3-service pre-connect verification and refresh off the UI
//!   thread, and mirrors the observed `PreConnectDecision` into `SharedState::assets_operator_gate`
//!   under `(assets_gate_gen, auth_url, world_url, assets_url)` so even if the user starts a
//!   manual login mid-probe, an Assets mismatch still suppresses automatic Bearer sends.

use std::sync::Arc;

use super::{normalize_auth_url, run_boot_auto_restore_checked, BootRestoreEvaluation};
use crate::api::refresh_vault::RefreshVault;
use crate::prefs::operator::{self as prefs_op, OnboardingPrefs};

/// Apply prefs / OS vault persistence for a current, accepted [`BootRestoreEvaluation`].
///
/// Must be called **only** after the caller has verified that the restore generation,
/// endpoints, auth epoch, and exit flag are still current. Uses atomic prefs RMW and
/// deletes vault entries outside the prefs lock so concurrent edits are never clobbered.
pub fn apply_boot_restore_persistence(
    auth_url: &str,
    vault: &dyn RefreshVault,
    evaluation: &BootRestoreEvaluation,
) {
    let norm_url = normalize_auth_url(auth_url);
    match evaluation {
        BootRestoreEvaluation::Restored {
            session,
            rotated_refresh,
            expected_operator_id,
            ..
        } => {
            let _ = prefs_op::persist_remember_me_for_binding(
                auth_url,
                expected_operator_id.as_deref(),
                &session.user.username,
                rotated_refresh,
                vault,
                |_| {},
            );
        }
        BootRestoreEvaluation::Blocked {
            mismatch_halt: Some(halt),
            ..
        } => {
            log::warn!(
                "pre-connect operator_id mismatch for {auth_url}: expected={} observed={}; halting auto-restore",
                halt.expected_operator_id,
                halt.observed_operator_id
            );
            prefs_op::halt_auto_resend_on_mismatch(
                auth_url,
                &halt.expected_operator_id,
                &halt.observed_operator_id,
                Some(halt.observed_handle_domain.as_str()),
                vault,
            );
        }
        BootRestoreEvaluation::Blocked {
            mismatch_halt: None,
            ..
        }
        | BootRestoreEvaluation::Cancelled => {}
        BootRestoreEvaluation::VaultEmpty => {
            let key = prefs_op::update_prefs(|prefs| {
                let matches_binding = prefs
                    .remembered_auth_url
                    .as_deref()
                    .map(normalize_auth_url)
                    .as_deref()
                    == Some(norm_url.as_str());
                if matches_binding {
                    prefs_op::clear_remember_me_fields(prefs)
                } else {
                    None
                }
            });
            prefs_op::delete_refresh_vault_key(key, vault);
        }
        BootRestoreEvaluation::RefreshFailed(_) => {
            let key = prefs_op::update_prefs(|prefs| {
                let matches_binding = prefs
                    .remembered_auth_url
                    .as_deref()
                    .map(normalize_auth_url)
                    .as_deref()
                    == Some(norm_url.as_str());
                if matches_binding {
                    prefs.clear_session_fields()
                } else {
                    None
                }
            });
            prefs_op::delete_refresh_vault_key(key, vault);
        }
    }
}

/// Spawn the background Remember Me restore worker thread against `shared` (s-974 / s-1101).
pub fn spawn_boot_restore_worker(
    shared: &Arc<crate::scene::SharedState>,
    prefs_snapshot: OnboardingPrefs,
    auth_url: String,
    world_url: String,
    assets_url: String,
) {
    let auth_work_epoch = shared.auth_work_epoch();
    let assets_gate_gen = shared.assets_operator_gate_gen();
    let gen = shared.boot_restore.arm();
    let shared_worker = Arc::clone(shared);
    let result = std::thread::Builder::new()
        .name("boot-restore".into())
        .spawn(move || {
            let vault = crate::api::refresh_vault::OsRefreshVault;
            let shared_for_verify = Arc::clone(&shared_worker);
            let eval = run_boot_auto_restore_checked(
                &prefs_snapshot,
                &auth_url,
                &world_url,
                &assets_url,
                &vault,
                || {
                    shared_worker.boot_restore_is_current(
                        gen,
                        &auth_url,
                        &world_url,
                        &assets_url,
                        auth_work_epoch,
                    )
                },
                |a, w, s, expected| {
                    let decision = super::super::verify_pre_connect(a, w, s, expected);
                    let _ = shared_for_verify.record_assets_operator_decision(
                        assets_gate_gen,
                        a,
                        w,
                        s,
                        &decision,
                    );
                    decision
                },
                crate::api::auth::refresh,
            );
            shared_worker.boot_restore.complete(
                gen,
                auth_url,
                world_url,
                assets_url,
                assets_gate_gen,
                auth_work_epoch,
                eval,
            );
        });
    if let Err(err) = result {
        log::error!("spawn boot-restore worker failed: {err}");
        shared.boot_restore.cancel();
    }
}
