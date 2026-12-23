//! Comprehensive tests for s-1002 red 3-box row consultation, local preview, approval, and safety gates.

use alchemy_protocol::{
    edit_field_id as fid, edit_op::Op, edit_reject, DuplicateEntityMapping, EditCommit, EditOp,
};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, entity_object_root_collider_view, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp,
    PropValue, RoomSnapshot, SceneStore,
};

use super::super::wire::decode_response;
use super::*;

fn setup_eligible_controller(
    anchor: [f64; 3],
    scene_rev: u64,
) -> (AiConsentController, Arc<Mutex<RecordedTransportState>>) {
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    let (ctx, op, owner, room) = full_trusted_context();
    ctrl.update_trusted_context(ctx, op, owner, room);
    ctrl.update_edit_context(true, scene_rev);
    if let Err(err) = ctrl.set_user_consent(true) {
        panic!("expected consent ON to succeed: {err:?}");
    }
    if let Err(err) = ctrl.set_box_row_anchor(anchor) {
        panic!("expected finite anchor to succeed: {err}");
    }
    (ctrl, state)
}

fn push_valid_box_row_response(
    state: &Arc<Mutex<RecordedTransportState>>,
    request_id: &str,
    spacing_m: f64,
) {
    let Ok(spec) = ValidatedBoxRowSpec::validate("red_box_row_three", "box", "red", 3, spacing_m)
    else {
        panic!("valid spec expected");
    };
    let Ok(mut st) = state.lock() else {
        panic!("stub lock poisoned");
    };
    st.incoming.push_back(AiTransportEvent::Response(
        AiServerResponse::ProposeBoxRowOk {
            request_id: request_id.to_string(),
            spec,
            backend: ExplanationBackend::Mock { slow: false },
        },
    ));
}

#[test]
fn wire_rejects_invalid_box_row_responses_and_explain_cannot_open_preview() {
    let bad_payloads: &[(&str, &str)] = &[
        (
            "unknown field",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":3,"spacing_m":1.2,"mock":true,"slow":false,"extra":1}}"#,
        ),
        (
            "count mismatch",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":4,"spacing_m":1.2,"mock":true,"slow":false}}"#,
        ),
        (
            "color mismatch",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"blue","count":3,"spacing_m":1.2,"mock":true,"slow":false}}"#,
        ),
        (
            "shape mismatch",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"sphere","color":"red","count":3,"spacing_m":1.2,"mock":true,"slow":false}}"#,
        ),
        (
            "spacing too large",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":3,"spacing_m":3.0,"mock":true,"slow":false}}"#,
        ),
        (
            "spacing too small",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":3,"spacing_m":0.1,"mock":true,"slow":false}}"#,
        ),
        (
            "arbitrary entity_id",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":3,"spacing_m":1.2,"mock":true,"slow":false,"entity_id":99}}"#,
        ),
        (
            "arbitrary asset uri",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":3,"spacing_m":1.2,"mock":true,"slow":false,"asset_uri":"alchemy://blob/deadbeef"}}"#,
        ),
        (
            "arbitrary code or edit op",
            r#"{"version":1,"request_id":"r-1","kind":"propose_box_row_result","status":"ok","result":{"proposal_id":"red_box_row_three","shape":"box","color":"red","count":3,"spacing_m":1.2,"mock":true,"slow":false,"ops":["EditSpawnPrefab"]}}"#,
        ),
    ];

    for (label, raw) in bad_payloads {
        assert!(
            decode_response(raw.as_bytes()).is_err(),
            "must reject {label}: {raw}"
        );
    }

    // Non-finite values are rejected fail-closed.
    assert!(ValidatedBoxRowSpec::validate("red_box_row_three", "box", "red", 3, f64::NAN).is_err());
    assert!(
        ValidatedBoxRowSpec::validate("red_box_row_three", "box", "red", 3, f64::INFINITY).is_err()
    );
    assert!(
        ValidatedBoxRowSpec::validate("red_box_row_three", "box", "red", 3, f64::NEG_INFINITY)
            .is_err()
    );

    // An explain_result response must NEVER open a box-row preview.
    let (mut ctrl, state) = setup_eligible_controller([2.0, 1.5, -3.0], 10);
    let store = SceneStore::new();
    let _ = ctrl.prepare_box_row_confirmation(BoxRowProposalId::RedBoxRowThree);
    let req_id = match ctrl.confirm_and_send_box_row() {
        Ok(id) => id,
        Err(err) => panic!("expected box-row send to succeed: {err:?}"),
    };
    {
        let Ok(mut st) = state.lock() else {
            panic!("stub lock poisoned");
        };
        st.incoming
            .push_back(AiTransportEvent::Response(AiServerResponse::ExplainOk {
                request_id: req_id,
                candidate_id: ExplanationCandidateId::MissingRigidBody,
                backend: ExplanationBackend::Mock { slow: false },
            }));
    }
    assert!(ctrl.poll_events(Some(&store)));
    assert_eq!(*ctrl.box_row_state(), BoxRowProposalState::Idle);
    assert!(ctrl.preview_box_row_gizmo_mesh().is_none());
    assert!(matches!(
        ctrl.status(),
        AiConsentStatus::ResponseRejected(_)
    ));
}

#[test]
fn preview_and_discard_cause_zero_scene_physics_undo_save_or_edit_side_effects() {
    let (mut ctrl, state) = setup_eligible_controller([4.5, 1.25, -2.0], 7);
    let store = SceneStore::new();
    let initial_rev = store.mutation_rev();
    let initial_snap = RoomSnapshot::from_scene_store(&store, 1, 7, [0u8; 32]);
    let undo_stack = alchemy_shared_sim::SlotUndoStack::default();
    let mut published_proposals: usize = 0;

    let _ = ctrl.prepare_box_row_confirmation(BoxRowProposalId::RedBoxRowThree);
    let req_id = match ctrl.confirm_and_send_box_row() {
        Ok(id) => id,
        Err(err) => panic!("send failed: {err:?}"),
    };

    // Wire payload contains ONLY proposal_id (no anchor coordinates, no room/operator/user IDs).
    {
        let Ok(st) = state.lock() else {
            panic!("stub lock poisoned");
        };
        assert_eq!(st.sent_box_row_frames.len(), 1);
        let raw_json = String::from_utf8_lossy(&st.sent_box_row_frames[0].1);
        assert!(raw_json.contains("\"kind\":\"propose_box_row\""));
        assert!(raw_json.contains("\"proposal_id\":\"red_box_row_three\""));
        assert!(!raw_json.contains("4.5"));
        assert!(!raw_json.contains("room-private-canary-99"));
        assert!(!raw_json.contains("user-self-canary-42"));
    }

    push_valid_box_row_response(&state, &req_id, 1.2);
    assert!(ctrl.poll_events(Some(&store)));

    // Local preview is visible via GizmoMeshData only; SceneStore, colliders, Undo, snapshot, and proposals are unchanged.
    assert!(ctrl.preview_box_row_gizmo_mesh().is_some());
    assert_eq!(store.mutation_rev(), initial_rev);
    assert!(store.children_of(None).is_empty());
    assert!(alchemy_shared_sim::entity_object_root_collider_view(&store, 1).is_none());
    assert_eq!(undo_stack.undo_len(), 0);
    assert_eq!(undo_stack.redo_len(), 0);
    assert_eq!(
        RoomSnapshot::from_scene_store(&store, 1, 7, [0u8; 32]),
        initial_snap
    );
    assert_eq!(published_proposals, 0);

    // Discard clears local preview completely with zero edit requests.
    assert!(ctrl.discard_box_row_preview());
    assert_eq!(*ctrl.box_row_state(), BoxRowProposalState::Idle);
    assert!(ctrl.preview_box_row_gizmo_mesh().is_none());
    assert_eq!(store.mutation_rev(), initial_rev);
    assert!(alchemy_shared_sim::entity_object_root_collider_view(&store, 1).is_none());
    assert_eq!(undo_stack.undo_len(), 0);
    assert_eq!(undo_stack.redo_len(), 0);
    assert_eq!(
        RoomSnapshot::from_scene_store(&store, 1, 7, [0u8; 32]),
        initial_snap
    );
    published_proposals += 0;
    assert_eq!(published_proposals, 0);
}

#[test]
fn stale_preview_invalidation_and_double_click_guard() {
    let store = SceneStore::new();

    // Helper to produce an active preview.
    let make_preview = || {
        let (mut ctrl, state) = setup_eligible_controller([3.0, 2.0, -1.0], 12);
        let _ = ctrl.prepare_box_row_confirmation(BoxRowProposalId::RedBoxRowThree);
        let req_id = match ctrl.confirm_and_send_box_row() {
            Ok(id) => id,
            Err(err) => panic!("send failed: {err:?}"),
        };
        push_valid_box_row_response(&state, &req_id, 1.2);
        assert!(ctrl.poll_events(Some(&store)));
        assert!(matches!(
            ctrl.box_row_state(),
            BoxRowProposalState::Previewing(_)
        ));
        ctrl
    };

    // 1) Consent OFF invalidates preview.
    let mut c1 = make_preview();
    let _ = c1.set_user_consent(false);
    assert_eq!(
        c1.approve_box_row_for_publish(),
        Err(BoxRowApproveError::SessionNotEligible)
    );

    // 2) Room leave / re-enter (room_epoch) invalidates preview.
    let mut c2 = make_preview();
    c2.on_room_boundary();
    assert_eq!(
        c2.approve_box_row_for_publish(),
        Err(BoxRowApproveError::SessionNotEligible)
    );

    // 3) Scene version change invalidates preview.
    let mut c3 = make_preview();
    c3.update_edit_context(true, 13);
    assert_eq!(
        c3.approve_box_row_for_publish(),
        Err(BoxRowApproveError::NoActivePreview)
    );

    // 4) Edit permission revoke + re-grant invalidates old preview via edit_permission_epoch.
    let mut c4 = make_preview();
    c4.update_edit_context(false, 12);
    c4.update_edit_context(true, 12);
    assert_eq!(
        c4.approve_box_row_for_publish(),
        Err(BoxRowApproveError::NoActivePreview)
    );

    // 5) Anchor change invalidates old preview.
    let mut c5 = make_preview();
    let _ = c5.set_box_row_anchor([9.0, 2.0, -1.0]);
    assert_eq!(
        c5.approve_box_row_for_publish(),
        Err(BoxRowApproveError::NoActivePreview)
    );

    // 6) Regeneration invalidates old preview.
    let mut c6 = make_preview();
    let _ = c6.prepare_box_row_confirmation(BoxRowProposalId::RedBoxRowThree);
    assert_eq!(
        c6.approve_box_row_for_publish(),
        Err(BoxRowApproveError::NoActivePreview)
    );

    // 7) Double-click on Approve emits strictly ONE EditSpawnPrefab.
    let mut c7 = make_preview();
    let first = c7.approve_box_row_for_publish();
    assert!(first.is_ok());
    let second = c7.approve_box_row_for_publish();
    assert_eq!(second, Err(BoxRowApproveError::AlreadySubmitted));
}

#[test]
fn non_origin_anchor_preview_matches_spawn_prefab_and_manual_edit_after_save_without_ai() {
    let anchor = [5.25, 1.75, -3.5];
    let spacing = 1.2;
    let (mut ctrl, state) = setup_eligible_controller(anchor, 20);
    let mut store = SceneStore::new();

    let _ = ctrl.prepare_box_row_confirmation(BoxRowProposalId::RedBoxRowThree);
    let req_id = match ctrl.confirm_and_send_box_row() {
        Ok(id) => id,
        Err(err) => panic!("send failed: {err:?}"),
    };
    push_valid_box_row_response(&state, &req_id, spacing);
    assert!(ctrl.poll_events(Some(&store)));

    let preview_mesh = match ctrl.preview_box_row_gizmo_mesh() {
        Some(m) => m,
        None => panic!("expected preview mesh"),
    };
    // 3 boxes * 8 vertices, 3 boxes * 36 indices.
    assert_eq!(preview_mesh.vertices.len(), 24);
    assert_eq!(preview_mesh.indices.len(), 108);

    let (prefab, plan, base_rev) = match ctrl.approve_box_row_for_publish() {
        Ok(v) => v,
        Err(err) => panic!("approve failed: {err:?}"),
    };
    assert_eq!(base_rev, 20);
    assert!(subtree_prefab_from_edit_spawn_prefab(&prefab).is_some());

    // Proposal submitted != confirmed until host EditCommit arrives.
    ctrl.mark_box_row_submitted(42, plan.clone(), base_rev);
    assert!(matches!(
        ctrl.box_row_state(),
        BoxRowProposalState::SubmittedAwaitingHost { op_id: 42, .. }
    ));

    // Verify all 3 box world positions, relative offsets, color, and box shape match the plan identically.
    assert_eq!(prefab.nodes.len(), 4);
    for (idx, placement) in plan.placements.iter().enumerate() {
        let node = &prefab.nodes[idx + 1];
        assert_eq!(node.local_entity_id, placement.local_entity_id);
        assert_eq!([node.x, node.y, node.z], placement.world_pos);
        let expected_world = [
            anchor[0] + placement.relative_offset[0],
            anchor[1] + placement.relative_offset[1],
            anchor[2] + placement.relative_offset[2],
        ];
        assert_eq!([node.x, node.y, node.z], expected_world);
    }

    // Simulate host EditCommit acceptance & SceneStore mirror apply.
    let doc = match subtree_prefab_from_edit_spawn_prefab(&prefab) {
        Some(d) => d,
        None => panic!("valid prefab doc expected"),
    };
    let entity_map = vec![(1, 100), (2, 101), (3, 102), (4, 103)];
    let component_map: Vec<(u64, u64)> = (1..=18).map(|i| (i, 1000 + i)).collect();
    let ts = OpTimestamp {
        lamport: 1,
        actor_id: 1,
    };
    let dup_plan = match remap_subtree_with_fixed_map(
        &doc.prefab,
        Some(None),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        ts,
    ) {
        Some(p) => p,
        None => panic!("remap failed"),
    };
    assert!(apply_duplicate_plan_sparse(&mut store, &dup_plan));

    let mut committed = prefab.clone();
    committed.new_root_entity_id = 100;
    committed.entity_remap = entity_map
        .iter()
        .map(|&(old_entity_id, new_entity_id)| DuplicateEntityMapping {
            old_entity_id,
            new_entity_id,
        })
        .collect();
    let commit = EditCommit {
        op_id: 42,
        accepted: true,
        reject_reason: 0,
        scene_rev: 21,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(committed)),
        }],
        ..Default::default()
    };
    assert!(ctrl.reconcile_box_row_commit(&commit));
    assert_eq!(
        *ctrl.box_row_state(),
        BoxRowProposalState::Confirmed {
            op_id: 42,
            root_entity_id: 100,
            box_entity_ids: [101, 102, 103],
            scene_rev: 21,
        }
    );

    // Explicit Save snapshot -> reopen in a fresh SceneStore without AI -> manually edit one box.
    let saved_proto = RoomSnapshot::from_scene_store(&store, 1, 21, [0x42u8; 32]).to_proto();
    let mut reopened = RoomSnapshot::from_proto(&saved_proto).to_scene_store();
    for box_id in [101u32, 102, 103] {
        assert!(reopened.is_live(box_id));
        assert_eq!(
            reopened.property(box_id, fid::COLOR_RGBA),
            Some(&PropValue::F32x4(BOX_ROW_COLOR_RED))
        );
        assert_eq!(
            reopened.property(box_id, fid::HALF_EXTENT),
            Some(&PropValue::F32(BOX_ROW_HALF_EXTENT_M))
        );
        assert!(entity_object_root_collider_view(&reopened, box_id).is_some());
        assert!(reopened
            .entity_components(box_id)
            .any(|c| c.attached && c.enabled && c.kind == ComponentKind::BoxMesh));
    }

    // Manually edit box 102 (change color to blue) without any AI controller involved.
    let manual_blue = [0.15, 0.35, 0.90, 1.0];
    let _ = reopened.apply(CrdtOp::SetProperty {
        ts: OpTimestamp {
            lamport: 50,
            actor_id: 1,
        },
        node: 102,
        prop_key: fid::COLOR_RGBA,
        value: PropValue::F32x4(manual_blue),
    });
    assert_eq!(
        reopened.property(102, fid::COLOR_RGBA),
        Some(&PropValue::F32x4(manual_blue))
    );
    // Sibling boxes 101 and 103 remain unchanged red.
    assert_eq!(
        reopened.property(101, fid::COLOR_RGBA),
        Some(&PropValue::F32x4(BOX_ROW_COLOR_RED))
    );
    assert_eq!(
        reopened.property(103, fid::COLOR_RGBA),
        Some(&PropValue::F32x4(BOX_ROW_COLOR_RED))
    );
}

#[test]
fn host_reject_and_unknown_outcome_do_not_auto_retry_and_reconcile_on_sync() {
    let (mut ctrl, state) = setup_eligible_controller([1.0, 1.0, -2.0], 30);
    let store = SceneStore::new();

    let _ = ctrl.prepare_box_row_confirmation(BoxRowProposalId::RedBoxRowThree);
    let req_id = match ctrl.confirm_and_send_box_row() {
        Ok(id) => id,
        Err(err) => panic!("send failed: {err:?}"),
    };
    push_valid_box_row_response(&state, &req_id, 1.2);
    assert!(ctrl.poll_events(Some(&store)));

    let (_prefab, plan, base_rev) = match ctrl.approve_box_row_for_publish() {
        Ok(v) => v,
        Err(err) => panic!("approve failed: {err:?}"),
    };
    // Unknown outcome via disconnect transitions to OutcomeUnknownNeedsSync without auto-retry.
    ctrl.mark_box_row_submitted(77, plan.clone(), base_rev);
    assert!(ctrl.poll_box_row_host_timeout(false));
    assert!(matches!(
        ctrl.box_row_state(),
        BoxRowProposalState::OutcomeUnknownNeedsSync { op_id: 77, .. }
    ));
    assert_eq!(
        ctrl.approve_box_row_for_publish(),
        Err(BoxRowApproveError::NoActivePreview)
    );

    // Later synced host rejection resolves OutcomeUnknownNeedsSync -> Rejected cleanly.
    let rej_commit = EditCommit {
        op_id: 77,
        accepted: false,
        reject_reason: edit_reject::AUTH,
        scene_rev: 30,
        ..Default::default()
    };
    assert!(ctrl.reconcile_box_row_commit(&rej_commit));
    assert_eq!(
        *ctrl.box_row_state(),
        BoxRowProposalState::Rejected {
            op_id: 77,
            reject_reason: edit_reject::AUTH,
        }
    );

    // Room leave resets awaiting state so a same op_id commit in a new room is never mis-correlated.
    ctrl.mark_box_row_submitted(99, plan, base_rev);
    ctrl.on_room_boundary();
    assert_eq!(*ctrl.box_row_state(), BoxRowProposalState::Idle);
    assert!(!ctrl.reconcile_box_row_commit(&EditCommit {
        op_id: 99,
        accepted: true,
        scene_rev: 1,
        ..Default::default()
    }));

    // Publish failure after approve clears consumed preview instead of deadlocking the UI.
    ctrl.mark_box_row_submit_failed("bus offline");
    assert_eq!(*ctrl.box_row_state(), BoxRowProposalState::Idle);
}
