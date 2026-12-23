//! Non-blocking transport polling, strict late-response correlation, and candidate verification (s-998 / s-1001).
//!
//! # Guarantees
//! - Proactively invalidates both pending confirmation snapshots and in-flight requests
//!   if the selected box mutates (never leaves UI stuck in `InFlight`).
//! - Accepts a response **only** when `request_id`, all 5 monotonic lifecycle epochs,
//!   selected `entity_id`, live `SubjectVersion`, 3-party permissions, room exclusivity,
//!   subject provenance, AND local-observation candidate verification all succeed;
//!   otherwise discards or rejects fail-closed.
//! - Distinguishes inference unavailability (`InferenceUnavailable`), observation-insufficient
//!   judgment deferral (`ObservationDeferred`), and rejected model responses (`ResponseRejected`).
//! - Reaps broken child processes via `transport.shutdown()` on `TransportError` / `InvalidResponse`.
//!
//! # Non-guarantees
//! - Automatic retries on transport or worker errors.

use alchemy_shared_sim::scene_store::SceneStore;

use super::box_row::{BoxRowProposalState, PendingBoxRowPreview, ValidatedBoxRowPlan};
use super::controller::{AiConsentController, InFlightCorrelation};
use super::explain::{
    build_local_fallback_checks, build_local_observed_facts, build_model_selected_explanation,
    verify_candidate_against_observation, ExplanationVerdict,
};
use super::observe::{current_subject_version, observe_selected_box};
use super::policy::{evaluate_session_eligibility, evaluate_subject_eligibility};
use super::process::AiTransportEvent;
use super::summary::{AiConsentStatus, AiExplanationDisplay};
use super::wire::AiServerResponse;

fn is_inference_unavailable_error_code(code: &str) -> bool {
    matches!(
        code,
        "inference_unavailable"
            | "worker_crashed"
            | "timeout"
            | "input_token_limit_exceeded"
            | "output_token_limit_exceeded"
    )
}

fn is_response_rejected_error_code(code: &str) -> bool {
    code == "invalid_backend_response"
}

impl AiConsentController {
    /// Drains non-blocking transport events and enforces strict correlation & candidate verification.
    ///
    /// Returns true if the UI-visible state changed.
    pub fn poll_events(&mut self, store: Option<&SceneStore>) -> bool {
        let mut changed = false;

        // Proactively invalidate pending confirmation if the subject mutated while previewing.
        if let (Some(snapshot), Some(s)) = (self.pending_confirmation, store) {
            let still_valid = self.selected_entity == Some(snapshot.entity_id)
                && snapshot.epochs == self.epochs
                && observe_selected_box(s, snapshot.entity_id)
                    .map(|obs| {
                        current_subject_version(s, snapshot.entity_id, obs)
                            == snapshot.subject_version
                    })
                    .unwrap_or(false);
            if !still_valid {
                self.pending_confirmation = None;
                self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
                changed = true;
            }
        }

        // Proactively cancel and clear an in-flight request if the subject mutated mid-flight
        // so UI never stalls in `InFlight` and a fresh confirmation can be made immediately.
        if let Some(corr) = self.in_flight.as_ref() {
            if !self.correlation_still_valid(corr, store) {
                if let Some(stale) = self.in_flight.take() {
                    let cancel_id = self.next_opaque_request_id("cancel");
                    self.transport.send_cancel(cancel_id, stale.request_id);
                }
                if self.status == AiConsentStatus::InFlight {
                    self.status = if self.user_consent.is_granted() {
                        AiConsentStatus::TargetChangedNeedsReconfirm
                    } else {
                        AiConsentStatus::Disabled
                    };
                    changed = true;
                }
            }
        }

        // Proactively invalidate pending box-row request if anchor/epochs/scene_rev changed.
        if let Some(snapshot) = self.pending_box_row_request {
            if snapshot.epochs != self.epochs
                || self.box_row_anchor != Some(snapshot.anchor)
                || snapshot.base_scene_rev != self.current_scene_rev
            {
                self.pending_box_row_request = None;
                self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
                changed = true;
            }
        }

        // Proactively cancel and clear an in-flight box-row request if context invalidated.
        if let Some(corr) = self.in_flight_box_row.as_ref() {
            if !self.box_row_correlation_still_valid(corr) {
                if let Some(stale) = self.in_flight_box_row.take() {
                    let cancel_id = self.next_opaque_request_id("cancel");
                    self.transport.send_cancel(cancel_id, stale.request_id);
                }
                if self.status == AiConsentStatus::InFlight {
                    self.status = if self.user_consent.is_granted() {
                        AiConsentStatus::TargetChangedNeedsReconfirm
                    } else {
                        AiConsentStatus::Disabled
                    };
                    changed = true;
                }
            }
        }

        while let Some(event) = self.transport.try_recv_event() {
            match event {
                AiTransportEvent::Response(resp) => {
                    if self.handle_response(resp, store) {
                        changed = true;
                    }
                }
                AiTransportEvent::InvalidResponse(msg) => {
                    // Reject disallowed candidate / free-form / command response and reap child.
                    self.transport.shutdown();
                    if let Some(corr) = self.in_flight.take() {
                        self.last_response = None;
                        self.last_observed_facts =
                            build_local_fallback_checks(corr.sent_payload.subject);
                        self.status = AiConsentStatus::ResponseRejected(msg);
                        changed = true;
                    } else if self.in_flight_box_row.take().is_some() {
                        self.invalidate_box_row_preview();
                        self.status = AiConsentStatus::ResponseRejected(msg);
                        changed = true;
                    }
                }
                AiTransportEvent::TransportError(msg) => {
                    // Reap broken child process immediately on wire/framing error.
                    self.transport.shutdown();
                    if let Some(corr) = self.in_flight.take() {
                        self.last_response = None;
                        self.last_observed_facts =
                            build_local_fallback_checks(corr.sent_payload.subject);
                        self.status = AiConsentStatus::InferenceUnavailable(msg);
                        changed = true;
                    } else if self.in_flight_box_row.take().is_some() {
                        self.invalidate_box_row_preview();
                        self.status = AiConsentStatus::InferenceUnavailable(msg);
                        changed = true;
                    }
                }
                AiTransportEvent::ProcessExited => {
                    if let Some(corr) = self.in_flight.take() {
                        if self.user_consent.is_granted() {
                            self.last_response = None;
                            self.last_observed_facts =
                                build_local_fallback_checks(corr.sent_payload.subject);
                            self.status = AiConsentStatus::InferenceUnavailable(
                                "local AI process exited before responding".into(),
                            );
                            changed = true;
                        }
                    } else if self.in_flight_box_row.take().is_some()
                        && self.user_consent.is_granted()
                    {
                        self.invalidate_box_row_preview();
                        self.status = AiConsentStatus::InferenceUnavailable(
                            "local AI process exited before responding".into(),
                        );
                        changed = true;
                    }
                }
            }
        }

        changed
    }

    fn handle_response(&mut self, resp: AiServerResponse, store: Option<&SceneStore>) -> bool {
        match resp {
            AiServerResponse::CancelOk { .. } => false,
            AiServerResponse::ExplainOk {
                request_id,
                candidate_id,
                backend,
            } => {
                let Some(corr) = self.in_flight.as_ref() else {
                    // Explain response must NEVER open a box-row preview even if request_id matches.
                    if self
                        .in_flight_box_row
                        .as_ref()
                        .is_some_and(|c| c.request_id == request_id)
                    {
                        self.in_flight_box_row = None;
                        self.invalidate_box_row_preview();
                        self.status = AiConsentStatus::ResponseRejected(
                            "explain response cannot open a box-row placement preview".into(),
                        );
                        return true;
                    }
                    return false;
                };
                if corr.request_id != request_id {
                    return false;
                }
                let Some(corr) = self.in_flight.take() else {
                    return false;
                };
                if !self.correlation_still_valid(&corr, store) {
                    return self.clear_stuck_in_flight_status();
                }

                let observed = corr.sent_payload.subject;
                match verify_candidate_against_observation(observed, candidate_id) {
                    Ok(verdict) => {
                        let local_facts = build_local_observed_facts(observed);
                        let (explanation_summary, next_checks) =
                            build_model_selected_explanation(observed, candidate_id, verdict);
                        self.last_observed_facts = local_facts.clone();
                        self.last_response = Some(AiExplanationDisplay {
                            observed_payload: corr.sent_payload,
                            candidate_id,
                            backend,
                            verdict,
                            local_facts,
                            explanation_summary,
                            next_checks,
                        });
                        self.status = match verdict {
                            ExplanationVerdict::Accepted => AiConsentStatus::Completed,
                            ExplanationVerdict::ObservationDeferred => {
                                AiConsentStatus::ObservationDeferred
                            }
                        };
                        true
                    }
                    Err(mismatch) => {
                        // Contradictory candidate: do NOT adopt model explanation; retain local facts only.
                        self.last_response = None;
                        self.last_observed_facts = build_local_fallback_checks(observed);
                        self.status = AiConsentStatus::ResponseRejected(mismatch.to_string());
                        true
                    }
                }
            }
            AiServerResponse::ProposeBoxRowOk {
                request_id,
                spec,
                backend,
            } => {
                let Some(corr) = self.in_flight_box_row.as_ref() else {
                    if self
                        .in_flight
                        .as_ref()
                        .is_some_and(|c| c.request_id == request_id)
                    {
                        self.in_flight = None;
                        self.status = AiConsentStatus::ResponseRejected(
                            "box-row response cannot satisfy an explain request".into(),
                        );
                        return true;
                    }
                    return false;
                };
                if corr.request_id != request_id {
                    return false;
                }
                let Some(corr) = self.in_flight_box_row.take() else {
                    return false;
                };
                if !self.box_row_correlation_still_valid(&corr) {
                    return self.clear_stuck_in_flight_status();
                }
                self.next_plan_seq = self.next_plan_seq.wrapping_add(1);
                match ValidatedBoxRowPlan::compute(self.next_plan_seq, corr.anchor, spec) {
                    Ok(plan) => {
                        self.box_row_preview_mesh = Some(
                            super::box_row::build_box_row_preview_gizmo_mesh(&plan, plan.plan_id),
                        );
                        self.box_row_state =
                            BoxRowProposalState::Previewing(PendingBoxRowPreview {
                                plan,
                                backend,
                                base_scene_rev: corr.base_scene_rev,
                                epochs: corr.epochs,
                                consumed: false,
                            });
                        self.status = AiConsentStatus::BoxRowPreviewReady;
                        true
                    }
                    Err(msg) => {
                        self.invalidate_box_row_preview();
                        self.status = AiConsentStatus::ResponseRejected(msg.into());
                        true
                    }
                }
            }
            AiServerResponse::Error {
                request_id,
                code,
                message,
            } => {
                if let Some(corr) = self.in_flight.as_ref() {
                    if let Some(ref resp_id) = request_id {
                        if resp_id != &corr.request_id {
                            return false;
                        }
                    }
                    let Some(corr) = self.in_flight.take() else {
                        return false;
                    };
                    if !self.correlation_still_valid(&corr, store) {
                        return self.clear_stuck_in_flight_status();
                    }
                    self.last_response = None;
                    self.last_observed_facts =
                        build_local_fallback_checks(corr.sent_payload.subject);
                    self.status = if is_response_rejected_error_code(&code) {
                        AiConsentStatus::ResponseRejected(format!("{code}: {message}"))
                    } else if is_inference_unavailable_error_code(&code) {
                        AiConsentStatus::InferenceUnavailable(format!("{code}: {message}"))
                    } else {
                        AiConsentStatus::Error(format!("{code}: {message}"))
                    };
                    return true;
                }
                let Some(corr) = self.in_flight_box_row.as_ref() else {
                    return false;
                };
                if let Some(ref resp_id) = request_id {
                    if resp_id != &corr.request_id {
                        return false;
                    }
                }
                let Some(corr) = self.in_flight_box_row.take() else {
                    return false;
                };
                if !self.box_row_correlation_still_valid(&corr) {
                    return self.clear_stuck_in_flight_status();
                }
                self.invalidate_box_row_preview();
                self.status = if is_response_rejected_error_code(&code) {
                    AiConsentStatus::ResponseRejected(format!("{code}: {message}"))
                } else if is_inference_unavailable_error_code(&code) {
                    AiConsentStatus::InferenceUnavailable(format!("{code}: {message}"))
                } else {
                    AiConsentStatus::Error(format!("{code}: {message}"))
                };
                true
            }
        }
    }

    fn clear_stuck_in_flight_status(&mut self) -> bool {
        if self.status == AiConsentStatus::InFlight {
            self.status = if self.user_consent.is_granted() {
                AiConsentStatus::TargetChangedNeedsReconfirm
            } else {
                AiConsentStatus::Disabled
            };
            true
        } else {
            false
        }
    }

    fn correlation_still_valid(
        &self,
        corr: &InFlightCorrelation,
        store: Option<&SceneStore>,
    ) -> bool {
        if corr.epochs != self.epochs {
            return false;
        }
        if self.selected_entity != Some(corr.entity_id) {
            return false;
        }
        if evaluate_session_eligibility(
            &self.session,
            &self.operator_perm,
            &self.owner_perm,
            &self.room_exclusivity,
            self.user_consent,
            true,
        )
        .is_err()
        {
            return false;
        }
        if evaluate_subject_eligibility(&self.session, &self.subject_provenance).is_err() {
            return false;
        }
        let Some(s) = store else {
            return false;
        };
        match observe_selected_box(s, corr.entity_id) {
            Ok(obs) => current_subject_version(s, corr.entity_id, obs) == corr.subject_version,
            Err(_) => false,
        }
    }
}
