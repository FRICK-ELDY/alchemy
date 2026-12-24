//! Runtime generation-fenced Assets Bearer send gate (`AssetsOperatorGate`, s-1101)
//! and synchronous test wrapper for boot Remember Me restore (s-966 / s-974).
//!
//! Guarantees:
//! - Scopes runtime Assets Bearer send gating to normalized `(auth_url, world_url, assets_url)`
//!   with a monotonically increasing `generation` so delayed probe results (including A→B→A
//!   `assets_url` switches) never overwrite or re-block a newer endpoint target.
//! - Blocks automatic Assets Bearer sends fail-closed on any [`PreConnectDecision::Mismatch`]
//!   (Assets-only `operator_id` mismatch, `3xx`, unknown `schema_version`, invalid payload,
//!   Auth/World disagreement, or `SavedOperatorDisagree`), on persisted `OperatorMismatchRecord`,
//!   and on unset/empty `assets_url`.
//! - Never writes persistent `OperatorMismatchRecord` for Assets-only mismatches; correcting
//!   `assets_url` (via [`AssetsOperatorGate::retarget`]) or observing [`PreConnectDecision::Verified`]
//!   immediately lifts the runtime gate without leaving a persistent halt on `auth_url`.
//!
//! Non-guarantees:
//! - Persistent `auth_url` halt storage (handled exclusively by `prefs::operator` for
//!   `SavedOperatorDisagree`).

use std::fmt;
use std::sync::Mutex;

use super::{PreConnectDecision, PreConnectMismatch, PreConnectUnconfirmed};
use crate::api::refresh_vault::normalize_auth_url;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct AssetsOperatorScope {
    auth_url: String,
    world_url: String,
    assets_url: String,
}

impl AssetsOperatorScope {
    fn new(auth_url: &str, world_url: &str, assets_url: &str) -> Self {
        Self {
            auth_url: normalize_endpoint_or_empty(auth_url),
            world_url: normalize_endpoint_or_empty(world_url),
            assets_url: normalize_endpoint_or_empty(assets_url),
        }
    }
}

fn normalize_endpoint_or_empty(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        normalize_auth_url(trimmed)
    }
}

/// Specific reason why automatic Assets Bearer transmission is blocked at runtime (s-1101).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetsBearerBlockReason {
    /// `assets_url` is empty / unset (fail-closed: never send Bearer to an unset endpoint).
    EmptyAssetsUrl,
    /// Pre-connect verification returned [`PreConnectDecision::Mismatch`] for the active scope.
    OperatorMismatch { detail: String },
    /// A persisted `OperatorMismatchRecord` halt is active for the current `auth_url`.
    PersistedMismatch {
        expected_operator_id: String,
        observed_operator_id: String,
    },
    /// Caller attempted to send Bearer to an `assets_url` that does not match the active scope.
    ScopeMismatch,
}

/// Error returned when [`AssetsOperatorGate::check_bearer_send`] rejects an Assets Bearer send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetsBearerBlocked {
    pub reason: AssetsBearerBlockReason,
}

impl fmt::Display for AssetsBearerBlocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.reason {
            AssetsBearerBlockReason::EmptyAssetsUrl => {
                f.write_str("assets URL is not configured (operator check required)")
            }
            AssetsBearerBlockReason::OperatorMismatch { detail } => {
                write!(f, "assets operator verification blocked ({detail})")
            }
            AssetsBearerBlockReason::PersistedMismatch {
                expected_operator_id,
                observed_operator_id,
            } => write!(
                f,
                "operator mismatch halt active ({expected_operator_id} != {observed_operator_id})"
            ),
            AssetsBearerBlockReason::ScopeMismatch => {
                f.write_str("assets URL does not match active verified endpoint scope")
            }
        }
    }
}

impl std::error::Error for AssetsBearerBlocked {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum GateStatus {
    #[default]
    Allowed,
    Blocked(AssetsBearerBlockReason),
}

#[derive(Debug, Default)]
struct AssetsOperatorGateInner {
    generation: u64,
    scope: AssetsOperatorScope,
    status: GateStatus,
}

/// Thread-safe, generation-fenced runtime gate for automatic Assets Bearer sends (s-1101).
#[derive(Debug)]
pub struct AssetsOperatorGate {
    inner: Mutex<AssetsOperatorGateInner>,
}

impl Default for AssetsOperatorGate {
    fn default() -> Self {
        Self::new()
    }
}

impl AssetsOperatorGate {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(AssetsOperatorGateInner {
                generation: 0,
                scope: AssetsOperatorScope::default(),
                status: GateStatus::Blocked(AssetsBearerBlockReason::EmptyAssetsUrl),
            }),
        }
    }

    /// Current monotonically increasing endpoint/gate generation.
    pub fn generation(&self) -> u64 {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation
    }

    /// Retarget the runtime gate to `(auth_url, world_url, assets_url)` and advance generation.
    ///
    /// Clears any prior runtime `OperatorMismatch` block immediately so fixing `assets_url`
    /// recovers without leaving a stale halt; an empty `assets_url` remains blocked fail-closed.
    pub fn retarget(&self, auth_url: &str, world_url: &str, assets_url: &str) -> u64 {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let next_scope = AssetsOperatorScope::new(auth_url, world_url, assets_url);
        guard.generation = guard.generation.wrapping_add(1);
        guard.status = if next_scope.assets_url.is_empty() {
            GateStatus::Blocked(AssetsBearerBlockReason::EmptyAssetsUrl)
        } else {
            GateStatus::Allowed
        };
        guard.scope = next_scope;
        guard.generation
    }

    /// Block automatic Assets Bearer sends when a persisted `OperatorMismatchRecord` is active
    /// for `(auth_url, world_url, assets_url)`.
    pub fn block_persisted_mismatch(
        &self,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        expected_operator_id: &str,
        observed_operator_id: &str,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = AssetsOperatorScope::new(auth_url, world_url, assets_url);
        if guard.scope != key {
            return;
        }
        guard.status = GateStatus::Blocked(AssetsBearerBlockReason::PersistedMismatch {
            expected_operator_id: expected_operator_id.to_string(),
            observed_operator_id: observed_operator_id.to_string(),
        });
    }

    /// Lift a persisted mismatch block after explicit user reset (`ResetOperatorMismatch`).
    pub fn clear_persisted_mismatch(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(
            guard.status,
            GateStatus::Blocked(AssetsBearerBlockReason::PersistedMismatch { .. })
        ) {
            guard.status = if guard.scope.assets_url.is_empty() {
                GateStatus::Blocked(AssetsBearerBlockReason::EmptyAssetsUrl)
            } else {
                GateStatus::Allowed
            };
        }
    }

    /// Record a completed pre-connect decision **only** when `(gate_generation, auth_url,
    /// world_url, assets_url)` still match the active target. Returns `false` for stale results.
    pub fn record_decision(
        &self,
        gate_generation: u64,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        decision: &PreConnectDecision,
    ) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.generation != gate_generation {
            return false;
        }
        let key = AssetsOperatorScope::new(auth_url, world_url, assets_url);
        if guard.scope != key {
            return false;
        }
        match decision {
            PreConnectDecision::Verified { .. } => {
                guard.status = if guard.scope.assets_url.is_empty() {
                    GateStatus::Blocked(AssetsBearerBlockReason::EmptyAssetsUrl)
                } else {
                    GateStatus::Allowed
                };
            }
            PreConnectDecision::Mismatch(m) => {
                guard.status = GateStatus::Blocked(AssetsBearerBlockReason::OperatorMismatch {
                    detail: gate_mismatch_detail(m),
                });
            }
            PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::EndpointUnset {
                service: "assets",
            }) => {
                guard.status = GateStatus::Blocked(AssetsBearerBlockReason::EmptyAssetsUrl);
            }
            PreConnectDecision::Unconfirmed(_) | PreConnectDecision::Failure(_) => {
                // Keep any existing block fail-closed until `Verified` or endpoint retarget;
                // otherwise leave `Allowed` so legacy 404 / transient failures do not break
                // manual sign-in sessions.
            }
        }
        true
    }

    /// Check whether an automatic Bearer request to `assets_url` is permitted right now.
    pub fn check_bearer_send(&self, assets_url: &str) -> Result<(), AssetsBearerBlocked> {
        let norm = normalize_endpoint_or_empty(assets_url);
        if norm.is_empty() {
            return Err(AssetsBearerBlocked {
                reason: AssetsBearerBlockReason::EmptyAssetsUrl,
            });
        }
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.scope.assets_url != norm {
            return Err(AssetsBearerBlocked {
                reason: AssetsBearerBlockReason::ScopeMismatch,
            });
        }
        match &guard.status {
            GateStatus::Allowed => Ok(()),
            GateStatus::Blocked(reason) => Err(AssetsBearerBlocked {
                reason: reason.clone(),
            }),
        }
    }
}

fn gate_mismatch_detail(m: &PreConnectMismatch) -> String {
    match m {
        PreConnectMismatch::AuthWorldDisagree {
            auth_operator_id,
            world_operator_id,
        } => format!("auth={auth_operator_id} vs world={world_operator_id}"),
        PreConnectMismatch::AssetsOperatorDisagree {
            auth_world_operator_id,
            assets_operator_id,
        } => format!("assets={assets_operator_id} vs auth/world={auth_world_operator_id}"),
        PreConnectMismatch::SavedOperatorDisagree {
            expected_operator_id,
            observed_operator_id,
            ..
        } => format!("{expected_operator_id} != {observed_operator_id}"),
        PreConnectMismatch::UnknownSchemaVersion {
            service,
            schema_version,
        } => format!("{service} schema_version={schema_version}"),
        PreConnectMismatch::RedirectRejected { service, status } => {
            format!("{service} redirect HTTP {status}")
        }
        PreConnectMismatch::InvalidPayload { service, reason } => format!("{service}: {reason}"),
    }
}

#[cfg(test)]
pub use boot_gate_test_helper::{gate_boot_auto_restore, BootRestoreOutcome};

#[cfg(test)]
mod boot_gate_test_helper {
    use super::super::async_restore::{
        apply_boot_restore_persistence, run_boot_auto_restore_checked, BootRestoreEvaluation,
    };
    use super::super::{PreConnectDecision, PreConnectNotice};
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
    #[allow(clippy::too_many_arguments)]
    pub fn gate_boot_auto_restore<V, R>(
        prefs: &mut OnboardingPrefs,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        vault: &dyn RefreshVault,
        verify_fn: V,
        refresh_fn: R,
    ) -> BootRestoreOutcome
    where
        V: FnOnce(&str, &str, &str, Option<&str>) -> PreConnectDecision,
        R: FnOnce(&str, &str) -> anyhow::Result<AuthSession>,
    {
        let eval = run_boot_auto_restore_checked(
            prefs,
            auth_url,
            world_url,
            assets_url,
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
}
