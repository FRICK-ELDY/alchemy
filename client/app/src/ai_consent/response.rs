//! Non-blocking transport polling and strict late-response correlation checks (s-998).
//!
//! # Guarantees
//! - Proactively invalidates both pending confirmation snapshots and in-flight requests
//!   if the selected box mutates (never leaves UI stuck in `InFlight`).
//! - Accepts a response **only** when `request_id`, all 5 monotonic lifecycle epochs,
//!   selected `entity_id`, live `SubjectVersion`, 3-party permissions, room exclusivity,
//!   and subject provenance all still match; otherwise discards fail-closed.
//! - Reaps broken child processes via `transport.shutdown()` on `TransportError`.
//!
//! # Non-guarantees
//! - Automatic retries on transport or worker errors.

use alchemy_shared_sim::scene_store::SceneStore;

use super::controller::{AiConsentController, InFlightCorrelation};
use super::observe::{current_subject_version, observe_selected_box};
use super::policy::{evaluate_session_eligibility, evaluate_subject_eligibility};
use super::process::AiTransportEvent;
use super::summary::{AiConsentStatus, AiExplanationDisplay};
use super::wire::AiServerResponse;

impl AiConsentController {
    /// Drains non-blocking transport events and enforces strict correlation & subject-version checks.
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

        while let Some(event) = self.transport.try_recv_event() {
            match event {
                AiTransportEvent::Response(resp) => {
                    if self.handle_response(resp, store) {
                        changed = true;
                    }
                }
                AiTransportEvent::TransportError(msg) => {
                    // Reap broken child process immediately on wire/framing error.
                    self.transport.shutdown();
                    if self.in_flight.take().is_some() {
                        self.status = AiConsentStatus::Error(msg);
                        changed = true;
                    }
                }
                AiTransportEvent::ProcessExited => {
                    if self.in_flight.take().is_some() && self.user_consent.is_granted() {
                        self.status = AiConsentStatus::Error(
                            "local AI mock process exited before responding".into(),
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
                mock,
                slow,
                summary,
                checks,
            } => {
                let Some(corr) = self.in_flight.as_ref() else {
                    return false;
                };
                if corr.request_id != request_id {
                    return false;
                }
                let corr = match self.in_flight.take() {
                    Some(c) => c,
                    None => return false,
                };
                if !self.correlation_still_valid(&corr, store) {
                    return self.clear_stuck_in_flight_status();
                }
                self.last_response = Some(AiExplanationDisplay {
                    observed_payload: corr.sent_payload,
                    candidate_id,
                    mock,
                    slow,
                    summary,
                    checks,
                });
                self.status = AiConsentStatus::Completed;
                true
            }
            AiServerResponse::Error {
                request_id,
                code,
                message,
            } => {
                let Some(corr) = self.in_flight.as_ref() else {
                    return false;
                };
                // Accept both request-correlated errors and protocol-level errors without request_id
                // (`request_id: None`), so an unparseable/protocol error never leaves UI stuck InFlight.
                if let Some(ref resp_id) = request_id {
                    if resp_id != &corr.request_id {
                        return false;
                    }
                }
                let corr = match self.in_flight.take() {
                    Some(c) => c,
                    None => return false,
                };
                if !self.correlation_still_valid(&corr, store) {
                    return self.clear_stuck_in_flight_status();
                }
                self.status = AiConsentStatus::Error(format!("{code}: {message}"));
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
