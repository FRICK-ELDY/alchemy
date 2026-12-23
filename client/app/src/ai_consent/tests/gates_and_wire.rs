//! Tests for 3-party permission gates, room exclusivity, subject provenance, observation,
//! and strict payload minimization (s-998).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    ComponentKind, CrdtOp, PropValue, SceneStore, MAX_PARENT_HOPS,
};

use super::*;

#[test]
fn default_off_and_zero_spawn_in_boot_garden_out_of_room_before_consent() -> Result<(), String> {
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    let (store, box_id, _) = make_test_box_scene(true, false, false)?;

    // 1. Immediately after boot: OFF, zero spawns, zero sends.
    assert!(!ctrl.user_consent().is_granted());
    assert!(!ctrl.is_process_running());
    assert!(ctrl
        .prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .is_err());

    // 2. Gateway Garden active: enabling consent is denied.
    let (mut ctx, op_perm, owner_perm, room_excl) = full_trusted_context();
    ctx.in_garden = true;
    ctx.in_room = false;
    ctrl.update_trusted_context(
        ctx.clone(),
        op_perm.clone(),
        owner_perm.clone(),
        room_excl.clone(),
    );
    assert_eq!(
        ctrl.set_user_consent(true),
        Err(AiEligibilityDenyReason::InGarden)
    );

    // 3. Out of room (MainHub): enabling consent is denied.
    ctx.in_garden = false;
    ctx.in_room = false;
    ctrl.update_trusted_context(
        ctx.clone(),
        op_perm.clone(),
        owner_perm.clone(),
        room_excl.clone(),
    );
    assert_eq!(
        ctrl.set_user_consent(true),
        Err(AiEligibilityDenyReason::NotInRoom)
    );

    // 4. In room, all non-user permissions allowed, but before explicit user consent:
    ctx.in_room = true;
    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    ctrl.update_selection(Some(box_id), self_provenance());
    assert!(ctrl
        .prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .is_err());
    assert!(ctrl.confirm_and_send(&store).is_err());

    let st = state.lock().map_err(|_| "lock poisoned".to_string())?;
    assert_eq!(st.spawn_count, 0);
    assert!(st.sent_explain_frames.is_empty());
    Ok(())
}

#[test]
fn three_party_permissions_room_exclusivity_and_provenance_fail_closed() -> Result<(), String> {
    let (store, box_id, _) = make_test_box_scene(true, false, false)?;
    let (base_ctx, base_op, base_owner, base_room) = full_trusted_context();

    let operator_deny_cases = vec![
        (
            OperatorAiPermission::Denied,
            AiEligibilityDenyReason::OperatorPermissionDenied,
        ),
        (
            OperatorAiPermission::Unset,
            AiEligibilityDenyReason::OperatorPermissionUnset,
        ),
        (
            OperatorAiPermission::Unverifiable,
            AiEligibilityDenyReason::OperatorPermissionUnverifiable,
        ),
        (
            OperatorAiPermission::Allowed {
                operator_id: "other-operator".into(),
            },
            AiEligibilityDenyReason::OperatorContextMismatch,
        ),
    ];
    for (op_perm, expected) in operator_deny_cases {
        let (transport, state) = StubTransport::pair();
        let mut ctrl = AiConsentController::new(transport);
        ctrl.update_trusted_context(
            base_ctx.clone(),
            op_perm,
            base_owner.clone(),
            base_room.clone(),
        );
        assert_eq!(ctrl.set_user_consent(true), Err(expected));
        assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);
    }

    let owner_deny_cases = vec![
        (
            OwnerAiPermission::Denied,
            AiEligibilityDenyReason::OwnerPermissionDenied,
        ),
        (
            OwnerAiPermission::Unset,
            AiEligibilityDenyReason::OwnerPermissionUnset,
        ),
        (
            OwnerAiPermission::Unverifiable,
            AiEligibilityDenyReason::OwnerPermissionUnverifiable,
        ),
        (
            OwnerAiPermission::Allowed {
                operator_id: "op-test-canary-01".into(),
                world_url: "https://world.example.test".into(),
                room_id: "other-room".into(),
                owner_sub: "user-self-canary-42".into(),
            },
            AiEligibilityDenyReason::OwnerContextMismatch,
        ),
    ];
    for (owner_perm, expected) in owner_deny_cases {
        let (transport, state) = StubTransport::pair();
        let mut ctrl = AiConsentController::new(transport);
        ctrl.update_trusted_context(
            base_ctx.clone(),
            base_op.clone(),
            owner_perm,
            base_room.clone(),
        );
        assert_eq!(ctrl.set_user_consent(true), Err(expected));
        assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);
    }

    let room_deny_cases = vec![
        (
            RoomExclusivity::Shared,
            AiEligibilityDenyReason::RoomNotSelfOnly,
        ),
        (
            RoomExclusivity::Unverifiable,
            AiEligibilityDenyReason::RoomExclusivityUnverifiable,
        ),
        (
            RoomExclusivity::SelfOnlyPrivate {
                world_url: "https://world.example.test".into(),
                room_id: "room-private-canary-99".into(),
                owner_sub: "user-self-canary-42".into(),
                trusted_test_room: false,
            },
            AiEligibilityDenyReason::RoomNotSelfOnly,
        ),
        (
            RoomExclusivity::SelfOnlyPrivate {
                world_url: "https://world.example.test".into(),
                room_id: "room-private-canary-99".into(),
                owner_sub: "other-owner".into(),
                trusted_test_room: true,
            },
            AiEligibilityDenyReason::RoomOwnerMismatch,
        ),
        (
            RoomExclusivity::SelfOnlyPrivate {
                world_url: "https://world.example.test".into(),
                room_id: "other-room".into(),
                owner_sub: "user-self-canary-42".into(),
                trusted_test_room: true,
            },
            AiEligibilityDenyReason::RoomNotSelfOnly,
        ),
    ];
    for (room_excl, expected) in room_deny_cases {
        let (transport, state) = StubTransport::pair();
        let mut ctrl = AiConsentController::new(transport);
        ctrl.update_trusted_context(
            base_ctx.clone(),
            base_op.clone(),
            base_owner.clone(),
            room_excl,
        );
        assert_eq!(ctrl.set_user_consent(true), Err(expected));
        assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);
    }

    // Provenance deny cases (unknown, other creator, imported asset, wrong creator_sub).
    let provenance_cases = vec![
        (
            SubjectProvenance::Unknown,
            AiEligibilityDenyReason::SubjectProvenanceUnknown,
        ),
        (
            SubjectProvenance::OtherCreator,
            AiEligibilityDenyReason::SubjectProvenanceNotSelf,
        ),
        (
            SubjectProvenance::ImportedAsset,
            AiEligibilityDenyReason::SubjectProvenanceNotSelf,
        ),
        (
            SubjectProvenance::SelfCreatedTestBox {
                creator_sub: "someone-else".into(),
            },
            AiEligibilityDenyReason::SubjectProvenanceNotSelf,
        ),
    ];
    for (prov, expected) in provenance_cases {
        let (transport, state) = StubTransport::pair();
        let mut ctrl = AiConsentController::new(transport);
        ctrl.update_trusted_context(
            base_ctx.clone(),
            base_op.clone(),
            base_owner.clone(),
            base_room.clone(),
        );
        ctrl.set_user_consent(true)
            .map_err(|e| format!("unexpected deny: {e:?}"))?;
        ctrl.update_selection(Some(box_id), prov);
        assert_eq!(
            ctrl.prepare_confirmation(&store, QuestionId::WhyBoxNotFalling),
            Err(AiConsentStatus::Denied(expected))
        );
        assert!(ctrl.confirm_and_send(&store).is_err());
        assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);
    }

    // Entity named "box" without an actual BoxMesh must NOT be accepted as a box.
    let mut non_box_store = SceneStore::new();
    apply_op(
        &mut non_box_store,
        CrdtOp::SpawnNode {
            ts: ts(1),
            node: 99,
            parent: None,
        },
    )?;
    apply_op(
        &mut non_box_store,
        CrdtOp::SetProperty {
            ts: ts(2),
            node: 99,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"box".to_vec()),
        },
    )?;
    apply_op(
        &mut non_box_store,
        CrdtOp::AttachComponent {
            ts: ts(3),
            component_id: 990,
            owner: 99,
            kind: ComponentKind::SphereMesh,
        },
    )?;
    assert_eq!(
        observe_selected_box(&non_box_store, 99),
        Err(BoxObserveError::NotABox)
    );

    // Parent node whose only BoxMesh lives under a nested ObjectRoot must NOT be mistaken as a box.
    let mut nested_store = SceneStore::new();
    apply_op(
        &mut nested_store,
        CrdtOp::SpawnNode {
            ts: ts(1),
            node: 1,
            parent: None,
        },
    )?;
    apply_op(
        &mut nested_store,
        CrdtOp::SpawnNode {
            ts: ts(2),
            node: 2,
            parent: Some(1),
        },
    )?;
    apply_op(
        &mut nested_store,
        CrdtOp::AttachComponent {
            ts: ts(3),
            component_id: 21,
            owner: 2,
            kind: ComponentKind::ObjectRoot,
        },
    )?;
    apply_op(
        &mut nested_store,
        CrdtOp::AttachComponent {
            ts: ts(4),
            component_id: 22,
            owner: 2,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    assert_eq!(
        observe_selected_box(&nested_store, 1),
        Err(BoxObserveError::NotABox)
    );

    // Imported StaticMesh in exclusive scope must be flagged as imported asset.
    let (store_with_sibling, box_id, sibling_id) = make_test_box_scene(true, false, false)?;
    assert!(!subject_scope_has_imported_asset(
        &store_with_sibling,
        box_id
    ));
    assert!(subject_scope_has_imported_asset(
        &store_with_sibling,
        sibling_id
    ));

    // Box child under an imported StaticMesh ObjectRoot scope must ALSO be flagged fail-closed.
    let mut imported_scope_store = SceneStore::new();
    apply_op(
        &mut imported_scope_store,
        CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        },
    )?;
    apply_op(
        &mut imported_scope_store,
        CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 101,
            owner: 10,
            kind: ComponentKind::ObjectRoot,
        },
    )?;
    apply_op(
        &mut imported_scope_store,
        CrdtOp::AttachComponent {
            ts: ts(3),
            component_id: 102,
            owner: 10,
            kind: ComponentKind::StaticMesh,
        },
    )?;
    apply_op(
        &mut imported_scope_store,
        CrdtOp::SpawnNode {
            ts: ts(4),
            node: 11,
            parent: Some(10),
        },
    )?;
    apply_op(
        &mut imported_scope_store,
        CrdtOp::AttachComponent {
            ts: ts(5),
            component_id: 103,
            owner: 11,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    assert!(subject_scope_has_imported_asset(&imported_scope_store, 11));

    // Oversized hierarchy (>64 nodes) fails closed (returns true) rather than skipping unchecked nodes.
    let mut big_store = SceneStore::new();
    apply_op(
        &mut big_store,
        CrdtOp::SpawnNode {
            ts: ts(1),
            node: 1,
            parent: None,
        },
    )?;
    for i in 2..=70u32 {
        apply_op(
            &mut big_store,
            CrdtOp::SpawnNode {
                ts: ts(u64::from(i)),
                node: i,
                parent: Some(1),
            },
        )?;
    }
    assert!(subject_scope_has_imported_asset(&big_store, 1));

    Ok(())
}

#[test]
fn observe_selected_box_distinguishes_rigid_body_and_collider_states() -> Result<(), String> {
    let (store_none, box_none, _) = make_test_box_scene(false, false, false)?;
    assert_eq!(
        observe_selected_box(&store_none, box_none).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::None,
            rigid_body: ObservedRigidBodyScope::None,
        }
    );

    let (store_self, box_self, _) = make_test_box_scene(true, true, false)?;
    assert_eq!(
        observe_selected_box(&store_self, box_self).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::Self_,
        }
    );

    let (store_parent, box_parent, _) = make_test_box_scene(true, false, true)?;
    assert_eq!(
        observe_selected_box(&store_parent, box_parent).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::Parent,
        }
    );

    // Deep parent chain exceeding MAX_PARENT_HOPS -> RigidBody & Collider resolve as Unknown (not None).
    let mut deep_store = SceneStore::new();
    let mut tick = 1u64;
    let total = (MAX_PARENT_HOPS as u32) + 2;
    for i in 1..=total {
        let parent = if i == 1 { None } else { Some(i - 1) };
        apply_op(
            &mut deep_store,
            CrdtOp::SpawnNode {
                ts: ts(tick),
                node: i,
                parent,
            },
        )?;
        tick += 1;
    }
    apply_op(
        &mut deep_store,
        CrdtOp::AttachComponent {
            ts: ts(tick),
            component_id: 9000,
            owner: total,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    assert_eq!(
        observe_selected_box(&deep_store, total).map_err(|e| format!("{e:?}"))?,
        ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Unknown,
            rigid_body: ObservedRigidBodyScope::Unknown,
        }
    );

    Ok(())
}
