//! Candidate verification against local observation and read-only explanation rendering (s-1001).
//!
//! # Guarantees
//! - Verifies every model-selected [`ExplanationCandidateId`] against the frozen local
//!   [`ObservedBoxSubject`] that was transmitted; contradictory candidates are rejected
//!   fail-closed and never displayed as an explanation.
//! - Strictly separates local observed facts (`build_local_observed_facts`) from the
//!   model-selected explanation (`build_model_selected_explanation`).
//! - Distinguishes observation insufficiency (`ExplanationVerdict::ObservationDeferred`)
//!   from inference unavailability (handled at status level).
//! - Generates all UI explanation text deterministically from validated enums; never
//!   forwards free-form model text or interprets any response as an editing command.
//!
//! # Non-guarantees
//! - Identifying the sole physical cause of a box not falling (gravity, contact surfaces,
//!   grab state, and parent constraints outside the observation are not inferred).

use super::observe::{ObservedBoxSubject, ObservedCollider, ObservedRigidBodyScope};
use super::wire::ExplanationCandidateId;

/// Outcome of verifying a model-selected candidate against the local observation snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplanationVerdict {
    /// Observation scope was confirmed and the candidate matches the observed state.
    Accepted,
    /// Inference succeeded, but local observation was incomplete so judgment is deferred.
    ObservationDeferred,
}

/// Error returned when a model-selected candidate contradicts the local observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateMismatchError {
    pub observed_rigid_body: ObservedRigidBodyScope,
    pub candidate_id: ExplanationCandidateId,
}

impl std::fmt::Display for CandidateMismatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "candidate `{}` contradicts local rigid_body observation `{}`",
            self.candidate_id.as_wire_str(),
            self.observed_rigid_body.as_wire_str()
        )
    }
}

impl std::error::Error for CandidateMismatchError {}

/// Verifies that `candidate_id` is consistent with the frozen local `observed` snapshot.
///
/// # Errors
/// Returns [`CandidateMismatchError`] whenever the candidate asserts a rigid-body state
/// incompatible with `observed.rigid_body` (e.g., `missing_rigid_body` when `rigid_body`
/// is `unknown`, `self`, or `parent`).
pub fn verify_candidate_against_observation(
    observed: ObservedBoxSubject,
    candidate_id: ExplanationCandidateId,
) -> Result<ExplanationVerdict, CandidateMismatchError> {
    let matches_rb = matches!(
        (observed.rigid_body, candidate_id),
        (
            ObservedRigidBodyScope::None,
            ExplanationCandidateId::MissingRigidBody
        ) | (
            ObservedRigidBodyScope::Unknown,
            ExplanationCandidateId::RigidBodyUnknown
        ) | (
            ObservedRigidBodyScope::Self_ | ObservedRigidBodyScope::Parent,
            ExplanationCandidateId::CheckRigidBodyConstraints
        )
    );

    if !matches_rb {
        return Err(CandidateMismatchError {
            observed_rigid_body: observed.rigid_body,
            candidate_id,
        });
    }

    if observed.rigid_body == ObservedRigidBodyScope::Unknown
        || observed.collider == ObservedCollider::Unknown
    {
        Ok(ExplanationVerdict::ObservationDeferred)
    } else {
        Ok(ExplanationVerdict::Accepted)
    }
}

/// Formats purely local observed facts (never depends on model output).
pub fn build_local_observed_facts(observed: ObservedBoxSubject) -> Vec<String> {
    vec![
        format!("Shape: {}", observed.shape.display_label()),
        format!("Collider: {}", observed.collider.display_label()),
        format!(
            "Effective RigidBody scope: {}",
            observed.rigid_body.display_label()
        ),
    ]
}

/// Builds deterministic, read-only explanation text and next-check guidance from a verified
/// `(observed, candidate_id, verdict)` pair.
pub fn build_model_selected_explanation(
    observed: ObservedBoxSubject,
    candidate_id: ExplanationCandidateId,
    verdict: ExplanationVerdict,
) -> (String, Vec<String>) {
    let (summary, mut checks) = match (observed.rigid_body, candidate_id) {
        (ObservedRigidBodyScope::None, ExplanationCandidateId::MissingRigidBody) => (
            "No active RigidBody was found to move this box within the confirmed scope."
                .to_string(),
            vec![
                "Collider only defines contact shape; RigidBody is a separate role that drives gravity and motion."
                    .to_string(),
                "If you want this box to fall, inspect its components manually in Inspector (read-only: AI will not edit or save)."
                    .to_string(),
            ],
        ),
        (ObservedRigidBodyScope::Parent, ExplanationCandidateId::CheckRigidBodyConstraints) => (
            "This box has no RigidBody of its own, but it belongs to an active RigidBody on a parent slot."
                .to_string(),
            vec![
                "Do not assume you need to attach a RigidBody to this child box; inspect the parent's RigidBody first."
                    .to_string(),
                "Check unobserved conditions locally: parent MotionType/gravity scale, supporting surfaces, and grab state."
                    .to_string(),
            ],
        ),
        (ObservedRigidBodyScope::Self_, ExplanationCandidateId::CheckRigidBodyConstraints) => (
            "An active RigidBody was confirmed on this box; the observation alone cannot determine why it is not falling."
                .to_string(),
            vec![
                "Check unobserved conditions locally: supporting surfaces, contact/collision, grab state, and parent hierarchy."
                    .to_string(),
                "Inspect RigidBody MotionType, gravity scale, and mass manually in Inspector."
                    .to_string(),
            ],
        ),
        _ => (
            "Judgment deferred: the enclosing hierarchy or scope could not be confirmed from local observation."
                .to_string(),
            vec![
                "Inspect parent slots and verify whether an enabled RigidBody exists above this box."
                    .to_string(),
                "Check supporting surfaces, grab state, and Collider settings manually."
                    .to_string(),
            ],
        ),
    };

    if verdict == ExplanationVerdict::ObservationDeferred
        && observed.rigid_body != ObservedRigidBodyScope::Unknown
    {
        checks.push(
            "Collider state could not be confirmed; verify Collider attachment locally."
                .to_string(),
        );
    } else {
        match observed.collider {
            ObservedCollider::Present => checks.push(
                "Observed Collider is present; check whether another surface is supporting the box."
                    .to_string(),
            ),
            ObservedCollider::None => checks.push(
                "No active Collider was observed in scope; Collider and RigidBody are separate roles."
                    .to_string(),
            ),
            ObservedCollider::Unknown => checks.push(
                "Collider state is unknown; inspect Collider settings locally.".to_string(),
            ),
        }
    }

    (summary, checks)
}

/// Builds local next-check guidance when inference is unavailable or a model response was rejected.
pub fn build_local_fallback_checks(observed: ObservedBoxSubject) -> Vec<String> {
    let mut lines = build_local_observed_facts(observed);
    lines.push(
        "Model explanation was not applied; you can continue manual inspection and editing normally."
            .to_string(),
    );
    lines
}
