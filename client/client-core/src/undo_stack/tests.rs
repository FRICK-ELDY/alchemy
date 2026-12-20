use super::*;
use alchemy_protocol::{edit_field_id, hash_f32, hash_f64, hash_quat_f64, EditCreateNode};
use alchemy_shared_sim::{ComponentKind, PropValue};

#[test]
fn record_undo_redo_carries_exact_32b_cas_hashes() {
    let mut stack = UndoStack::default();
    assert!(!stack.can_undo());
    assert!(!stack.can_redo());

    // Edit LIGHT_RANGE from 10.0 -> 25.0 on component 1001.
    assert!(stack.record(
        42,
        1001,
        edit_field_id::LIGHT_RANGE,
        Some(PropValue::F32(10.0)),
        PropValue::F32(25.0),
    ));
    assert!(stack.can_undo());
    assert!(!stack.can_redo());

    // Undo expects current value to still be 25.0 (32B CAS hash).
    let (rec, UndoDispatchPlan::SetFields(ops)) = stack.pop_undo().expect("undo entry") else {
        panic!("expected SetFields");
    };
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].value, UndoStepValue::Prop(PropValue::F32(10.0)));
    assert_eq!(ops[0].expected_hash, hash_f32(25.0));
    assert_ne!(ops[0].expected_hash, hash_f32(30.0));
    stack.push_redo(rec);

    assert!(!stack.can_undo());
    assert!(stack.can_redo());

    // Redo expects current value to still be 10.0 (32B CAS hash).
    let (rec2, UndoDispatchPlan::SetFields(ops2)) = stack.pop_redo().expect("redo entry") else {
        panic!("expected SetFields");
    };
    assert_eq!(ops2.len(), 1);
    assert_eq!(ops2[0].value, UndoStepValue::Prop(PropValue::F32(25.0)));
    assert_eq!(ops2[0].expected_hash, hash_f32(10.0));
    stack.push_undo(rec2);
    assert!(stack.can_undo());
}

#[test]
fn no_op_edit_is_skipped_and_max_depth_is_bounded() {
    let mut stack = UndoStack::with_max_depth(2);
    assert!(!stack.record(
        1,
        100,
        edit_field_id::LIGHT_RANGE,
        Some(PropValue::F32(5.0)),
        PropValue::F32(5.0),
    ));
    assert!(!stack.can_undo());

    for v in [1.0_f32, 2.0, 3.0] {
        assert!(stack.record(
            1,
            100,
            edit_field_id::LIGHT_RANGE,
            Some(PropValue::F32(v)),
            PropValue::F32(v + 1.0),
        ));
    }
    assert_eq!(stack.undo.len(), 2);
    let (_, UndoDispatchPlan::SetFields(ops)) = stack.pop_undo().unwrap() else {
        panic!("expected SetFields");
    };
    assert_eq!(ops[0].value, UndoStepValue::Prop(PropValue::F32(3.0)));
}

#[test]
fn batch_grab_pos_undo_redo_reverts_all_axes_atomically() {
    let mut stack = UndoStack::default();
    assert!(stack.record_pos_axes(
        7,
        &[
            (edit_field_id::POS_X, 0.0, 2.5),
            (edit_field_id::POS_Y, 1.0, 1.0),
            (edit_field_id::POS_Z, -1.0, 3.0),
        ],
    ));
    assert_eq!(stack.undo.len(), 1);

    let (rec, UndoDispatchPlan::SetFields(undo_ops)) = stack.pop_undo().expect("batch undo") else {
        panic!("expected SetFields");
    };
    assert_eq!(undo_ops.len(), 2);
    assert_eq!(undo_ops[0].field_id, edit_field_id::POS_X);
    assert_eq!(undo_ops[0].value, UndoStepValue::PosF64(0.0));
    assert_eq!(undo_ops[0].expected_hash, hash_f64(2.5));
    assert_eq!(undo_ops[1].field_id, edit_field_id::POS_Z);
    assert_eq!(undo_ops[1].value, UndoStepValue::PosF64(-1.0));
    assert_eq!(undo_ops[1].expected_hash, hash_f64(3.0));

    stack.push_redo(rec);
    let (_, UndoDispatchPlan::SetFields(redo_ops)) = stack.pop_redo().expect("batch redo") else {
        panic!("expected SetFields");
    };
    assert_eq!(redo_ops.len(), 2);
    assert_eq!(redo_ops[0].value, UndoStepValue::PosF64(2.5));
    assert_eq!(redo_ops[0].expected_hash, hash_f64(0.0));
    assert_eq!(redo_ops[1].value, UndoStepValue::PosF64(3.0));
    assert_eq!(redo_ops[1].expected_hash, hash_f64(-1.0));
}

#[test]
fn structural_undo_redo_rot_scale_reparent_despawn_duplicate_components_and_create() {
    let mut stack = UndoStack::default();

    // 1) Rot with 32B CAS hashes (quantized to f32 precision to match PhysicsWorld).
    let q0 = [0.0, 0.0, 0.0, 1.0];
    let q1_raw = [
        0.0,
        std::f64::consts::FRAC_1_SQRT_2,
        0.0,
        std::f64::consts::FRAC_1_SQRT_2,
    ];
    let q1 = q1_raw.map(|v| f64::from(v as f32));
    assert!(stack.record_rot(10, q0, q1_raw));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(
        plan,
        UndoDispatchPlan::SetFields(vec![UndoStepOp {
            entity_id: 10,
            component_id: 0,
            field_id: edit_field_id::ROT_QUAT,
            value: UndoStepValue::RotQuatF64(q0),
            expected_hash: hash_quat_f64(q1),
        }])
    );
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(
        redo_plan,
        UndoDispatchPlan::SetFields(vec![UndoStepOp {
            entity_id: 10,
            component_id: 0,
            field_id: edit_field_id::ROT_QUAT,
            value: UndoStepValue::RotQuatF64(q1),
            expected_hash: hash_quat_f64(q0),
        }])
    );

    // 2) ScaleAxes with 32B CAS hashes.
    assert!(stack.record_scale_axes(
        10,
        &[
            (edit_field_id::SCALE_X, 1.0, 2.0),
            (edit_field_id::SCALE_Y, 1.0, 1.0),
        ],
    ));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(
        plan,
        UndoDispatchPlan::SetFields(vec![UndoStepOp {
            entity_id: 10,
            component_id: 0,
            field_id: edit_field_id::SCALE_X,
            value: UndoStepValue::ScaleF64(1.0),
            expected_hash: hash_f64(2.0),
        }])
    );
    stack.push_redo(r);
    let _ = stack.pop_redo().unwrap();

    // 3) Reparent carries expected_parent CAS in both directions.
    assert!(stack.record_reparent(11, 0, 10));
    assert!(stack.discard_reparent_record(11, 10));
    assert!(!stack.can_undo());
    assert!(stack.record_reparent(11, 0, 10));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(
        plan,
        UndoDispatchPlan::Reparent {
            child_entity_id: 11,
            expected_parent_entity_id: 10,
            new_parent_entity_id: 0,
        }
    );
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(
        redo_plan,
        UndoDispatchPlan::Reparent {
            child_entity_id: 11,
            expected_parent_entity_id: 0,
            new_parent_entity_id: 10,
        }
    );

    // 4) Despawn Undo = RestoreFromTrash, Redo = DespawnMany.
    assert!(stack.record_despawn(11, 10));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(
        plan,
        UndoDispatchPlan::RestoreFromTrash {
            entity_id: 11,
            restore_parent_entity_id: 10,
        }
    );
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(redo_plan, UndoDispatchPlan::DespawnMany(vec![11]));

    // 5) Duplicate Undo = DespawnMany(leaves-first), Redo = Duplicate.
    assert!(stack.record_duplicate(10, [0.6, 0.0, 0.0], vec![21, 20]));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(plan, UndoDispatchPlan::DespawnMany(vec![21, 20]));
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(
        redo_plan,
        UndoDispatchPlan::Duplicate {
            source_entity_id: 10,
            offset_xyz: [0.6, 0.0, 0.0],
        }
    );

    // 6) DetachComponent Undo re-attaches with fresh component_id & full state; Redo detaches new id.
    assert!(stack.record_detach_component(
        10,
        500,
        ComponentKind::Light,
        false,
        vec![(edit_field_id::LIGHT_RANGE, PropValue::F32(15.0))],
    ));
    let (r, plan) = stack.pop_undo().unwrap();
    let new_cid = match plan {
        UndoDispatchPlan::AttachComponentWithState {
            entity_id,
            component_id,
            kind,
            enabled,
            properties,
        } => {
            assert_eq!(entity_id, 10);
            assert_ne!(component_id, 500);
            assert_eq!(kind, ComponentKind::Light);
            assert!(!enabled);
            assert_eq!(properties.len(), 1);
            component_id
        }
        other => panic!("unexpected plan: {other:?}"),
    };
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(
        redo_plan,
        UndoDispatchPlan::DetachComponent {
            component_id: new_cid,
        }
    );

    // 7) CreateNode Undo = Despawn, Redo = RestoreFromTrash.
    assert!(stack.record_create_node(
        30,
        EditCreateNode {
            parent_entity_id: 10,
            name: "Node30".into(),
            ..Default::default()
        }
    ));
    assert!(stack.discard_create_node_record(30));
    assert!(!stack.can_undo());
    assert!(stack.record_create_node(
        30,
        EditCreateNode {
            parent_entity_id: 10,
            name: "Node30".into(),
            ..Default::default()
        }
    ));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(plan, UndoDispatchPlan::DespawnMany(vec![30]));
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(
        redo_plan,
        UndoDispatchPlan::RestoreFromTrash {
            entity_id: 30,
            restore_parent_entity_id: 10,
        }
    );

    // 8) TransformBatch (S14): single Undo/Redo step covers multiple entities & fields.
    assert!(stack.record_transform_batch(vec![
        UndoTransformPair {
            entity_id: 10,
            field_id: alchemy_protocol::edit_field_id::POS_X,
            before: UndoStepValue::PosF64(0.0),
            after: UndoStepValue::PosF64(2.5),
            before_hash: alchemy_protocol::hash_f64(0.0),
            after_hash: alchemy_protocol::hash_f64(2.5),
        },
        UndoTransformPair {
            entity_id: 20,
            field_id: alchemy_protocol::edit_field_id::SCALE_Y,
            before: UndoStepValue::ScaleF64(1.0),
            after: UndoStepValue::ScaleF64(3.0),
            before_hash: alchemy_protocol::hash_f64(1.0),
            after_hash: alchemy_protocol::hash_f64(3.0),
        },
    ]));
    let (r, plan) = stack.pop_undo().unwrap();
    match &plan {
        UndoDispatchPlan::SetFields(ops) => {
            assert_eq!(ops.len(), 2);
            assert_eq!(ops[0].entity_id, 10);
            assert_eq!(ops[0].value, UndoStepValue::PosF64(0.0));
            assert_eq!(ops[1].entity_id, 20);
            assert_eq!(ops[1].value, UndoStepValue::ScaleF64(1.0));
        }
        other => panic!("unexpected plan: {other:?}"),
    }
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    match redo_plan {
        UndoDispatchPlan::SetFields(ops) => {
            assert_eq!(ops.len(), 2);
            assert_eq!(ops[0].value, UndoStepValue::PosF64(2.5));
            assert_eq!(ops[1].value, UndoStepValue::ScaleF64(3.0));
        }
        other => panic!("unexpected redo plan: {other:?}"),
    }

    // 9) MultiDespawn (S14): single Undo restores all; Redo despawns all.
    assert!(stack.record_multi_despawn(vec![(10, 0), (40, 5)]));
    let (r, plan) = stack.pop_undo().unwrap();
    assert_eq!(
        plan,
        UndoDispatchPlan::RestoreManyFromTrash(vec![(10, 0), (40, 5)])
    );
    stack.push_redo(r);
    let (_, redo_plan) = stack.pop_redo().unwrap();
    assert_eq!(redo_plan, UndoDispatchPlan::DespawnMany(vec![10, 40]));
}

#[test]
fn s717_parent_create_orphan_cleanup_strips_create_reparent_despawn_records() {
    let mut stack = UndoStack::with_max_depth(16);
    assert!(stack.record_create_node(
        99,
        EditCreateNode {
            parent_entity_id: 0,
            name: "Empty".into(),
            ..Default::default()
        }
    ));
    assert!(stack.record_reparent(42, 0, 99));
    assert!(stack.record_reparent(7, 0, 1));
    // Matching Reparent can be buried; discard by identity, not only top.
    assert!(stack.discard_reparent_record(42, 99));
    assert!(stack.discard_reparent_record(7, 1));
    assert!(stack.discard_create_node_record(99));
    assert!(!stack.can_undo());
}

#[test]
fn s772_sphere_mesh_and_collider_attach_edit_detach_undo_redo() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let mut stack = UndoStack::with_max_depth(16);
    stack.set_local_actor_id(42);

    // 1) Attach SphereMesh -> Undo detaches, Redo re-attaches.
    assert!(stack.record_attach_component(10, 501, ComponentKind::SphereMesh));
    let (rec, plan) = stack.pop_undo().expect("undo attach SphereMesh");
    assert_eq!(
        plan,
        UndoDispatchPlan::DetachComponent { component_id: 501 }
    );
    stack.push_redo(rec);
    let (_, redo_plan) = stack.pop_redo().expect("redo attach SphereMesh");
    assert!(matches!(
        redo_plan,
        UndoDispatchPlan::AttachComponentWithState {
            entity_id: 10,
            kind: ComponentKind::SphereMesh,
            enabled: true,
            ref properties,
            ..
        } if properties.is_empty()
    ));

    // 2) Edit SphereMesh Radius (900), Segments (901), SphereCollider Radius (1000) -> CAS Undo/Redo.
    for (cid, fid, before, after) in [
        (
            501u64,
            edit_field_id::SPHERE_MESH_RADIUS,
            Some(PropValue::F32(0.5)),
            PropValue::F32(1.25),
        ),
        (
            501,
            edit_field_id::SPHERE_MESH_SEGMENTS,
            Some(PropValue::U32(1)),
            PropValue::U32(2),
        ),
        (
            502,
            edit_field_id::SPHERE_COLLIDER_RADIUS,
            Some(PropValue::F32(0.5)),
            PropValue::F32(0.9),
        ),
    ] {
        assert!(stack.record(10, cid, fid, before.clone(), after.clone()));
        let (rec, undo_plan) = stack.pop_undo().expect("undo sphere field");
        match &undo_plan {
            UndoDispatchPlan::SetFields(ops) => {
                assert_eq!(ops.len(), 1);
                assert_eq!(ops[0].entity_id, 10);
                assert_eq!(ops[0].component_id, cid);
                assert_eq!(ops[0].field_id, fid);
                assert_eq!(ops[0].value, UndoStepValue::Prop(before.clone().unwrap()));
            }
            other => panic!("unexpected undo plan: {other:?}"),
        }
        stack.push_redo(rec);
        let (_, redo_plan) = stack.pop_redo().expect("redo sphere field");
        match redo_plan {
            UndoDispatchPlan::SetFields(ops) => {
                assert_eq!(ops.len(), 1);
                assert_eq!(ops[0].component_id, cid);
                assert_eq!(ops[0].field_id, fid);
                assert_eq!(ops[0].value, UndoStepValue::Prop(after));
            }
            other => panic!("unexpected redo plan: {other:?}"),
        }
    }

    // 3) Detach SphereCollider with saved Radius -> Undo restores SphereCollider + Radius, Redo detaches.
    assert!(stack.record_detach_component(
        10,
        502,
        ComponentKind::SphereCollider,
        true,
        vec![(edit_field_id::SPHERE_COLLIDER_RADIUS, PropValue::F32(0.9))],
    ));
    let (rec, undo_plan) = stack.pop_undo().expect("undo detach SphereCollider");
    match &undo_plan {
        UndoDispatchPlan::AttachComponentWithState {
            entity_id: 10,
            kind: ComponentKind::SphereCollider,
            enabled: true,
            properties,
            ..
        } => {
            assert_eq!(
                properties.as_slice(),
                &[(edit_field_id::SPHERE_COLLIDER_RADIUS, PropValue::F32(0.9))]
            );
        }
        other => panic!("unexpected detach undo plan: {other:?}"),
    }
    stack.push_redo(rec);
    let (_, redo_plan) = stack.pop_redo().expect("redo detach SphereCollider");
    assert!(matches!(
        redo_plan,
        UndoDispatchPlan::DetachComponent { .. }
    ));
}
