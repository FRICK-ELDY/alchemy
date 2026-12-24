//! Fenced connection-status and s-966 operator-verification UI state (s-993).
//!
//! Guarantees:
//! - Separates transport/probe lifecycle ([`ConnectionPhase`]) from s-966 pre-connect operator
//!   verification results ([`OperatorVerificationStatus`]).
//! - Binds every probe and outcome to a normalized `(auth_url, world_url, assets_url)` target and a
//!   monotonically increasing `generation` so delayed responses, target switches (A→B→A), or
//!   retries never bleed stale state into the active connection display.
//! - Never maps [`ConnectionPhase::Unknown`] or [`OperatorVerificationStatus::Unconfirmed`] to
//!   [`alchemy_ui_core::StatusChipKind::Offline`] (unknown is never claimed to be offline).
//! - Never exposes `/health` "all systems operational" claims or online/friend counts.
//!
//! Non-guarantees:
//! - Automatic background polling across saved recent profiles (only the actively selected
//!   target is tracked).

use alchemy_ui_core::StatusChipKind;

use crate::api::operator::{
    PreConnectCategory, PreConnectDecision, PreConnectMismatch, PreConnectNotice,
    PreConnectUnconfirmed,
};
use crate::api::refresh_vault::normalize_auth_url;

/// Normalized `(auth_url, world_url, assets_url)` identity for the currently tracked connection target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionTargetKey {
    pub auth_url: String,
    pub world_url: String,
    pub assets_url: String,
}

fn normalize_target_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        normalize_auth_url(trimmed)
    }
}

impl ConnectionTargetKey {
    /// Normalize endpoints so trailing slashes / ASCII casing differences match consistently.
    pub fn new(auth_url: &str, world_url: &str, assets_url: &str) -> Self {
        Self {
            auth_url: normalize_target_url(auth_url),
            world_url: normalize_target_url(world_url),
            assets_url: normalize_target_url(assets_url),
        }
    }
}

/// Transport / check lifecycle for the selected connection target (separate from operator verification).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ConnectionPhase {
    /// Not probed yet for the current selection (never shown as Offline).
    #[default]
    Unknown,
    /// Initial pre-connect check or boot restore probe is currently in flight.
    Checking,
    /// User-initiated retry probe is currently in flight.
    Retrying,
    /// Endpoint failed to respond or returned a transient service error (timeout/connect/5xx/429).
    Unreachable,
    /// Endpoint responded and produced an operator verification outcome.
    Checked,
}

/// Separated s-966 pre-connect operator verification outcome.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum OperatorVerificationStatus {
    /// Not yet evaluated (or probe in flight).
    #[default]
    Unknown,
    /// Auth & World matched `schema_version == 1` and the locally saved `operator_id`.
    Verified {
        display_name: String,
        handle_domain: String,
    },
    /// Auth/World disagreed, saved `operator_id` disagreed, invalid schema/payload, or redirect refused.
    Mismatch { detail: String },
    /// `404` (operator not configured / legacy server) or no saved `operator_id` yet.
    Unconfirmed { detail: String },
    /// Transient transport/server error (timeout, connection refused, `5xx`, `429`) — credentials kept.
    Failure { detail: String },
}

/// Fenced connection & operator-verification state for the active selection (s-993).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ConnectionStatusState {
    pub target: Option<ConnectionTargetKey>,
    pub generation: u64,
    pub phase: ConnectionPhase,
    pub verification: OperatorVerificationStatus,
    pub retry_count: u32,
}

impl ConnectionStatusState {
    /// Start a new probe (initial check or explicit retry) for `(auth_url, world_url, assets_url)`.
    ///
    /// Advances `generation` so any earlier in-flight probe becomes stale and is rejected.
    pub fn begin_probe(
        &mut self,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        is_retry: bool,
    ) -> u64 {
        let next_target = ConnectionTargetKey::new(auth_url, world_url, assets_url);
        let same_target = self.target.as_ref() == Some(&next_target);
        self.generation = self.generation.wrapping_add(1);
        self.target = Some(next_target);
        self.phase = if is_retry {
            ConnectionPhase::Retrying
        } else {
            ConnectionPhase::Checking
        };
        self.verification = OperatorVerificationStatus::Unknown;
        self.retry_count = if is_retry && same_target {
            self.retry_count.saturating_add(1)
        } else if is_retry {
            1
        } else {
            0
        };
        self.generation
    }

    /// Record a persisted `operator_id` mismatch halt already known for `(auth_url, world_url, assets_url)`.
    pub fn set_persisted_mismatch(
        &mut self,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        expected_operator_id: &str,
        observed_operator_id: &str,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.target = Some(ConnectionTargetKey::new(auth_url, world_url, assets_url));
        self.phase = ConnectionPhase::Checked;
        self.verification = OperatorVerificationStatus::Mismatch {
            detail: format!("{expected_operator_id} != {observed_operator_id}"),
        };
        self.retry_count = 0;
    }

    /// Apply a completed pre-connect decision **only** when `(generation, auth_url, world_url, assets_url)`
    /// match the active probe. Returns `false` and leaves state unchanged for stale results.
    pub fn apply_decision(
        &mut self,
        generation: u64,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        decision: &PreConnectDecision,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        let key = ConnectionTargetKey::new(auth_url, world_url, assets_url);
        if self.target.as_ref() != Some(&key) {
            return false;
        }
        match decision {
            PreConnectDecision::Verified { operator } => {
                self.phase = ConnectionPhase::Checked;
                self.verification = OperatorVerificationStatus::Verified {
                    display_name: operator.display_name.clone(),
                    handle_domain: operator.handle_domain.clone(),
                };
            }
            PreConnectDecision::Mismatch(m) => {
                self.phase = ConnectionPhase::Checked;
                self.verification = OperatorVerificationStatus::Mismatch {
                    detail: mismatch_short_detail(m),
                };
            }
            PreConnectDecision::Unconfirmed(u) => {
                self.phase = ConnectionPhase::Checked;
                self.verification = OperatorVerificationStatus::Unconfirmed {
                    detail: unconfirmed_short_detail(u),
                };
            }
            PreConnectDecision::Failure(f) => {
                self.phase = ConnectionPhase::Unreachable;
                self.verification = OperatorVerificationStatus::Failure {
                    detail: format!("{} {}", f.service, f.kind.short_label()),
                };
            }
        }
        true
    }

    /// Apply an already-fenced boot-restore `PreConnectNotice` for `(auth_url, world_url, assets_url)`.
    pub fn apply_notice(
        &mut self,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        notice: &PreConnectNotice,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.target = Some(ConnectionTargetKey::new(auth_url, world_url, assets_url));
        let detail = compact_notice_detail(&notice.status_line);
        match notice.category {
            PreConnectCategory::Mismatch => {
                self.phase = ConnectionPhase::Checked;
                self.verification = OperatorVerificationStatus::Mismatch { detail };
            }
            PreConnectCategory::Unconfirmed => {
                self.phase = ConnectionPhase::Checked;
                self.verification = OperatorVerificationStatus::Unconfirmed { detail };
            }
            PreConnectCategory::Failure => {
                self.phase = ConnectionPhase::Unreachable;
                self.verification = OperatorVerificationStatus::Failure { detail };
            }
        }
    }

    /// Cancel an in-flight probe (e.g. manual action during boot restore) without marking offline.
    pub fn cancel_in_flight(&mut self) {
        if matches!(
            self.phase,
            ConnectionPhase::Checking | ConnectionPhase::Retrying
        ) {
            self.generation = self.generation.wrapping_add(1);
            self.phase = ConnectionPhase::Unknown;
            self.verification = OperatorVerificationStatus::Unknown;
        }
    }

    /// Reset all tracked status and advance generation (used on logout / switch / cache clear).
    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.target = None;
        self.phase = ConnectionPhase::Unknown;
        self.verification = OperatorVerificationStatus::Unknown;
        self.retry_count = 0;
    }

    /// True when this status snapshot belongs to `(auth_url, world_url, assets_url)`.
    pub fn matches_endpoints(&self, auth_url: &str, world_url: &str, assets_url: &str) -> bool {
        self.target.as_ref() == Some(&ConnectionTargetKey::new(auth_url, world_url, assets_url))
    }

    /// True when an active check or result should be surfaced in connection UI.
    #[inline]
    pub fn has_visible_status(&self) -> bool {
        self.phase != ConnectionPhase::Unknown
    }

    /// True when the current status allows an explicit retry probe.
    #[inline]
    pub fn can_retry(&self) -> bool {
        matches!(self.phase, ConnectionPhase::Unreachable)
            || matches!(
                self.verification,
                OperatorVerificationStatus::Mismatch { .. }
                    | OperatorVerificationStatus::Unconfirmed { .. }
                    | OperatorVerificationStatus::Failure { .. }
            )
    }

    /// Chip visual tone for `list_row_ex` / `status_chip`.
    ///
    /// Guarantees: `Unknown`, `Checking`, `Retrying`, and `Unconfirmed` always map to
    /// [`StatusChipKind::Neutral`] (never [`StatusChipKind::Offline`]).
    pub fn status_chip_kind(&self) -> StatusChipKind {
        match self.phase {
            ConnectionPhase::Unknown | ConnectionPhase::Checking | ConnectionPhase::Retrying => {
                StatusChipKind::Neutral
            }
            ConnectionPhase::Unreachable => StatusChipKind::Offline,
            ConnectionPhase::Checked => match &self.verification {
                OperatorVerificationStatus::Verified { .. } => StatusChipKind::Operational,
                OperatorVerificationStatus::Mismatch { .. }
                | OperatorVerificationStatus::Failure { .. } => StatusChipKind::Offline,
                OperatorVerificationStatus::Unknown
                | OperatorVerificationStatus::Unconfirmed { .. } => StatusChipKind::Neutral,
            },
        }
    }
}

fn mismatch_short_detail(m: &PreConnectMismatch) -> String {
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

fn unconfirmed_short_detail(u: &PreConnectUnconfirmed) -> String {
    match u {
        PreConnectUnconfirmed::ServerNotConfigured { service } => format!("{service} 404"),
        PreConnectUnconfirmed::EndpointUnset { service } => format!("{service} unset"),
        PreConnectUnconfirmed::NoSavedOperatorId { observed } => {
            format!("{} / {}", observed.display_name, observed.handle_domain)
        }
    }
}

/// Returns `true` when `home_status` holds a replaceable default guidance or probe notice
/// rather than a manual form validation / login / Terms of Service error.
pub fn is_replaceable_home_status(status: &str) -> bool {
    status.is_empty()
        || matches!(
            status,
            "Sign in to continue"
                | "Create an account (* required)"
                | "Sign in to create or join a world"
                | "Sign in or register to unlock rooms"
                | "Connection changed — sign in again"
                | crate::api::operator::CHECKING_SIGN_IN_STATUS
        )
        || status.starts_with("Operator mismatch")
        || status.starts_with("Operator ID mismatch")
        || status.starts_with("Operator unconfirmed")
        || status.starts_with("Service unavailable")
}

/// Strip redundant English prefixes / suffix hints from `PreConnectNotice::status_line`
/// so localized verification lines stay compact and avoid double phrasing.
fn compact_notice_detail(status_line: &str) -> String {
    let trimmed = status_line.trim();
    if let Some(start) = trimmed.find('(') {
        if let Some(end) = trimmed.rfind(')') {
            if end > start + 1 {
                let inner = trimmed[start + 1..end].trim();
                let short = inner
                    .split(" - saved credentials kept")
                    .next()
                    .unwrap_or(inner)
                    .split(" — ")
                    .next()
                    .unwrap_or(inner)
                    .trim();
                if !short.is_empty() {
                    return short.to_string();
                }
            }
        }
    }
    trimmed.to_string()
}
