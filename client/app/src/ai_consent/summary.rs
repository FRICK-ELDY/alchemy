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

use super::box_row::{BoxRowAnchor, BoxRowProposalState, PendingBoxRowRequestSnapshot};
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
    /// Local 3-box row preview is active (not yet submitted or applied to the shared world).
    BoxRowPreviewReady,
    /// Signed `EditSpawnPrefab` was submitted to host; NOT yet confirmed.
    ProposalSubmittedAwaitingHost {
        op_id: u64,
    },
    /// Host verified and accepted the `EditSpawnPrefab` commit.
    ProposalConfirmed {
        op_id: u64,
        scene_rev: u64,
    },
    /// Host rejected the `EditSpawnPrefab` commit (no partial boxes left behind).
    ProposalRejected {
        op_id: u64,
        reject_reason: u32,
    },
    /// Host response outcome is unknown; do not auto-retry, sync scene first.
    ProposalOutcomeUnknown {
        op_id: u64,
    },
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
            Self::BoxRowPreviewReady => {
                "Local preview ready (visible only to you). Discard or explicitly approve to propose."
                    .to_string()
            }
            Self::ProposalSubmittedAwaitingHost { op_id } => {
                format!("Proposal submitted (op #{op_id}) — awaiting host confirmation (not yet applied).")
            }
            Self::ProposalConfirmed { op_id, scene_rev } => {
                format!("Host confirmed 3 red boxes (op #{op_id}, scene_rev {scene_rev}). Save manually if needed.")
            }
            Self::ProposalRejected {
                op_id,
                reject_reason,
            } => {
                format!("Host rejected proposal (op #{op_id}, reason {reject_reason}) — no boxes were added.")
            }
            Self::ProposalOutcomeUnknown { op_id } => {
                format!("Host outcome unknown (op #{op_id}) — not retried; sync room state before retrying.")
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
    /// Client-local box-row anchor display string (never sent to `ai-server`).
    pub box_row_anchor_label: String,
    /// Local-only box-row preview summary lines (empty when no preview is active).
    pub box_row_preview_lines: Vec<String>,
    /// True only when an unconsumed local preview can be explicitly approved with edit permission.
    pub can_approve_box_row: bool,
    /// True when a local preview can be discarded.
    pub can_discard_box_row: bool,
    /// Proposal/host-confirmation distinction status line for s-1002.
    pub box_row_outcome_text: String,
    /// Purely local observed facts (always separated from model-selected explanation).
    pub local_fact_lines: Vec<String>,
    /// Title for the verified model-selected explanation (empty when rejected or unavailable).
    pub response_title: String,
    /// Verified model-selected explanation lines and manual next-check guidance.
    pub response_lines: Vec<String>,
}

/// Builds a read-only [`AiUiSummary`] from the current controller state.
#[allow(clippy::too_many_arguments)]
pub fn build_ui_summary(
    user_consent_on: bool,
    status: &AiConsentStatus,
    pending_confirmation: Option<&PendingConfirmationSnapshot>,
    pending_box_row_request: Option<&PendingBoxRowRequestSnapshot>,
    box_row_anchor: Option<BoxRowAnchor>,
    box_row_state: &BoxRowProposalState,
    can_edit: bool,
    in_flight: bool,
    last_observed_facts: &[String],
    last_response: Option<&AiExplanationDisplay>,
) -> AiUiSummary {
    let preview_lines = if let Some(snap) = pending_confirmation {
        snap.preview_lines()
    } else if let Some(snap) = pending_box_row_request {
        snap.preview_lines()
    } else {
        Vec::new()
    };

    let box_row_anchor_label = match box_row_anchor {
        Some(a) => format!(
            "Anchor (local): ({:.2}, {:.2}, {:.2})",
            a.position[0], a.position[1], a.position[2]
        ),
        None => "Anchor (local): not set (use button to set in front of you)".to_string(),
    };

    let (box_row_preview_lines, can_approve_box_row, can_discard_box_row, box_row_outcome_text) =
        match box_row_state {
            BoxRowProposalState::Idle => (Vec::new(), false, false, String::new()),
            BoxRowProposalState::Previewing(p) => (
                p.plan.preview_lines(&p.backend),
                user_consent_on && can_edit && !p.consumed && !in_flight,
                !p.consumed,
                "Preview only (local) — shared scene, physics, Undo, and Save are unchanged."
                    .to_string(),
            ),
            BoxRowProposalState::SubmittedAwaitingHost { op_id, .. } => (
                Vec::new(),
                false,
                false,
                format!("Submitted proposal (op #{op_id}) — waiting for host EditCommit."),
            ),
            BoxRowProposalState::Confirmed {
                op_id,
                root_entity_id,
                scene_rev,
                ..
            } => (
                Vec::new(),
                false,
                false,
                format!(
                    "Host confirmed (op #{op_id}, root #{root_entity_id}, scene_rev {scene_rev})."
                ),
            ),
            BoxRowProposalState::Rejected {
                op_id,
                reject_reason,
            } => (
                Vec::new(),
                false,
                false,
                format!("Host rejected (op #{op_id}, reason {reject_reason})."),
            ),
            BoxRowProposalState::OutcomeUnknownNeedsSync { op_id, .. } => (
                Vec::new(),
                false,
                false,
                format!(
                    "Outcome unknown (op #{op_id}) — auto-retry disabled; sync room state to check."
                ),
            ),
        };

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
        can_confirm_send: (pending_confirmation.is_some() || pending_box_row_request.is_some())
            && !in_flight,
        in_flight,
        box_row_anchor_label,
        box_row_preview_lines,
        can_approve_box_row,
        can_discard_box_row,
        box_row_outcome_text,
        local_fact_lines,
        response_title,
        response_lines,
    }
}
