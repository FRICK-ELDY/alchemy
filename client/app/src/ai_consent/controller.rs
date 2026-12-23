//! Consent lifecycle, generation correlation, and late-response discard controller (s-998).
//!
//! # Guarantees
//! - Default off (`UserAiConsent::NotGranted`), zero child spawns and zero sends until
//!   explicit confirmation passes all 3-party, room-exclusivity, and provenance gates.
//! - Tracks 5 independent monotonic epochs (`operator_epoch`, `member_epoch`, `room_epoch`,
//!   `consent_epoch`, `selection_epoch`) plus `(entity_id, subject_version)` locally on the
//!   client without ever transmitting any of them to `ai-server`.
//! - Any target change after confirmation invalidates the pending snapshot and blocks send.
//! - Any late response arriving after selection A -> B -> A, target mutation, consent
//!   revoke + re-grant, room leave + re-enter, operator switch, or member switch is
//!   strictly discarded.
//! - Revoking consent or crossing any lifecycle boundary stops future sends, requests
//!   cancellation of the in-flight request, and triggers non-blocking child reaping.
//!
//! # Non-guarantees
//! - Retracting data already transmitted before revocation.
//! - Automatic retry on error or timeout.

use alchemy_shared_sim::scene_store::{EntityId, SceneStore};

use super::explain::build_local_fallback_checks;
use super::observe::{
    current_subject_version, observe_selected_box, ApprovedExplainPayload,
    PendingConfirmationSnapshot, QuestionId, SubjectVersion,
};
use super::policy::{
    evaluate_session_eligibility, evaluate_subject_eligibility, AiEligibilityDenyReason,
    OperatorAiPermission, OwnerAiPermission, RoomExclusivity, SubjectProvenance,
    TrustedSessionContext, UserAiConsent,
};
use super::process::{AiProcessCommand, AiTransport, StdioAiTransport};
use super::summary::{build_ui_summary, AiConsentStatus, AiExplanationDisplay, AiUiSummary};

/// Monotonic client-local lifecycle epochs used for strict correlation and late-response discard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ConsentEpochs {
    pub operator_epoch: u64,
    pub member_epoch: u64,
    pub room_epoch: u64,
    pub consent_epoch: u64,
    pub selection_epoch: u64,
    pub edit_permission_epoch: u64,
    pub anchor_epoch: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct InFlightBoxRowCorrelation {
    pub(super) request_id: String,
    pub(super) proposal_id: super::box_row::BoxRowProposalId,
    pub(super) anchor: super::box_row::BoxRowAnchor,
    pub(super) base_scene_rev: u64,
    pub(super) epochs: ConsentEpochs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InFlightCorrelation {
    pub(super) request_id: String,
    pub(super) entity_id: EntityId,
    pub(super) subject_version: SubjectVersion,
    pub(super) epochs: ConsentEpochs,
    pub(super) sent_payload: ApprovedExplainPayload,
}

/// Client-side state machine governing AI consent, pre-send confirmation, and Mock transport.
pub struct AiConsentController {
    pub(super) session: TrustedSessionContext,
    pub(super) operator_perm: OperatorAiPermission,
    pub(super) owner_perm: OwnerAiPermission,
    pub(super) room_exclusivity: RoomExclusivity,
    pub(super) user_consent: UserAiConsent,
    pub(super) can_edit: bool,
    pub(super) current_scene_rev: u64,
    pub(super) box_row_anchor: Option<super::box_row::BoxRowAnchor>,
    pub(super) selected_entity: Option<EntityId>,
    pub(super) subject_provenance: SubjectProvenance,
    pub(super) epochs: ConsentEpochs,
    next_request_seq: u64,
    pub(super) next_plan_seq: u64,
    pub(super) pending_confirmation: Option<PendingConfirmationSnapshot>,
    pub(super) pending_box_row_request: Option<super::box_row::PendingBoxRowRequestSnapshot>,
    pub(super) in_flight: Option<InFlightCorrelation>,
    pub(super) in_flight_box_row: Option<InFlightBoxRowCorrelation>,
    pub(super) box_row_state: super::box_row::BoxRowProposalState,
    pub(super) box_row_preview_mesh: Option<alchemy_client_core::gizmo::GizmoMeshData>,
    pub(super) last_observed_facts: Vec<String>,
    pub(super) last_response: Option<AiExplanationDisplay>,
    pub(super) status: AiConsentStatus,
    pub(super) transport: Box<dyn AiTransport>,
}

impl AiConsentController {
    /// Creates a new controller with consent OFF and no child process spawned.
    pub fn new(transport: Box<dyn AiTransport>) -> Self {
        Self {
            session: TrustedSessionContext::default(),
            operator_perm: OperatorAiPermission::Unset,
            owner_perm: OwnerAiPermission::Unset,
            room_exclusivity: RoomExclusivity::Unverifiable,
            user_consent: UserAiConsent::NotGranted,
            can_edit: false,
            current_scene_rev: 0,
            box_row_anchor: None,
            selected_entity: None,
            subject_provenance: SubjectProvenance::Unknown,
            epochs: ConsentEpochs::default(),
            next_request_seq: 0,
            next_plan_seq: 0,
            pending_confirmation: None,
            pending_box_row_request: None,
            in_flight: None,
            in_flight_box_row: None,
            box_row_state: super::box_row::BoxRowProposalState::Idle,
            box_row_preview_mesh: None,
            last_observed_facts: Vec::new(),
            last_response: None,
            status: AiConsentStatus::Disabled,
            transport,
        }
    }

    /// Creates a production controller wired to the fixed distribution `ai-server` command (if configured).
    pub fn with_default_stdio() -> Self {
        let cmd = AiProcessCommand::from_fixed_env();
        Self::new(Box::new(StdioAiTransport::new(cmd)))
    }

    #[inline]
    pub const fn user_consent(&self) -> UserAiConsent {
        self.user_consent
    }
    #[inline]
    pub fn status(&self) -> &AiConsentStatus {
        &self.status
    }
    #[inline]
    pub fn pending_confirmation(&self) -> Option<&PendingConfirmationSnapshot> {
        self.pending_confirmation.as_ref()
    }
    #[inline]
    pub fn last_response(&self) -> Option<&AiExplanationDisplay> {
        self.last_response.as_ref()
    }
    #[inline]
    pub fn is_in_flight(&self) -> bool {
        self.in_flight.is_some() || self.in_flight_box_row.is_some()
    }
    #[inline]
    pub fn is_process_running(&self) -> bool {
        self.transport.is_running()
    }

    /// Updates trusted session identity and room/garden flags.
    ///
    /// Automatically detects operator switch, member switch, room change, or leaving the room
    /// / entering the garden and revokes/reaps accordingly.
    pub fn update_trusted_context(
        &mut self,
        ctx: TrustedSessionContext,
        operator_perm: OperatorAiPermission,
        owner_perm: OwnerAiPermission,
        room_exclusivity: RoomExclusivity,
    ) {
        let operator_changed = self.session.operator_id != ctx.operator_id;
        let member_changed = self.session.member_sub != ctx.member_sub;
        let room_changed = self.session.room_id != ctx.room_id
            || self.session.world_url != ctx.world_url
            || self.session.in_room != ctx.in_room
            || self.session.in_garden != ctx.in_garden;

        self.session = ctx;
        self.operator_perm = operator_perm;
        self.owner_perm = owner_perm;
        self.room_exclusivity = room_exclusivity;

        if operator_changed || member_changed || room_changed {
            if operator_changed {
                self.epochs.operator_epoch = self.epochs.operator_epoch.wrapping_add(1);
            }
            if member_changed {
                self.epochs.member_epoch = self.epochs.member_epoch.wrapping_add(1);
            }
            if room_changed {
                self.epochs.room_epoch = self.epochs.room_epoch.wrapping_add(1);
            }
            self.revoke_and_reset_all();
        } else if self.user_consent.is_granted() {
            if let Err(reason) = evaluate_session_eligibility(
                &self.session,
                &self.operator_perm,
                &self.owner_perm,
                &self.room_exclusivity,
                self.user_consent,
                true,
            ) {
                // Permission lapsed while in room: revoke consent & bump consent_epoch so
                // re-enabling permissions later can never silently reactivate AI without re-consent.
                self.epochs.consent_epoch = self.epochs.consent_epoch.wrapping_add(1);
                self.user_consent = UserAiConsent::Revoked;
                self.pending_confirmation = None;
                self.pending_box_row_request = None;
                self.invalidate_box_row_preview();
                self.last_observed_facts.clear();
                self.last_response = None;
                self.cancel_and_reap();
                self.status = AiConsentStatus::Denied(reason);
            }
        } else if matches!(self.status, AiConsentStatus::Denied(_))
            && evaluate_session_eligibility(
                &self.session,
                &self.operator_perm,
                &self.owner_perm,
                &self.room_exclusivity,
                self.user_consent,
                false,
            )
            .is_ok()
        {
            // Permissions recovered while consent remains OFF: clear stale Denied status
            // without silently re-enabling consent.
            self.status = AiConsentStatus::Disabled;
        }
    }

    /// Updates the currently selected entity and its trusted provenance.
    ///
    /// Every selection change bumps `selection_epoch` so even A -> B -> A invalidates
    /// any prior confirmation and discards any in-flight late response for A.
    pub fn update_selection(&mut self, entity_id: Option<EntityId>, provenance: SubjectProvenance) {
        let entity_changed = self.selected_entity != entity_id;
        let provenance_changed = self.subject_provenance != provenance;
        if !entity_changed && !provenance_changed {
            return;
        }
        self.selected_entity = entity_id;
        self.subject_provenance = provenance;
        self.epochs.selection_epoch = self.epochs.selection_epoch.wrapping_add(1);
        self.pending_confirmation = None;
        self.last_observed_facts.clear();
        self.last_response = None;
        if let Some(in_flight) = self.in_flight.take() {
            let cancel_id = self.next_opaque_request_id("cancel");
            self.transport.send_cancel(cancel_id, in_flight.request_id);
        }
        if self.user_consent.is_granted() {
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
        }
    }

    /// Explicitly toggles user AI consent ON or OFF.
    ///
    /// Enabling requires all non-user gates (in-room, not garden, operator, world owner,
    /// self-only test room) to pass; otherwise fails closed and spawns nothing.
    /// Disabling immediately stops future sends, cancels in-flight work, and reaps the child.
    pub fn set_user_consent(&mut self, enabled: bool) -> Result<(), AiEligibilityDenyReason> {
        if !enabled {
            self.epochs.consent_epoch = self.epochs.consent_epoch.wrapping_add(1);
            self.user_consent = UserAiConsent::Revoked;
            self.pending_confirmation = None;
            self.pending_box_row_request = None;
            self.invalidate_box_row_preview();
            self.last_observed_facts.clear();
            self.last_response = None;
            self.cancel_and_reap();
            self.status = AiConsentStatus::Disabled;
            return Ok(());
        }

        if let Err(reason) = evaluate_session_eligibility(
            &self.session,
            &self.operator_perm,
            &self.owner_perm,
            &self.room_exclusivity,
            self.user_consent,
            false,
        ) {
            self.status = AiConsentStatus::Denied(reason);
            return Err(reason);
        }

        self.epochs.consent_epoch = self.epochs.consent_epoch.wrapping_add(1);
        self.user_consent = UserAiConsent::Granted {
            consent_epoch: self.epochs.consent_epoch,
        };
        self.pending_confirmation = None;
        self.last_observed_facts.clear();
        self.last_response = None;
        self.status = AiConsentStatus::ReadyToPrepare;
        Ok(())
    }

    /// Handles room leave or re-enter boundary: bumps `room_epoch`, revokes consent, cancels, and reaps.
    pub fn on_room_boundary(&mut self) {
        self.epochs.room_epoch = self.epochs.room_epoch.wrapping_add(1);
        self.revoke_and_reset_all();
    }

    /// Handles member switch or logout: bumps `member_epoch`, revokes consent, cancels, and reaps.
    pub fn on_member_switch(&mut self) {
        self.epochs.member_epoch = self.epochs.member_epoch.wrapping_add(1);
        self.revoke_and_reset_all();
    }

    /// Handles operator switch: bumps `operator_epoch`, revokes consent, cancels, and reaps.
    pub fn on_operator_switch(&mut self) {
        self.epochs.operator_epoch = self.epochs.operator_epoch.wrapping_add(1);
        self.revoke_and_reset_all();
    }

    /// Shuts down the controller on application exit (non-blocking child reap).
    pub fn shutdown(&mut self) {
        self.epochs.room_epoch = self.epochs.room_epoch.wrapping_add(1);
        self.revoke_and_reset_all();
    }

    /// Builds a frozen [`PendingConfirmationSnapshot`] for the currently selected box.
    ///
    /// Does NOT spawn the child process or send any bytes.
    pub fn prepare_confirmation(
        &mut self,
        store: &SceneStore,
        question_id: QuestionId,
    ) -> Result<&PendingConfirmationSnapshot, AiConsentStatus> {
        if self.is_in_flight() {
            return Err(AiConsentStatus::InFlight);
        }
        if let Err(reason) = evaluate_session_eligibility(
            &self.session,
            &self.operator_perm,
            &self.owner_perm,
            &self.room_exclusivity,
            self.user_consent,
            true,
        ) {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::Denied(reason);
            return Err(self.status.clone());
        }

        let Some(entity_id) = self.selected_entity else {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::Denied(AiEligibilityDenyReason::SubjectNotSelected);
            return Err(self.status.clone());
        };

        if let Err(reason) = evaluate_subject_eligibility(&self.session, &self.subject_provenance) {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::Denied(reason);
            return Err(self.status.clone());
        }

        let observed = match observe_selected_box(store, entity_id) {
            Ok(obs) => obs,
            Err(err) => {
                self.pending_confirmation = None;
                self.status = AiConsentStatus::ObserveFailed(err);
                return Err(self.status.clone());
            }
        };

        let snapshot = PendingConfirmationSnapshot {
            entity_id,
            subject_version: current_subject_version(store, entity_id, observed),
            epochs: self.epochs,
            payload: ApprovedExplainPayload {
                question_id,
                subject: observed,
            },
        };
        self.pending_box_row_request = None;
        self.pending_confirmation = Some(snapshot);
        self.status = AiConsentStatus::AwaitingConfirmation;
        // Safe because we just assigned `Some(snapshot)` above.
        match self.pending_confirmation.as_ref() {
            Some(s) => Ok(s),
            None => Err(AiConsentStatus::Error("snapshot missing".into())),
        }
    }

    /// Re-validates all gates and subject version against `store`, then sends the exact
    /// frozen payload from [`PendingConfirmationSnapshot`] to the local Mock transport.
    pub fn confirm_and_send(&mut self, store: &SceneStore) -> Result<String, AiConsentStatus> {
        if self.is_in_flight() {
            return Err(AiConsentStatus::InFlight);
        }
        if let Err(reason) = evaluate_session_eligibility(
            &self.session,
            &self.operator_perm,
            &self.owner_perm,
            &self.room_exclusivity,
            self.user_consent,
            true,
        ) {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::Denied(reason);
            return Err(self.status.clone());
        }

        if let Err(reason) = evaluate_subject_eligibility(&self.session, &self.subject_provenance) {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::Denied(reason);
            return Err(self.status.clone());
        }

        let Some(snapshot) = self.pending_confirmation else {
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
            return Err(self.status.clone());
        };

        // Target, epochs, or live box observation changed since preview -> stop send and require new confirmation.
        if snapshot.epochs != self.epochs || self.selected_entity != Some(snapshot.entity_id) {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
            return Err(self.status.clone());
        }

        let current_obs = match observe_selected_box(store, snapshot.entity_id) {
            Ok(obs) => obs,
            Err(_) => {
                self.pending_confirmation = None;
                self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
                return Err(self.status.clone());
            }
        };
        let current_ver = current_subject_version(store, snapshot.entity_id, current_obs);
        if current_ver != snapshot.subject_version {
            self.pending_confirmation = None;
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
            return Err(self.status.clone());
        }

        let request_id = self.next_opaque_request_id("req");
        if let Err(err) = self
            .transport
            .send_explain(request_id.clone(), snapshot.payload)
        {
            self.last_observed_facts = build_local_fallback_checks(snapshot.payload.subject);
            self.last_response = None;
            self.status = AiConsentStatus::InferenceUnavailable(err);
            return Err(self.status.clone());
        }

        self.pending_confirmation = None;
        self.last_observed_facts.clear();
        self.last_response = None;
        self.in_flight = Some(InFlightCorrelation {
            request_id: request_id.clone(),
            entity_id: snapshot.entity_id,
            subject_version: snapshot.subject_version,
            epochs: snapshot.epochs,
            sent_payload: snapshot.payload,
        });
        self.status = AiConsentStatus::InFlight;
        Ok(request_id)
    }

    /// Builds a read-only summary struct for `DashState` Room → AI rendering.
    pub fn ui_summary(&self) -> AiUiSummary {
        build_ui_summary(
            self.user_consent.is_granted(),
            &self.status,
            self.pending_confirmation.as_ref(),
            self.pending_box_row_request.as_ref(),
            self.box_row_anchor,
            &self.box_row_state,
            self.can_edit,
            self.is_in_flight(),
            &self.last_observed_facts,
            self.last_response.as_ref(),
        )
    }

    fn revoke_and_reset_all(&mut self) {
        self.epochs.consent_epoch = self.epochs.consent_epoch.wrapping_add(1);
        self.user_consent = UserAiConsent::NotGranted;
        self.pending_confirmation = None;
        self.pending_box_row_request = None;
        self.reset_box_row_state();
        self.last_observed_facts.clear();
        self.last_response = None;
        self.cancel_and_reap();
        self.status = AiConsentStatus::Disabled;
    }
    fn cancel_and_reap(&mut self) {
        if let Some(in_flight) = self.in_flight.take() {
            let id = self.next_opaque_request_id("cancel");
            self.transport.send_cancel(id, in_flight.request_id);
        }
        if let Some(in_flight) = self.in_flight_box_row.take() {
            let id = self.next_opaque_request_id("cancel");
            self.transport.send_cancel(id, in_flight.request_id);
        }
        self.transport.shutdown();
    }

    pub(super) fn next_opaque_request_id(&mut self, prefix: &str) -> String {
        self.next_request_seq = self.next_request_seq.wrapping_add(1);
        format!("{prefix}-{}", self.next_request_seq)
    }
}
