//! Controller lifecycle for s-1002 red 3-box row consultation, local preview, approval, and host commit tracking.
//!
//! # Guarantees
//! - Never transmits the user's local anchor point or room identity to `ai-server`.
//! - Invalidates pending box-row requests and local previews on consent revoke, room leave/re-enter,
//!   operator/member switch, edit permission change, scene version change, anchor change, or regeneration.
//! - Prevents duplicate `EditSpawnPrefab` emission on double-click by consuming the preview atomically
//!   before returning the Prefab for normal user-signed publication.
//! - Never displays "confirmed" until a host-verified `EditCommit` accepts the matching `op_id`;
//!   never auto-retries on unknown host outcome.
//!
//! # Non-guarantees
//! - Automatic rollback of already-published edit proposals or automatic Save.

use alchemy_client_core::gizmo::GizmoMeshData;
use alchemy_protocol::{edit_op::Op, EditCommit, EditSpawnPrefab};

use super::box_row::{
    build_box_row_spawn_prefab, BoxRowAnchor, BoxRowProposalId, BoxRowProposalState,
    PendingBoxRowRequestSnapshot, ValidatedBoxRowPlan, BOX_ROW_COUNT, LOCAL_EID_BOX_1,
    LOCAL_EID_BOX_2, LOCAL_EID_BOX_3,
};
use super::controller::{AiConsentController, InFlightBoxRowCorrelation};
use super::policy::evaluate_session_eligibility;
use super::summary::AiConsentStatus;

/// Fail-closed reasons why an active box-row preview cannot be approved into an `EditSpawnPrefab`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxRowApproveError {
    SessionNotEligible,
    EditPermissionDenied,
    NoActivePreview,
    AlreadySubmitted,
    StalePreview,
    PrefabValidationFailed,
}

impl AiConsentController {
    /// Updates local edit permission and current host scene revision (`base_scene_rev`).
    ///
    /// Any transition in `can_edit` bumps `edit_permission_epoch` and invalidates prior previews.
    /// Any change in `scene_rev` invalidates prior previews so stale scene versions cannot apply.
    pub fn update_edit_context(&mut self, can_edit: bool, scene_rev: u64) {
        if self.can_edit != can_edit {
            self.can_edit = can_edit;
            self.epochs.edit_permission_epoch = self.epochs.edit_permission_epoch.wrapping_add(1);
            self.pending_box_row_request = None;
            self.invalidate_box_row_preview();
            if let Some(in_flight) = self.in_flight_box_row.take() {
                let cancel_id = self.next_opaque_request_id("cancel");
                self.transport.send_cancel(cancel_id, in_flight.request_id);
            }
        }
        if self.current_scene_rev != scene_rev {
            self.current_scene_rev = scene_rev;
            if let BoxRowProposalState::Previewing(ref preview) = self.box_row_state {
                if preview.base_scene_rev != scene_rev {
                    self.invalidate_box_row_preview();
                    if self.user_consent.is_granted() {
                        self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
                    }
                }
            }
        }
    }

    /// Sets the client-local anchor point for box-row placement.
    ///
    /// Changing the anchor bumps `anchor_epoch`, cancels any in-flight box-row consultation,
    /// and invalidates any existing preview or prior approval.
    pub fn set_box_row_anchor(&mut self, position: [f64; 3]) -> Result<BoxRowAnchor, &'static str> {
        let anchor = BoxRowAnchor::new(position)?;
        if self.box_row_anchor != Some(anchor) {
            self.box_row_anchor = Some(anchor);
            self.epochs.anchor_epoch = self.epochs.anchor_epoch.wrapping_add(1);
            self.pending_box_row_request = None;
            self.invalidate_box_row_preview();
            if let Some(in_flight) = self.in_flight_box_row.take() {
                let cancel_id = self.next_opaque_request_id("cancel");
                self.transport.send_cancel(cancel_id, in_flight.request_id);
            }
        }
        Ok(anchor)
    }

    /// Current client-local box-row anchor, if set.
    #[inline]
    pub const fn box_row_anchor(&self) -> Option<BoxRowAnchor> {
        self.box_row_anchor
    }

    /// Current box-row proposal / preview / host-confirmation state.
    #[inline]
    pub fn box_row_state(&self) -> &BoxRowProposalState {
        &self.box_row_state
    }

    /// Active pre-send confirmation snapshot for box-row consultation, if any.
    #[inline]
    pub fn pending_box_row_request(&self) -> Option<&PendingBoxRowRequestSnapshot> {
        self.pending_box_row_request.as_ref()
    }

    /// Builds a frozen pre-send confirmation snapshot for `propose_box_row` without spawning or sending.
    ///
    /// Regeneration invalidates any prior box-row preview immediately.
    pub fn prepare_box_row_confirmation(
        &mut self,
        proposal_id: BoxRowProposalId,
    ) -> Result<&PendingBoxRowRequestSnapshot, AiConsentStatus> {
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
            self.pending_box_row_request = None;
            self.status = AiConsentStatus::Denied(reason);
            return Err(self.status.clone());
        }
        let Some(anchor) = self.box_row_anchor else {
            self.pending_box_row_request = None;
            self.status = AiConsentStatus::Error("Box-row anchor point is not set".into());
            return Err(self.status.clone());
        };

        // Regeneration invalidates any previous preview & explain snapshot.
        self.pending_confirmation = None;
        self.invalidate_box_row_preview();

        self.pending_box_row_request = Some(PendingBoxRowRequestSnapshot {
            proposal_id,
            anchor,
            base_scene_rev: self.current_scene_rev,
            epochs: self.epochs,
        });
        self.status = AiConsentStatus::AwaitingConfirmation;
        match self.pending_box_row_request.as_ref() {
            Some(snap) => Ok(snap),
            None => Err(AiConsentStatus::Error("box-row snapshot missing".into())),
        }
    }

    /// Re-validates gates and epochs, then sends only the fixed `proposal_id` to `ai-server`.
    pub fn confirm_and_send_box_row(&mut self) -> Result<String, AiConsentStatus> {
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
            self.pending_box_row_request = None;
            self.status = AiConsentStatus::Denied(reason);
            return Err(self.status.clone());
        }

        let Some(snapshot) = self.pending_box_row_request else {
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
            return Err(self.status.clone());
        };
        if snapshot.epochs != self.epochs
            || self.box_row_anchor != Some(snapshot.anchor)
            || snapshot.base_scene_rev != self.current_scene_rev
        {
            self.pending_box_row_request = None;
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
            return Err(self.status.clone());
        }

        let request_id = self.next_opaque_request_id("req");
        if let Err(err) = self
            .transport
            .send_propose_box_row(request_id.clone(), snapshot.proposal_id)
        {
            self.status = AiConsentStatus::InferenceUnavailable(err);
            return Err(self.status.clone());
        }

        self.pending_box_row_request = None;
        self.invalidate_box_row_preview();
        self.in_flight_box_row = Some(InFlightBoxRowCorrelation {
            request_id: request_id.clone(),
            proposal_id: snapshot.proposal_id,
            anchor: snapshot.anchor,
            base_scene_rev: snapshot.base_scene_rev,
            epochs: snapshot.epochs,
        });
        self.status = AiConsentStatus::InFlight;
        Ok(request_id)
    }

    /// Discards the active local preview with zero shared scene / physics / Undo / Save side effects.
    pub fn discard_box_row_preview(&mut self) -> bool {
        let had_preview = matches!(self.box_row_state, BoxRowProposalState::Previewing(_))
            || self.pending_box_row_request.is_some();
        self.pending_box_row_request = None;
        self.invalidate_box_row_preview();
        if had_preview && self.user_consent.is_granted() {
            self.status = AiConsentStatus::ReadyToPrepare;
        }
        had_preview
    }

    /// Explicitly approves the active local preview and builds a single atomic [`EditSpawnPrefab`]
    /// from the exact same [`ValidatedBoxRowPlan`] shown in preview.
    ///
    /// Consumes the preview immediately so double-clicks can never emit a second proposal.
    pub fn approve_box_row_for_publish(
        &mut self,
    ) -> Result<(EditSpawnPrefab, ValidatedBoxRowPlan, u64), BoxRowApproveError> {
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
            self.invalidate_box_row_preview();
            return Err(BoxRowApproveError::SessionNotEligible);
        }
        if !self.can_edit {
            self.invalidate_box_row_preview();
            return Err(BoxRowApproveError::EditPermissionDenied);
        }

        let BoxRowProposalState::Previewing(ref mut preview) = self.box_row_state else {
            return match self.box_row_state {
                BoxRowProposalState::SubmittedAwaitingHost { .. } => {
                    Err(BoxRowApproveError::AlreadySubmitted)
                }
                _ => Err(BoxRowApproveError::NoActivePreview),
            };
        };

        if preview.consumed {
            return Err(BoxRowApproveError::AlreadySubmitted);
        }
        if preview.epochs != self.epochs
            || self.box_row_anchor != Some(preview.plan.anchor)
            || preview.base_scene_rev != self.current_scene_rev
        {
            self.invalidate_box_row_preview();
            self.status = AiConsentStatus::TargetChangedNeedsReconfirm;
            return Err(BoxRowApproveError::StalePreview);
        }

        // Consume BEFORE returning so a second click can never issue another EditSpawnPrefab.
        preview.consumed = true;
        let plan = preview.plan.clone();
        let base_scene_rev = preview.base_scene_rev;
        let creator_sub = self.session.member_sub.as_deref();
        let Some(prefab) = build_box_row_spawn_prefab(&plan, creator_sub) else {
            self.invalidate_box_row_preview();
            return Err(BoxRowApproveError::PrefabValidationFailed);
        };
        self.box_row_preview_mesh = None;
        Ok((prefab, plan, base_scene_rev))
    }

    /// Clears a consumed preview when local signing/publish failed before any proposal was emitted,
    /// preventing the UI from getting stuck in a consumed preview state.
    pub fn mark_box_row_submit_failed(&mut self, reason: &str) {
        self.box_row_state = BoxRowProposalState::Idle;
        self.box_row_preview_mesh = None;
        self.status = AiConsentStatus::Error(reason.into());
    }

    /// Transitions the consumed preview into `SubmittedAwaitingHost` after the normal signed
    /// `EditProposal` has been published on `…/edit`.
    pub fn mark_box_row_submitted(
        &mut self,
        op_id: u64,
        plan: ValidatedBoxRowPlan,
        base_scene_rev: u64,
    ) {
        let plan_id = plan.plan_id;
        self.box_row_preview_mesh = None;
        self.box_row_state = BoxRowProposalState::SubmittedAwaitingHost {
            op_id,
            plan_id,
            room_epoch: self.epochs.room_epoch,
            base_scene_rev,
            submitted_at: std::time::Instant::now(),
            plan,
        };
        self.status = AiConsentStatus::ProposalSubmittedAwaitingHost { op_id };
    }

    /// Records that a submitted proposal's host outcome is unknown (timeout / disconnect).
    ///
    /// Never auto-retries; directs the user to sync scene state before deciding next steps.
    pub fn mark_box_row_outcome_unknown(&mut self, op_id: u64) -> bool {
        let (plan_id, room_epoch) = match self.box_row_state {
            BoxRowProposalState::SubmittedAwaitingHost {
                op_id: active_op,
                plan_id,
                room_epoch,
                ..
            } if active_op == op_id => (plan_id, room_epoch),
            _ => return false,
        };
        self.box_row_state = BoxRowProposalState::OutcomeUnknownNeedsSync {
            op_id,
            plan_id,
            room_epoch,
        };
        self.status = AiConsentStatus::ProposalOutcomeUnknown { op_id };
        true
    }

    /// Checks whether an awaiting host commit has timed out or lost bus connectivity,
    /// transitioning to `OutcomeUnknownNeedsSync` without auto-retrying.
    pub fn poll_box_row_host_timeout(&mut self, bus_connected: bool) -> bool {
        const HOST_COMMIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
        let timed_out_op = match self.box_row_state {
            BoxRowProposalState::SubmittedAwaitingHost {
                op_id,
                submitted_at,
                ..
            } if !bus_connected || submitted_at.elapsed() >= HOST_COMMIT_TIMEOUT => Some(op_id),
            _ => None,
        };
        timed_out_op.is_some_and(|op_id| self.mark_box_row_outcome_unknown(op_id))
    }

    /// Reconciles a host-verified `EditCommit` against an awaiting or unknown-outcome box-row proposal.
    pub fn reconcile_box_row_commit(&mut self, commit: &EditCommit) -> bool {
        let matches_op = match self.box_row_state {
            BoxRowProposalState::SubmittedAwaitingHost {
                op_id, room_epoch, ..
            }
            | BoxRowProposalState::OutcomeUnknownNeedsSync {
                op_id, room_epoch, ..
            } => op_id == commit.op_id && room_epoch == self.epochs.room_epoch,
            _ => false,
        };
        if !matches_op {
            return false;
        }
        if commit.accepted {
            let (root_id, box_ids) = extract_box_row_commit_ids(commit);
            self.box_row_state = BoxRowProposalState::Confirmed {
                op_id: commit.op_id,
                root_entity_id: root_id,
                box_entity_ids: box_ids,
                scene_rev: commit.scene_rev,
            };
            self.status = AiConsentStatus::ProposalConfirmed {
                op_id: commit.op_id,
                scene_rev: commit.scene_rev,
            };
        } else {
            self.box_row_state = BoxRowProposalState::Rejected {
                op_id: commit.op_id,
                reject_reason: commit.reject_reason,
            };
            self.status = AiConsentStatus::ProposalRejected {
                op_id: commit.op_id,
                reject_reason: commit.reject_reason,
            };
        }
        true
    }

    /// Returns a cached local-only 3D preview [`GizmoMeshData`] reference iff a preview is active
    /// (zero per-frame allocations on the render hot path).
    pub fn preview_box_row_gizmo_mesh(&self) -> Option<&GizmoMeshData> {
        match &self.box_row_state {
            BoxRowProposalState::Previewing(preview) if !preview.consumed => {
                self.box_row_preview_mesh.as_ref()
            }
            _ => None,
        }
    }

    pub(super) fn invalidate_box_row_preview(&mut self) {
        if matches!(self.box_row_state, BoxRowProposalState::Previewing(_)) {
            self.box_row_state = BoxRowProposalState::Idle;
        }
        self.box_row_preview_mesh = None;
    }

    pub(super) fn reset_box_row_state(&mut self) {
        self.box_row_state = BoxRowProposalState::Idle;
        self.box_row_preview_mesh = None;
    }

    pub(super) fn box_row_correlation_still_valid(&self, corr: &InFlightBoxRowCorrelation) -> bool {
        if corr.epochs != self.epochs {
            return false;
        }
        if self.box_row_anchor != Some(corr.anchor) {
            return false;
        }
        if corr.base_scene_rev != self.current_scene_rev {
            return false;
        }
        evaluate_session_eligibility(
            &self.session,
            &self.operator_perm,
            &self.owner_perm,
            &self.room_exclusivity,
            self.user_consent,
            true,
        )
        .is_ok()
    }
}

fn extract_box_row_commit_ids(commit: &EditCommit) -> (u32, [u32; BOX_ROW_COUNT]) {
    let Some(Op::SpawnPrefab(ref sp)) = commit.ops.first().and_then(|o| o.op.as_ref()) else {
        return (0, [0; BOX_ROW_COUNT]);
    };
    let find_new = |old_id: u32| -> u32 {
        sp.entity_remap
            .iter()
            .find(|m| m.old_entity_id == old_id)
            .map(|m| m.new_entity_id)
            .unwrap_or(0)
    };
    (
        sp.new_root_entity_id,
        [
            find_new(LOCAL_EID_BOX_1),
            find_new(LOCAL_EID_BOX_2),
            find_new(LOCAL_EID_BOX_3),
        ],
    )
}
