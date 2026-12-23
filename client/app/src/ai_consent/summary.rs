//! Sanitized UI status and read-only explanation summary types for Room → AI panel (s-998 / s-1001).
//!
//! # Guarantees
//! - Contains only non-sensitive status labels, pre-send confirmation lines derived from
//!   the frozen [`PendingConfirmationSnapshot`], local observed facts, and validated
//!   read-only model explanation output separated from local facts.
//! - Distinguishes inference unavailability (`InferenceUnavailable`), observation-insufficient
//!   judgment deferral (`ObservationDeferred`), and rejected model responses (`ResponseRejected`).
//! - Never includes operator/member/room IDs, credentials, or raw wire payloads.
//!
//! # Non-guarantees
//! - Direct mutation of consent state or world scene (read-only snapshot pushed to `DashState`).

use super::explain::ExplanationVerdict;
use super::observe::{ApprovedExplainPayload, BoxObserveError, PendingConfirmationSnapshot};
use super::policy::AiEligibilityDenyReason;
use super::wire::{ExplanationBackend, ExplanationCandidateId};

/// Sanitized display of a verified read-only explanation (separating local facts from model output).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiExplanationDisplay {
    pub observed_payload: ApprovedExplainPayload,
    pub candidate_id: ExplanationCandidateId,
    pub backend: ExplanationBackend,
    pub verdict: ExplanationVerdict,
    pub local_facts: Vec<String>,
    pub explanation_summary: String,
    pub next_checks: Vec<String>,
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
    /// Inference succeeded, but local observation was insufficient so judgment is deferred.
    ObservationDeferred,
    /// Local inference backend is unavailable, stopped, timed out, or hit token limits.
    InferenceUnavailable(String),
    /// Model response was rejected (unknown candidate ID, contradicted observation, or free-form/command).
    ResponseRejected(String),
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
                "AI assistance ON (read-only). Select your test box and preview before sending."
                    .to_string()
            }
            Self::AwaitingConfirmation => {
                "Review the exact items below, then confirm to ask Local AI (read-only)."
                    .to_string()
            }
            Self::InFlight => {
                "Waiting for Local AI response (read-only; UI & manual editing stay responsive)..."
                    .to_string()
            }
            Self::Completed => "Received verified read-only Local AI explanation.".to_string(),
            Self::ObservationDeferred => {
                "Judgment deferred (observation insufficient) — inspect local facts and next checks below."
                    .to_string()
            }
            Self::InferenceUnavailable(msg) => {
                format!("Inference unavailable ({msg}) — manual editing continues normally.")
            }
            Self::ResponseRejected(msg) => {
                format!("Model response rejected ({msg}) — showing local facts only.")
            }
            Self::TargetChangedNeedsReconfirm => {
                "Selection or box changed — please preview and confirm again.".to_string()
            }
            Self::Error(msg) => format!("Local AI error: {msg}"),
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
    /// Purely local observed facts (always separated from model-selected explanation).
    pub local_fact_lines: Vec<String>,
    /// Title for the verified model-selected explanation (empty when rejected or unavailable).
    pub response_title: String,
    /// Verified model-selected explanation lines and manual next-check guidance.
    pub response_lines: Vec<String>,
}

/// Builds a read-only [`AiUiSummary`] from the current controller state.
pub fn build_ui_summary(
    user_consent_on: bool,
    status: &AiConsentStatus,
    pending_confirmation: Option<&PendingConfirmationSnapshot>,
    in_flight: bool,
    last_observed_facts: &[String],
    last_response: Option<&AiExplanationDisplay>,
) -> AiUiSummary {
    let preview_lines = pending_confirmation
        .map(PendingConfirmationSnapshot::preview_lines)
        .unwrap_or_default();

    let (local_fact_lines, response_title, response_lines) = match last_response {
        Some(resp) => {
            let verdict_tag = match resp.verdict {
                ExplanationVerdict::Accepted => "verified",
                ExplanationVerdict::ObservationDeferred => "judgment deferred",
            };
            let title = format!(
                "Model-selected explanation ({verdict_tag}): {} [{}]",
                resp.candidate_id.as_wire_str(),
                resp.backend.display_label()
            );
            let mut lines = vec![resp.explanation_summary.clone()];
            for check in &resp.next_checks {
                lines.push(format!("- {check}"));
            }
            (resp.local_facts.clone(), title, lines)
        }
        None => (last_observed_facts.to_vec(), String::new(), Vec::new()),
    };

    AiUiSummary {
        user_consent_on,
        status_text: status.summary_text(),
        preview_lines,
        can_confirm_send: pending_confirmation.is_some() && !in_flight,
        in_flight,
        local_fact_lines,
        response_title,
        response_lines,
    }
}
