//! Test suite for Optional-Profile AI selection consent and local Mock transport (s-998).

mod explain_selected_box;
mod gates_and_wire;
mod lifecycle_and_process;
mod physics_projection_parity;
mod preview_box_row;
mod wire_tests;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    ApplyOutcome, ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};

pub(super) use super::box_row::{
    encode_propose_box_row_request, BoxRowProposalId, BoxRowProposalState, ValidatedBoxRowSpec,
    BOX_ROW_COLOR_RED, BOX_ROW_HALF_EXTENT_M,
};
pub(super) use super::box_row_flow::BoxRowApproveError;
pub(super) use super::controller::AiConsentController;
pub(super) use super::explain::ExplanationVerdict;
pub(super) use super::observe::{
    observe_selected_box, subject_scope_has_imported_asset, ApprovedExplainPayload,
    BoxObserveError, ObservedBoxSubject, ObservedCollider, ObservedRigidBodyScope, ObservedShape,
    QuestionId,
};
pub(super) use super::policy::{
    AiEligibilityDenyReason, OperatorAiPermission, OwnerAiPermission, RoomExclusivity,
    SubjectProvenance, TrustedSessionContext,
};
pub(super) use super::process::{
    AiProcessCommand, AiTransport, AiTransportEvent, StdioAiTransport,
};
pub(super) use super::summary::AiConsentStatus;
pub(super) use super::wire::{
    encode_explain_request, AiServerResponse, ExplanationBackend, ExplanationCandidateId,
};

#[derive(Default)]
pub(super) struct RecordedTransportState {
    pub(super) spawn_count: usize,
    pub(super) running: bool,
    pub(super) sent_explain_frames: Vec<(String, Vec<u8>)>,
    pub(super) sent_box_row_frames: Vec<(String, Vec<u8>)>,
    pub(super) sent_cancels: Vec<(String, String)>,
    pub(super) shutdown_count: usize,
    pub(super) incoming: VecDeque<AiTransportEvent>,
}

pub(super) struct StubTransport {
    pub(super) state: Arc<Mutex<RecordedTransportState>>,
}

impl StubTransport {
    pub(super) fn pair() -> (Box<dyn AiTransport>, Arc<Mutex<RecordedTransportState>>) {
        let state = Arc::new(Mutex::new(RecordedTransportState::default()));
        (
            Box::new(Self {
                state: Arc::clone(&state),
            }),
            state,
        )
    }
}

impl AiTransport for StubTransport {
    fn send_explain(
        &mut self,
        request_id: String,
        payload: ApprovedExplainPayload,
    ) -> Result<(), String> {
        let json = encode_explain_request(&request_id, &payload).map_err(|e| e.to_string())?;
        let mut st = self
            .state
            .lock()
            .map_err(|_| "stub lock poisoned".to_string())?;
        if !st.running {
            st.running = true;
            st.spawn_count += 1;
        }
        st.sent_explain_frames.push((request_id, json));
        Ok(())
    }

    fn send_propose_box_row(
        &mut self,
        request_id: String,
        proposal_id: BoxRowProposalId,
    ) -> Result<(), String> {
        let json =
            encode_propose_box_row_request(&request_id, proposal_id).map_err(|e| e.to_string())?;
        let mut st = self
            .state
            .lock()
            .map_err(|_| "stub lock poisoned".to_string())?;
        if !st.running {
            st.running = true;
            st.spawn_count += 1;
        }
        st.sent_box_row_frames.push((request_id, json));
        Ok(())
    }

    fn send_cancel(&mut self, cancel_request_id: String, target_request_id: String) {
        if let Ok(mut st) = self.state.lock() {
            st.sent_cancels.push((cancel_request_id, target_request_id));
        }
    }

    fn shutdown(&mut self) {
        if let Ok(mut st) = self.state.lock() {
            st.shutdown_count += 1;
            st.running = false;
        }
    }

    fn try_recv_event(&mut self) -> Option<AiTransportEvent> {
        self.state.lock().ok()?.incoming.pop_front()
    }

    fn is_running(&self) -> bool {
        self.state.lock().map(|st| st.running).unwrap_or(false)
    }
}

pub(super) fn full_trusted_context() -> (
    TrustedSessionContext,
    OperatorAiPermission,
    OwnerAiPermission,
    RoomExclusivity,
) {
    let ctx = TrustedSessionContext {
        operator_id: Some("op-test-canary-01".into()),
        world_url: Some("https://world.example.test".into()),
        room_id: Some("room-private-canary-99".into()),
        member_sub: Some("user-self-canary-42".into()),
        in_room: true,
        in_garden: false,
    };
    let op_perm = OperatorAiPermission::Allowed {
        operator_id: "op-test-canary-01".into(),
    };
    let owner_perm = OwnerAiPermission::Allowed {
        operator_id: "op-test-canary-01".into(),
        world_url: "https://world.example.test".into(),
        room_id: "room-private-canary-99".into(),
        owner_sub: "user-self-canary-42".into(),
    };
    let room_excl = RoomExclusivity::SelfOnlyPrivate {
        world_url: "https://world.example.test".into(),
        room_id: "room-private-canary-99".into(),
        owner_sub: "user-self-canary-42".into(),
        trusted_test_room: true,
    };
    (ctx, op_perm, owner_perm, room_excl)
}

pub(super) fn self_provenance() -> SubjectProvenance {
    SubjectProvenance::SelfCreatedTestBox {
        creator_sub: "user-self-canary-42".into(),
    }
}

pub(super) fn ts(lamport: u64) -> OpTimestamp {
    OpTimestamp {
        lamport,
        actor_id: 1,
    }
}

pub(super) fn apply_op(store: &mut SceneStore, op: CrdtOp) -> Result<(), String> {
    match store.apply(op) {
        ApplyOutcome::Applied | ApplyOutcome::AppliedAsReparent => Ok(()),
        other => Err(format!("SceneStore::apply failed: {other:?}")),
    }
}

pub(super) fn make_test_box_scene(
    with_collider: bool,
    with_self_rb: bool,
    with_parent_rb: bool,
) -> Result<(SceneStore, EntityId, EntityId), String> {
    let mut store = SceneStore::new();
    let mut tick = 1u64;

    let parent_id: EntityId = 10;
    let box_id: EntityId = 20;
    let sibling_id: EntityId = 30;

    apply_op(
        &mut store,
        CrdtOp::SpawnNode {
            ts: ts(tick),
            node: parent_id,
            parent: None,
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::SetProperty {
            ts: ts(tick),
            node: parent_id,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"SECRET_PARENT_NAME_CANARY".to_vec()),
        },
    )?;
    tick += 1;

    if with_parent_rb {
        apply_op(
            &mut store,
            CrdtOp::AttachComponent {
                ts: ts(tick),
                component_id: 100 as ComponentId,
                owner: parent_id,
                kind: ComponentKind::RigidBody,
            },
        )?;
        tick += 1;
    }

    apply_op(
        &mut store,
        CrdtOp::SpawnNode {
            ts: ts(tick),
            node: box_id,
            parent: Some(parent_id),
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::SetProperty {
            ts: ts(tick),
            node: box_id,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"SECRET_BOX_NAME_CANARY".to_vec()),
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::SetProperty {
            ts: ts(tick),
            node: box_id,
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(b"user-self-canary-42".to_vec()),
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(tick),
            component_id: 200,
            owner: box_id,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    tick += 1;

    if with_collider {
        apply_op(
            &mut store,
            CrdtOp::AttachComponent {
                ts: ts(tick),
                component_id: 201,
                owner: box_id,
                kind: ComponentKind::BoxCollider,
            },
        )?;
        tick += 1;
    }

    if with_self_rb {
        apply_op(
            &mut store,
            CrdtOp::AttachComponent {
                ts: ts(tick),
                component_id: 202,
                owner: box_id,
                kind: ComponentKind::RigidBody,
            },
        )?;
        tick += 1;
    }

    // Sibling slot with secret name and asset URI canary that must NEVER be transmitted.
    apply_op(
        &mut store,
        CrdtOp::SpawnNode {
            ts: ts(tick),
            node: sibling_id,
            parent: Some(parent_id),
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::SetProperty {
            ts: ts(tick),
            node: sibling_id,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"SECRET_OTHER_SLOT_CANARY".to_vec()),
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(tick),
            component_id: 300,
            owner: sibling_id,
            kind: ComponentKind::StaticMesh,
        },
    )?;
    tick += 1;
    apply_op(
        &mut store,
        CrdtOp::SetComponentProperty {
            ts: ts(tick),
            component_id: 300,
            prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
            value: PropValue::Bytes(b"alch://assets.example.test/blobs/secret-uri-canary".to_vec()),
        },
    )?;

    Ok((store, box_id, sibling_id))
}
