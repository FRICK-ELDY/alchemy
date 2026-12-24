//! Pre-connect operator verification (`GET /api/v1/operator`), credential-send gate (s-966 / s-1101),
//! runtime Assets Bearer send gate (`AssetsOperatorGate`), and async boot Remember Me restore
//! fencing (s-974).
//!
//! Guarantees:
//! - Fetches unauthenticated `GET /api/v1/operator` from Auth, World, and configured Assets in
//!   parallel with a 3-second timeout, 16 KiB body cap, and **zero redirects** (`redirects(0)`),
//!   never following `Location` headers or URLs embedded in response payloads.
//! - Returns [`PreConnectDecision::Verified`] **only** when Auth, World, and Assets all return
//!   `200` with `schema_version == 1`, all three `operator_id` values match, and that ID matches
//!   the locally saved `operator_id`.
//! - Separates non-verified outcomes into [`PreConnectCategory::Mismatch`],
//!   [`PreConnectCategory::Unconfirmed`] (including `404`, missing saved `operator_id`, and unset
//!   empty `assets_url`), and [`PreConnectCategory::Failure`].
//! - Separates persistent `auth_url`-keyed halt (`OperatorMismatchRecord`, strictly for
//!   `SavedOperatorDisagree`) from the generation-fenced runtime [`AssetsOperatorGate`] scoped by
//!   normalized `(auth_url, world_url, assets_url)` so Assets-only mismatches block automatic
//!   Assets Bearer sends without polluting `auth_url` with a persistent halt.
//! - Never deletes saved credentials on service failure or unconfirmed outcomes.
//! - Never gates manual login (`auth::login` / `auth::register` proceed without waiting).
//! - Runs interactive boot Remember Me restore off the UI thread behind [`BootRestoreGate`]
//!   so stale / cancelled results commit zero UI transitions, zero `AuthGate` changes, and
//!   zero prefs / vault side effects (s-974).
//!
//! Non-guarantees:
//! - Mechanical DNS / domain ownership proof, `/.well-known/` discovery, or cross-operator
//!   federated Assets authorization.
//! - Automatic room join at boot or changing CI / silent boot synchronous failure contracts.

#![forbid(unsafe_code)]

mod async_restore;
mod fetch;
mod gate;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_assets;
#[cfg(test)]
mod tests_assets_gate;

use std::time::Duration;

use crate::api::auth::{AffiliationState, OperatorIdentity};

#[cfg(test)]
pub use async_restore::BootRestoreMismatchHalt;
pub use async_restore::{
    apply_boot_restore_persistence, spawn_boot_restore_worker, BootRestoreEvaluation,
    BootRestoreGate, CompletedBootRestore, CHECKING_SIGN_IN_STATUS,
};
pub use fetch::verify_pre_connect;
#[cfg(test)]
pub use fetch::{evaluate_pre_connect, fetch_operator_info, parse_public_operator_body};
#[cfg(test)]
pub use gate::AssetsBearerBlockReason;
#[cfg(test)]
pub use gate::{gate_boot_auto_restore, BootRestoreOutcome};
pub use gate::{AssetsBearerBlocked, AssetsOperatorGate};

/// Supported `GET /api/v1/operator` schema version.
pub const OPERATOR_SCHEMA_VERSION: u32 = 1;

/// Per-endpoint timeout for pre-connect `GET /api/v1/operator` probes (s-966).
pub const PRE_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Parsed public payload of `GET /api/v1/operator` (unknown fields like `verified` / URLs dropped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicOperatorInfo {
    pub schema_version: u32,
    pub operator_id: String,
    pub display_name: String,
    pub handle_domain: String,
}

/// Classification of transient service / transport failures during pre-connect probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorFailureKind {
    Timeout,
    ConnectionFailed,
    RateLimited,
    ServerError(u16),
    HttpStatus(u16),
}

impl OperatorFailureKind {
    pub fn short_label(self) -> String {
        match self {
            Self::Timeout => "timeout (3s)".to_string(),
            Self::ConnectionFailed => "connection failed".to_string(),
            Self::RateLimited => "rate limited (HTTP 429)".to_string(),
            Self::ServerError(code) => format!("server error (HTTP {code})"),
            Self::HttpStatus(code) => format!("HTTP {code}"),
        }
    }
}

/// Single-endpoint result of `GET /api/v1/operator`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperatorFetchOutcome {
    Ok(PublicOperatorInfo),
    /// Any `404` (`operator_not_configured` or legacy server generic `404`).
    NotConfigured,
    /// Endpoint URL was intentionally left unset (e.g. empty custom `assets_url`).
    EndpointUnset,
    /// `3xx` redirect refused without following `Location`.
    RedirectRejected {
        status: u16,
    },
    /// `200` with malformed JSON or missing required fields.
    InvalidResponse(String),
    /// Transient transport/server failure (timeout, unreachable, `5xx`, `429`).
    ServiceFailure(OperatorFailureKind),
}

/// Detailed reason for [`PreConnectDecision::Mismatch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreConnectMismatch {
    AuthWorldDisagree {
        auth_operator_id: String,
        world_operator_id: String,
    },
    AssetsOperatorDisagree {
        auth_world_operator_id: String,
        assets_operator_id: String,
    },
    SavedOperatorDisagree {
        expected_operator_id: String,
        observed_operator_id: String,
        observed_display_name: String,
        observed_handle_domain: String,
    },
    UnknownSchemaVersion {
        service: &'static str,
        schema_version: u32,
    },
    RedirectRejected {
        service: &'static str,
        status: u16,
    },
    InvalidPayload {
        service: &'static str,
        reason: String,
    },
}

/// Detailed reason for [`PreConnectDecision::Unconfirmed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreConnectUnconfirmed {
    ServerNotConfigured { service: &'static str },
    EndpointUnset { service: &'static str },
    NoSavedOperatorId { observed: OperatorIdentity },
}

/// Detailed reason for [`PreConnectDecision::Failure`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreConnectFailure {
    pub service: &'static str,
    pub kind: OperatorFailureKind,
}

/// Three non-verified categories required by s-966.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreConnectCategory {
    Mismatch,
    Unconfirmed,
    Failure,
}

/// UI-facing guidance produced when pre-connect verification does not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreConnectNotice {
    pub category: PreConnectCategory,
    pub status_line: String,
    pub affiliation_override: Option<AffiliationState>,
}

impl PreConnectNotice {
    fn plain(category: PreConnectCategory, status_line: String) -> Self {
        Self {
            category,
            status_line,
            affiliation_override: None,
        }
    }
}

/// Outcome of Auth + World + Assets pre-connect operator verification (s-966 / s-1101).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreConnectDecision {
    Verified { operator: OperatorIdentity },
    Mismatch(PreConnectMismatch),
    Unconfirmed(PreConnectUnconfirmed),
    Failure(PreConnectFailure),
}

impl PreConnectDecision {
    #[cfg(test)]
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }

    /// Build a user-facing 3-category notice for non-verified outcomes.
    pub fn notice(&self, auth_url: &str) -> Option<PreConnectNotice> {
        match self {
            Self::Verified { .. } => None,
            Self::Mismatch(m) => Some(match m {
                PreConnectMismatch::AuthWorldDisagree {
                    auth_operator_id,
                    world_operator_id,
                } => PreConnectNotice::plain(
                    PreConnectCategory::Mismatch,
                    format!(
                        "Operator mismatch (auth={auth_operator_id} vs world={world_operator_id}) - auto sign-in halted"
                    ),
                ),
                PreConnectMismatch::AssetsOperatorDisagree {
                    auth_world_operator_id,
                    assets_operator_id,
                } => PreConnectNotice::plain(
                    PreConnectCategory::Mismatch,
                    format!(
                        "Operator mismatch (assets={assets_operator_id} vs auth/world={auth_world_operator_id}) - assets auth halted"
                    ),
                ),
                PreConnectMismatch::SavedOperatorDisagree {
                    expected_operator_id,
                    observed_operator_id,
                    observed_display_name,
                    observed_handle_domain,
                } => PreConnectNotice {
                    category: PreConnectCategory::Mismatch,
                    status_line:
                        "Operator ID mismatch - auto sign-in halted; confirm or reset".to_string(),
                    affiliation_override: Some(AffiliationState::OperatorMismatch {
                        endpoint: auth_url.to_string(),
                        expected_operator_id: expected_operator_id.clone(),
                        observed_operator_id: observed_operator_id.clone(),
                        observed_display_name: observed_display_name.clone(),
                        observed_handle_domain: observed_handle_domain.clone(),
                    }),
                },
                PreConnectMismatch::UnknownSchemaVersion {
                    service,
                    schema_version,
                } => PreConnectNotice::plain(
                    PreConnectCategory::Mismatch,
                    format!(
                        "Operator mismatch ({service} unsupported schema_version={schema_version}) - auto sign-in halted"
                    ),
                ),
                PreConnectMismatch::RedirectRejected { service, status } => {
                    PreConnectNotice::plain(
                        PreConnectCategory::Mismatch,
                        format!(
                            "Operator mismatch ({service} redirect HTTP {status} rejected) - auto sign-in halted"
                        ),
                    )
                }
                PreConnectMismatch::InvalidPayload { service, reason } => PreConnectNotice::plain(
                    PreConnectCategory::Mismatch,
                    format!(
                        "Operator mismatch ({service} invalid metadata: {reason}) - auto sign-in halted"
                    ),
                ),
            }),
            Self::Unconfirmed(u) => Some(match u {
                PreConnectUnconfirmed::ServerNotConfigured { service } => PreConnectNotice::plain(
                    PreConnectCategory::Unconfirmed,
                    format!(
                        "Operator unconfirmed ({service} returned 404) - confirm endpoint and sign in manually"
                    ),
                ),
                PreConnectUnconfirmed::EndpointUnset { service } => PreConnectNotice::plain(
                    PreConnectCategory::Unconfirmed,
                    format!(
                        "Operator unconfirmed ({service} URL is not configured) - confirm endpoint and sign in manually"
                    ),
                ),
                PreConnectUnconfirmed::NoSavedOperatorId { observed } => PreConnectNotice::plain(
                    PreConnectCategory::Unconfirmed,
                    format!(
                        "Operator unconfirmed (no saved operator_id; server claims {} / {}) - sign in manually to confirm",
                        observed.display_name, observed.handle_domain
                    ),
                ),
            }),
            Self::Failure(f) => Some(PreConnectNotice::plain(
                PreConnectCategory::Failure,
                format!(
                    "Service unavailable ({} {} - saved credentials kept; retry on next launch)",
                    f.service,
                    f.kind.short_label()
                ),
            )),
        }
    }
}
