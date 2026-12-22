//! Credential-send gate for boot Remember Me auto-restore (s-966).

use super::{PreConnectDecision, PreConnectMismatch, PreConnectNotice};
use crate::api::auth::AuthSession;
use crate::api::refresh_vault::RefreshVault;
use crate::prefs::operator::{self as prefs_op, OnboardingPrefs};

/// Outcome of the boot Remember Me auto-restore gate (s-966).
#[derive(Debug)]
pub enum BootRestoreOutcome {
    Restored(AuthSession),
    Blocked(PreConnectNotice),
    VaultEmpty,
    RefreshFailed(anyhow::Error),
}

/// Gate boot Remember Me auto-restore with pre-connect Auth + World verification (s-966).
///
/// Guarantees:
/// - Never calls `refresh_fn` unless `verify_fn` returns [`PreConnectDecision::Verified`].
/// - Never deletes saved credentials (`RefreshVault` / `OnboardingPrefs`) on
///   [`PreConnectDecision::Failure`] or [`PreConnectDecision::Unconfirmed`].
/// - On [`PreConnectMismatch::SavedOperatorDisagree`], invokes
///   [`prefs_op::halt_auto_resend_on_mismatch`] to halt auto-resend (clearing the saved
///   refresh secret for that binding and recording the mismatch).
pub fn gate_boot_auto_restore<V, R>(
    prefs: &mut OnboardingPrefs,
    auth_url: &str,
    world_url: &str,
    vault: &dyn RefreshVault,
    verify_fn: V,
    refresh_fn: R,
) -> BootRestoreOutcome
where
    V: FnOnce(&str, &str, Option<&str>) -> PreConnectDecision,
    R: FnOnce(&str, &str) -> anyhow::Result<AuthSession>,
{
    let expected_op = prefs
        .expected_operator_id_for_auth_url(auth_url)
        .map(str::to_string);
    let decision = verify_fn(auth_url, world_url, expected_op.as_deref());
    if !decision.is_verified() {
        if let PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
            expected_operator_id,
            observed_operator_id,
            observed_handle_domain,
            ..
        }) = &decision
        {
            log::warn!(
                "pre-connect operator_id mismatch for {auth_url}: expected={expected_operator_id} observed={observed_operator_id}; halting auto-restore"
            );
            prefs_op::halt_auto_resend_on_mismatch(
                auth_url,
                expected_operator_id,
                observed_operator_id,
                Some(observed_handle_domain.as_str()),
                vault,
            );
        }
        if let Some(notice) = decision.notice(auth_url) {
            return BootRestoreOutcome::Blocked(notice);
        }
    }
    match prefs_op::load_refresh_secret(prefs, vault) {
        Some(rt) => match refresh_fn(auth_url, &rt) {
            Ok(session) => {
                let username = session.user.username.clone();
                let rotated = session.refresh_token.clone().unwrap_or_else(|| rt.clone());
                let _ = prefs_op::persist_remember_me_for_binding(
                    auth_url,
                    expected_op.as_deref(),
                    &username,
                    &rotated,
                    vault,
                    |_| {},
                );
                BootRestoreOutcome::Restored(session)
            }
            Err(err) => {
                prefs.clear_session_with_vault(vault);
                prefs_op::save(prefs);
                BootRestoreOutcome::RefreshFailed(err)
            }
        },
        None => {
            prefs_op::scrub_missing_refresh_secret(prefs, vault);
            prefs_op::save(prefs);
            BootRestoreOutcome::VaultEmpty
        }
    }
}
