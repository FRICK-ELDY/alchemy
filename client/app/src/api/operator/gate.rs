//! Synchronous test helper wrapping the async boot Remember Me restore gate (s-966 / s-974).

use super::async_restore::{
    apply_boot_restore_persistence, run_boot_auto_restore_checked, BootRestoreEvaluation,
};
use super::{PreConnectDecision, PreConnectNotice};
use crate::api::auth::AuthSession;
use crate::api::refresh_vault::RefreshVault;
use crate::prefs::operator::{self as prefs_op, OnboardingPrefs};

/// Outcome of the synchronous test wrapper over boot Remember Me auto-restore (s-966).
#[derive(Debug)]
pub enum BootRestoreOutcome {
    Restored,
    Blocked(PreConnectNotice),
    VaultEmpty,
    RefreshFailed,
}

/// Gate boot Remember Me auto-restore synchronously (test helper over `run_boot_auto_restore_checked`).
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
    let eval = run_boot_auto_restore_checked(
        prefs,
        auth_url,
        world_url,
        vault,
        || true,
        verify_fn,
        refresh_fn,
    );
    apply_boot_restore_persistence(auth_url, vault, &eval);
    *prefs = prefs_op::load();
    match eval {
        BootRestoreEvaluation::Restored { .. } => BootRestoreOutcome::Restored,
        BootRestoreEvaluation::Blocked { notice, .. } => BootRestoreOutcome::Blocked(notice),
        BootRestoreEvaluation::VaultEmpty => BootRestoreOutcome::VaultEmpty,
        BootRestoreEvaluation::RefreshFailed(_) => BootRestoreOutcome::RefreshFailed,
        BootRestoreEvaluation::Cancelled => BootRestoreOutcome::VaultEmpty,
    }
}
