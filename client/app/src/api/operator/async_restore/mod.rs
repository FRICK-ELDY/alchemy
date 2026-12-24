//! Asynchronous boot Remember Me restore gate with generation and endpoint fencing (s-974).
//!
//! Guarantees:
//! - Runs pre-connect `GET /api/v1/operator` verification (s-966) and `auth::refresh` off the
//!   UI thread so interactive boot stays responsive even when Auth/World stall.
//! - Keeps worker evaluation strictly read-only with respect to `AuthGate`, `OnboardingPrefs`,
//!   and `RefreshVault`; all state and persistence commits happen only after fencing succeeds.
//! - Rejects any late result whose `(generation, auth_url, world_url, assets_url, auth_work_epoch)`
//!   no longer matches the current client state or after exit is requested (zero UI transition,
//!   zero `AuthGate` mutation, zero prefs/vault side effects).
//! - Coordinates `generation`, `in_flight`, and `pending` under a single mutex so late worker
//!   completion cannot clobber a newer generation or race past manual cancellation.
//!
//! Non-guarantees:
//! - Automatic room join at boot.
//! - Changing CI / silent boot (`AUTH_USER` / `ALCHEMY_AUTH_TOKEN`) synchronous failure contracts.

use std::sync::Mutex;

use super::{PreConnectCategory, PreConnectDecision, PreConnectMismatch, PreConnectNotice};
use crate::api::auth::AuthSession;
use crate::api::refresh_vault::{normalize_auth_url, RefreshVault};
use crate::prefs::operator::{self as prefs_op, OnboardingPrefs};

#[cfg(test)]
mod tests;
mod worker;

pub use worker::{apply_boot_restore_persistence, spawn_boot_restore_worker};

/// ASCII status shown while async boot Remember Me restore is active (Tier1 MSDF safe).
/// Ends with `...` so sticky asset status overlays do not clobber it mid-flight.
pub const CHECKING_SIGN_IN_STATUS: &str = "Checking sign-in...";

/// Mismatch evidence captured by the background restore worker when `SavedOperatorDisagree` fires.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootRestoreMismatchHalt {
    pub expected_operator_id: String,
    pub observed_operator_id: String,
    pub observed_handle_domain: String,
}

/// Side-effect-free evaluation produced by the boot Remember Me restore worker (s-974 / s-1101).
#[derive(Debug)]
pub enum BootRestoreEvaluation {
    /// Pre-connect verification and refresh succeeded; ready to commit if still current.
    Restored {
        session: AuthSession,
        rotated_refresh: String,
        expected_operator_id: Option<String>,
        decision: PreConnectDecision,
    },
    /// Pre-connect verification did not verify (`Mismatch` / `Unconfirmed` / `Failure`).
    Blocked {
        decision: PreConnectDecision,
        notice: PreConnectNotice,
        mismatch_halt: Option<BootRestoreMismatchHalt>,
    },
    /// Pre-connect verified, but the vault secret for the remembered key was missing.
    VaultEmpty,
    /// Pre-connect verified, but `auth::refresh` failed.
    RefreshFailed(anyhow::Error),
    /// Worker observed invalidation before or during execution; no commit needed.
    Cancelled,
}

/// Fenced completed boot restore payload ready for UI-thread commit (s-974 / s-1101).
#[derive(Debug)]
pub struct CompletedBootRestore {
    pub auth_url: String,
    pub world_url: String,
    pub assets_url: String,
    pub assets_gate_gen: u64,
    pub evaluation: BootRestoreEvaluation,
}

#[derive(Debug)]
struct PendingBootRestore {
    generation: u64,
    auth_url: String,
    world_url: String,
    assets_url: String,
    assets_gate_gen: u64,
    auth_work_epoch: u64,
    evaluation: BootRestoreEvaluation,
}

#[derive(Debug, Default)]
struct BootRestoreGateInner {
    generation: u64,
    in_flight: bool,
    pending: Option<PendingBootRestore>,
}

/// Thread-safe generation + endpoint fence for the boot Remember Me async restore worker (s-974).
#[derive(Debug)]
pub struct BootRestoreGate {
    inner: Mutex<BootRestoreGateInner>,
}

impl Default for BootRestoreGate {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_endpoint(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        normalize_auth_url(trimmed)
    }
}

struct CurrentFence<'a> {
    auth_url: &'a str,
    world_url: &'a str,
    assets_url: &'a str,
    auth_work_epoch: u64,
    exiting: bool,
}

#[allow(clippy::too_many_arguments)]
fn matches_fence(
    active_gen: u64,
    gen: u64,
    auth_url: &str,
    world_url: &str,
    assets_url: &str,
    auth_work_epoch: u64,
    current: &CurrentFence<'_>,
) -> bool {
    if current.exiting || active_gen != gen || auth_work_epoch != current.auth_work_epoch {
        return false;
    }
    normalize_endpoint(auth_url) == normalize_endpoint(current.auth_url)
        && normalize_endpoint(world_url) == normalize_endpoint(current.world_url)
        && normalize_endpoint(assets_url) == normalize_endpoint(current.assets_url)
}

impl BootRestoreGate {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(BootRestoreGateInner::default()),
        }
    }

    /// Arm a new boot restore generation and mark it in flight.
    pub fn arm(&self) -> u64 {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.in_flight = true;
        guard.pending = None;
        guard.generation
    }

    /// True while a boot restore worker is still running for the active generation.
    #[cfg(test)]
    pub fn is_in_flight(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_flight
    }

    /// True while a boot restore is either running in the background or has an unconsumed
    /// completed evaluation queued for the UI thread.
    pub fn is_active(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_flight || guard.pending.is_some()
    }

    /// Invalidate any in-flight worker and discard any unconsumed result.
    pub fn cancel(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.in_flight = false;
        guard.pending = None;
    }

    /// Check whether `(gen, auth_url, world_url, assets_url, auth_work_epoch)` still match current state.
    #[allow(clippy::too_many_arguments)]
    pub fn is_current(
        &self,
        gen: u64,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        current_auth_url: &str,
        current_world_url: &str,
        current_assets_url: &str,
        auth_work_epoch: u64,
        current_auth_work_epoch: u64,
        exiting: bool,
    ) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let current = CurrentFence {
            auth_url: current_auth_url,
            world_url: current_world_url,
            assets_url: current_assets_url,
            auth_work_epoch: current_auth_work_epoch,
            exiting,
        };
        matches_fence(
            guard.generation,
            gen,
            auth_url,
            world_url,
            assets_url,
            auth_work_epoch,
            &current,
        )
    }

    /// Store a worker evaluation only if `gen` is still current; stale results are dropped.
    #[allow(clippy::too_many_arguments)]
    pub fn complete(
        &self,
        gen: u64,
        auth_url: String,
        world_url: String,
        assets_url: String,
        assets_gate_gen: u64,
        auth_work_epoch: u64,
        evaluation: BootRestoreEvaluation,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.generation != gen {
            return;
        }
        guard.in_flight = false;
        if matches!(evaluation, BootRestoreEvaluation::Cancelled) {
            guard.pending = None;
            return;
        }
        guard.pending = Some(PendingBootRestore {
            generation: gen,
            auth_url,
            world_url,
            assets_url,
            assets_gate_gen,
            auth_work_epoch,
            evaluation,
        });
    }

    /// Take the pending evaluation only when its generation, endpoints, epoch, and exit state
    /// are all still current. Stale entries are dropped and return `None`.
    pub fn take_if_current(
        &self,
        current_auth_url: &str,
        current_world_url: &str,
        current_assets_url: &str,
        current_auth_work_epoch: u64,
        exiting: bool,
    ) -> Option<CompletedBootRestore> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pending = guard.pending.take()?;
        let current = CurrentFence {
            auth_url: current_auth_url,
            world_url: current_world_url,
            assets_url: current_assets_url,
            auth_work_epoch: current_auth_work_epoch,
            exiting,
        };
        if !matches_fence(
            guard.generation,
            pending.generation,
            &pending.auth_url,
            &pending.world_url,
            &pending.assets_url,
            pending.auth_work_epoch,
            &current,
        ) {
            return None;
        }
        Some(CompletedBootRestore {
            auth_url: pending.auth_url,
            world_url: pending.world_url,
            assets_url: pending.assets_url,
            assets_gate_gen: pending.assets_gate_gen,
            evaluation: pending.evaluation,
        })
    }
}

/// Evaluate boot Remember Me auto-restore without performing any prefs/vault write side effects.
///
/// `is_current` is checked before and after each blocking/network step so cancelled restores
/// stop early and never invoke `refresh_fn` after invalidation.
#[allow(clippy::too_many_arguments)]
pub fn run_boot_auto_restore_checked<F, V, R>(
    prefs_snapshot: &OnboardingPrefs,
    auth_url: &str,
    world_url: &str,
    assets_url: &str,
    vault: &dyn RefreshVault,
    is_current: F,
    verify_fn: V,
    refresh_fn: R,
) -> BootRestoreEvaluation
where
    F: Fn() -> bool,
    V: FnOnce(&str, &str, &str, Option<&str>) -> PreConnectDecision,
    R: FnOnce(&str, &str) -> anyhow::Result<AuthSession>,
{
    if !is_current() {
        return BootRestoreEvaluation::Cancelled;
    }
    let expected_op = prefs_snapshot
        .expected_operator_id_for_auth_url(auth_url)
        .map(str::to_string);
    let decision = verify_fn(auth_url, world_url, assets_url, expected_op.as_deref());
    if !is_current() {
        return BootRestoreEvaluation::Cancelled;
    }
    match &decision {
        PreConnectDecision::Verified { .. } => {}
        PreConnectDecision::Mismatch(_)
        | PreConnectDecision::Unconfirmed(_)
        | PreConnectDecision::Failure(_) => {
            let mismatch_halt = match &decision {
                PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
                    expected_operator_id,
                    observed_operator_id,
                    observed_handle_domain,
                    ..
                }) => Some(BootRestoreMismatchHalt {
                    expected_operator_id: expected_operator_id.clone(),
                    observed_operator_id: observed_operator_id.clone(),
                    observed_handle_domain: observed_handle_domain.clone(),
                }),
                _ => None,
            };
            let notice = decision
                .notice(auth_url)
                .unwrap_or_else(|| PreConnectNotice {
                    category: PreConnectCategory::Failure,
                    status_line: "Operator verification blocked auto-restore - sign in manually"
                        .into(),
                    affiliation_override: None,
                });
            return BootRestoreEvaluation::Blocked {
                decision,
                notice,
                mismatch_halt,
            };
        }
    }
    let secret = prefs_op::load_refresh_secret(prefs_snapshot, vault);
    if !is_current() {
        return BootRestoreEvaluation::Cancelled;
    }
    match secret {
        Some(rt) => match refresh_fn(auth_url, &rt) {
            Ok(session) => {
                if !is_current() {
                    return BootRestoreEvaluation::Cancelled;
                }
                let rotated_refresh = session.refresh_token.clone().unwrap_or_else(|| rt.clone());
                BootRestoreEvaluation::Restored {
                    session,
                    rotated_refresh,
                    expected_operator_id: expected_op,
                    decision,
                }
            }
            Err(err) => {
                if !is_current() {
                    return BootRestoreEvaluation::Cancelled;
                }
                BootRestoreEvaluation::RefreshFailed(err)
            }
        },
        None => BootRestoreEvaluation::VaultEmpty,
    }
}
