//! Asynchronous boot Remember Me restore gate with generation and endpoint fencing (s-974).
//!
//! Guarantees:
//! - Runs pre-connect `GET /api/v1/operator` verification (s-966) and `auth::refresh` off the
//!   UI thread so interactive boot stays responsive even when Auth/World stall.
//! - Keeps worker evaluation strictly read-only with respect to `AuthGate`, `OnboardingPrefs`,
//!   and `RefreshVault`; all state and persistence commits happen only after fencing succeeds.
//! - Rejects any late result whose `(generation, auth_url, world_url, auth_work_epoch)` no
//!   longer matches the current client state or after exit is requested (zero UI transition,
//!   zero `AuthGate` mutation, zero prefs/vault side effects).
//! - Coordinates `generation`, `in_flight`, and `pending` under a single mutex so late worker
//!   completion cannot clobber a newer generation or race past manual cancellation.
//!
//! Non-guarantees:
//! - Automatic room join at boot.
//! - Changing CI / silent boot (`AUTH_USER` / `ALCHEMY_AUTH_TOKEN`) synchronous failure contracts.

use std::sync::{Arc, Mutex};

use super::{PreConnectCategory, PreConnectDecision, PreConnectMismatch, PreConnectNotice};
use crate::api::auth::AuthSession;
use crate::api::refresh_vault::{normalize_auth_url, RefreshVault};
use crate::prefs::operator::{self as prefs_op, OnboardingPrefs};

#[cfg(test)]
mod tests;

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

/// Side-effect-free evaluation produced by the boot Remember Me restore worker (s-974).
#[derive(Debug)]
pub enum BootRestoreEvaluation {
    /// Pre-connect verification and refresh succeeded; ready to commit if still current.
    Restored {
        session: AuthSession,
        rotated_refresh: String,
        expected_operator_id: Option<String>,
    },
    /// Pre-connect verification did not verify (`Mismatch` / `Unconfirmed` / `Failure`).
    Blocked {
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

#[derive(Debug)]
struct PendingBootRestore {
    generation: u64,
    auth_url: String,
    world_url: String,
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
    normalize_auth_url(url)
}

struct CurrentFence<'a> {
    auth_url: &'a str,
    world_url: &'a str,
    auth_work_epoch: u64,
    exiting: bool,
}

fn matches_fence(
    active_gen: u64,
    gen: u64,
    auth_url: &str,
    world_url: &str,
    auth_work_epoch: u64,
    current: &CurrentFence<'_>,
) -> bool {
    if current.exiting || active_gen != gen || auth_work_epoch != current.auth_work_epoch {
        return false;
    }
    normalize_endpoint(auth_url) == normalize_endpoint(current.auth_url)
        && normalize_endpoint(world_url) == normalize_endpoint(current.world_url)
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

    /// Check whether `(gen, auth_url, world_url, auth_work_epoch)` still match current state.
    #[allow(clippy::too_many_arguments)]
    pub fn is_current(
        &self,
        gen: u64,
        auth_url: &str,
        world_url: &str,
        current_auth_url: &str,
        current_world_url: &str,
        auth_work_epoch: u64,
        current_auth_work_epoch: u64,
        exiting: bool,
    ) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let current = CurrentFence {
            auth_url: current_auth_url,
            world_url: current_world_url,
            auth_work_epoch: current_auth_work_epoch,
            exiting,
        };
        matches_fence(
            guard.generation,
            gen,
            auth_url,
            world_url,
            auth_work_epoch,
            &current,
        )
    }

    /// Store a worker evaluation only if `gen` is still current; stale results are dropped.
    pub fn complete(
        &self,
        gen: u64,
        auth_url: String,
        world_url: String,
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
        current_auth_work_epoch: u64,
        exiting: bool,
    ) -> Option<(String, String, BootRestoreEvaluation)> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pending = guard.pending.take()?;
        let current = CurrentFence {
            auth_url: current_auth_url,
            world_url: current_world_url,
            auth_work_epoch: current_auth_work_epoch,
            exiting,
        };
        if !matches_fence(
            guard.generation,
            pending.generation,
            &pending.auth_url,
            &pending.world_url,
            pending.auth_work_epoch,
            &current,
        ) {
            return None;
        }
        Some((pending.auth_url, pending.world_url, pending.evaluation))
    }
}

/// Evaluate boot Remember Me auto-restore without performing any prefs/vault write side effects.
///
/// `is_current` is checked before and after each blocking/network step so cancelled restores
/// stop early and never invoke `refresh_fn` after invalidation.
pub fn run_boot_auto_restore_checked<F, V, R>(
    prefs_snapshot: &OnboardingPrefs,
    auth_url: &str,
    world_url: &str,
    vault: &dyn RefreshVault,
    is_current: F,
    verify_fn: V,
    refresh_fn: R,
) -> BootRestoreEvaluation
where
    F: Fn() -> bool,
    V: FnOnce(&str, &str, Option<&str>) -> PreConnectDecision,
    R: FnOnce(&str, &str) -> anyhow::Result<AuthSession>,
{
    if !is_current() {
        return BootRestoreEvaluation::Cancelled;
    }
    let expected_op = prefs_snapshot
        .expected_operator_id_for_auth_url(auth_url)
        .map(str::to_string);
    let decision = verify_fn(auth_url, world_url, expected_op.as_deref());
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

/// Spawn the background Remember Me restore worker thread against `shared` (s-974).
pub fn spawn_boot_restore_worker(
    shared: &Arc<crate::scene::SharedState>,
    prefs_snapshot: OnboardingPrefs,
    auth_url: String,
    world_url: String,
) {
    let auth_work_epoch = shared.auth_work_epoch();
    let gen = shared.boot_restore.arm();
    let shared_worker = Arc::clone(shared);
    let result = std::thread::Builder::new()
        .name("boot-restore".into())
        .spawn(move || {
            let vault = crate::api::refresh_vault::OsRefreshVault;
            let eval = run_boot_auto_restore_checked(
                &prefs_snapshot,
                &auth_url,
                &world_url,
                &vault,
                || {
                    shared_worker.boot_restore_is_current(
                        gen,
                        &auth_url,
                        &world_url,
                        auth_work_epoch,
                    )
                },
                super::verify_pre_connect,
                crate::api::auth::refresh,
            );
            shared_worker
                .boot_restore
                .complete(gen, auth_url, world_url, auth_work_epoch, eval);
        });
    if let Err(err) = result {
        log::error!("spawn boot-restore worker failed: {err}");
        shared.boot_restore.cancel();
    }
}
