//! Sanitized UI status and explanation summary types for Room → AI panel (s-998).
//!
//! # Guarantees
//! - Contains only non-sensitive status labels, pre-send confirmation lines derived from
//!   the frozen [`PendingConfirmationSnapshot`], and Mock candidate output separated from
//!   observed facts.
//! - Never includes operator/member/room IDs, credentials, or raw wire payloads.
//!
//! # Non-guarantees
//! - Direct mutation of consent state (read-only snapshot pushed to `DashState`).

use super::observe::{ApprovedExplainPayload, BoxObserveError, PendingConfirmationSnapshot};
use super::policy::AiEligibilityDenyReason;

/// Sanitized display of an accepted Mock explanation (separating observed facts from Mock hints).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiExplanationDisplay {
    pub observed_payload: ApprovedExplainPayload,
    pub candidate_id: String,
    pub mock: bool,
    pub slow: bool,
    pub summary: String,
    pub checks: Vec<String>,
}

/// High-level controller status for UI rendering.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum AiConsentStatus {
    #[default]
    Disabled,
    Denied(AiEligibilityDenyReason),
    ObserveFailed(BoxObserveError),
    ReadyToPrepare,
    AwaitingConfirmation,
    InFlight,
    Completed,
    TargetChangedNeedsReconfirm,
    Error(String),
}

impl AiConsentStatus {
    /// Short non-sensitive status line for Room → AI panel.
    pub fn summary_text(&self) -> String {
        match self {
            Self::Disabled => "AI assistance is OFF (default).".to_string(),
            Self::Denied(reason) => format!("Blocked: {}", reason.summary_label()),
            Self::ObserveFailed(err) => format!("Cannot observe box: {}", err.summary_label()),
            Self::ReadyToPrepare => {
                "AI assistance ON. Select your test box and preview before sending.".to_string()
            }
            Self::AwaitingConfirmation => {
                "Review the exact items below, then confirm to send to Local Mock.".to_string()
            }
            Self::InFlight => {
                "Waiting for Local Mock response (UI stays responsive)...".to_string()
            }
            Self::Completed => "Received Local Mock response.".to_string(),
            Self::TargetChangedNeedsReconfirm => {
                "Selection or box changed — please preview and confirm again.".to_string()
            }
            Self::Error(msg) => format!("Local Mock error: {msg}"),
        }
    }
}

/// Read-only snapshot pushed to `DashState` for rendering the Room → AI sub-tab.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AiUiSummary {
    pub user_consent_on: bool,
    pub status_text: String,
    pub preview_lines: Vec<String>,
    pub can_confirm_send: bool,
    pub in_flight: bool,
    pub response_title: String,
    pub response_lines: Vec<String>,
}

/// Builds a read-only [`AiUiSummary`] from the current controller state.
pub fn build_ui_summary(
    user_consent_on: bool,
    status: &AiConsentStatus,
    pending_confirmation: Option<&PendingConfirmationSnapshot>,
    in_flight: bool,
    last_response: Option<&AiExplanationDisplay>,
) -> AiUiSummary {
    let preview_lines = pending_confirmation
        .map(PendingConfirmationSnapshot::preview_lines)
        .unwrap_or_default();

    let (response_title, response_lines) = match last_response {
        Some(resp) => {
            let title = format!("Mock candidate: {} (mock={})", resp.candidate_id, resp.mock);
            let mut lines = vec![
                format!(
                    "Observed: shape={}, collider={}, rigid_body={}",
                    resp.observed_payload.subject.shape.display_label(),
                    resp.observed_payload.subject.collider.display_label(),
                    resp.observed_payload.subject.rigid_body.display_label()
                ),
                format!("Summary: {}", resp.summary),
            ];
            for check in &resp.checks {
                lines.push(format!("- {check}"));
            }
            (title, lines)
        }
        None => (String::new(), Vec::new()),
    };

    AiUiSummary {
        user_consent_on,
        status_text: status.summary_text(),
        preview_lines,
        can_confirm_send: pending_confirmation.is_some() && !in_flight,
        in_flight,
        response_title,
        response_lines,
    }
}
