//! Multi-user collaborative editing integration tests for `FormulaRoot` / `FormulaNode` (s-914):
//! User A moves Node 1 (3-axis POS batch) while User B wires Node 2 (`EditSetField`) concurrently;
//! verifies non-conflicting SoftLease on distinct nodes, SoftLease rejection on the same node,
//! `EDIT_SCENE` / `SCENE_FLAG_LOCKED` ACL enforcement, client `SceneStore` convergence,
//! identical Formula DSL text formatting, and identical 60Hz `DualAstKernel` execution.

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::{EDIT_SCENE, OPERATE_INSPECTOR};
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_component_ref, encode_f64, hash_f64, EditOp, EditProposal,
    EditSetField, SCENE_FLAG_LOCKED, UNSET_FIELD_HASH,
};
use alchemy_shared_sim::{
    can_connect_port, format_formula_root_dsl, ComponentKind, CrdtOp, DualAstKernel,
    FormulaFieldChannel, FormulaGraph, FormulaInputPort, FormulaOp, FormulaOutputPort,
    FormulaValueType, OpTimestamp, PropValue, SceneStore, VolatileRing2Effect,
};

use super::acl::{edit_caps_allow_op_locked, op_blocked_by_protection_lock_locked};
use super::commit::OpKind;
use super::ops::{apply_set_field, apply_set_fields_pos};
use crate::live_edit::new_shared_live_edit;

fn make_proposal(op_id: u64, ops: Vec<Op>) -> EditProposal {
    EditProposal {
        room_id: "r-s914".into(),
        op_id,
        control_seq: op_id,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        ..Default::default()
    }
}

fn seed_base_scene(store: &mut SceneStore) {
    let ts = |l: u64| OpTimestamp::new(l, 1);
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(11, Some(10)));
    assert!(store.seed_node(12, Some(10)));
    assert!(store.seed_node(20, None));

    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 100,
            kind: ComponentKind::FormulaRoot,
            ts: ts(1),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::FORMULA_ROOT_UNPACKED,
            value: PropValue::Bool(true),
            ts: ts(2),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(1),
            ts: ts(2),
        })
        .is_success());

    // Node 1 (entity 11, comp 101): Const F32 = 2.75.
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            node: 11,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"level".to_vec()),
            ts: ts(3),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 11,
            component_id: 101,
            kind: ComponentKind::FormulaNode,
            ts: ts(3),
        })
        .is_success());
    for (k, v) in [
        (
            edit_field_id::FORMULA_NODE_OP,
            PropValue::U32(FormulaOp::Const as u32),
        ),
        (
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(FormulaValueType::F32 as u32),
        ),
        (
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([2.75, 0.0, 0.0, 0.0]),
        ),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: 101,
                prop_key: k,
                value: v,
                ts: ts(4),
            })
            .is_success());
    }

    // Node 2 (entity 12, comp 102): DriveField -> Light(200).LIGHT_COLOR_RGBA.w (unwired yet).
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            node: 12,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"drive_lamp".to_vec()),
            ts: ts(5),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 12,
            component_id: 102,
            kind: ComponentKind::FormulaNode,
            ts: ts(5),
        })
        .is_success());
    for (k, v) in [
        (
            edit_field_id::FORMULA_NODE_OP,
            PropValue::U32(FormulaOp::DriveField as u32),
        ),
        (
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(FormulaValueType::F32 as u32),
        ),
        (
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            PropValue::ComponentRef(200),
        ),
        (
            edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
            PropValue::U32(edit_field_id::LIGHT_COLOR_RGBA),
        ),
        (
            edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
            PropValue::U32(FormulaFieldChannel::W as u32),
        ),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: 102,
                prop_key: k,
                value: v,
                ts: ts(6),
            })
            .is_success());
    }

    // External Light component (200) on entity 20.
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 20,
            component_id: 200,
            kind: ComponentKind::Light,
            ts: ts(7),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::LIGHT_COLOR_RGBA,
            value: PropValue::F32x4([1.0, 1.0, 1.0, 0.5]),
            ts: ts(8),
        })
        .is_success());
}

#[test]
fn multi_user_concurrent_node_move_and_port_wiring_converges_text_and_kernel() -> anyhow::Result<()>
{
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "FormulaRoot".into()));
        assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], "level".into()));
        assert!(led.note_spawn_with_parent(12, 10, 0, [1.0; 4], "drive_lamp".into()));
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "Lamp".into()));
        seed_base_scene(led.store_mut());
    }

    // Pre-validate connection using the shared-sim single source of truth.
    let plan = {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        let graph = FormulaGraph::from_scene_store(led.store());
        can_connect_port(
            &graph,
            101,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::DataIn(0),
        )
        .map_err(|e| anyhow::anyhow!("expected valid port connection: {e:?}"))?
    };

    let move_fields = vec![
        EditSetField {
            entity_id: 11,
            field_id: edit_field_id::POS_X,
            value: encode_f64(1.5).to_vec(),
            expected_value_hash: hash_f64(0.0).to_vec(),
            component_id: 0,
        },
        EditSetField {
            entity_id: 11,
            field_id: edit_field_id::POS_Y,
            value: encode_f64(2.25).to_vec(),
            expected_value_hash: hash_f64(0.0).to_vec(),
            component_id: 0,
        },
        EditSetField {
            entity_id: 11,
            field_id: edit_field_id::POS_Z,
            value: encode_f64(-0.5).to_vec(),
            expected_value_hash: hash_f64(0.0).to_vec(),
            component_id: 0,
        },
    ];
    let wire_field = EditSetField {
        entity_id: plan.target_entity_id,
        field_id: plan.field_id,
        value: encode_component_ref(plan.value_component_id).to_vec(),
        expected_value_hash: UNSET_FIELD_HASH.to_vec(),
        component_id: plan.target_component_id,
    };

    // ACL check: EDIT_SCENE required (0 and OPERATE_INSPECTOR alone denied).
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        let op_wire = OpKind::SetField(wire_field.clone());
        assert!(!edit_caps_allow_op_locked(0, &op_wire, &led));
        assert!(!edit_caps_allow_op_locked(
            OPERATE_INSPECTOR,
            &op_wire,
            &led
        ));
        assert!(edit_caps_allow_op_locked(EDIT_SCENE, &op_wire, &led));
    }

    // User A (actor 1) moves Node 1 (entity 11) via 3-axis POS batch.
    let prop_a = make_proposal(1, move_fields.iter().cloned().map(Op::SetField).collect());
    let (commit_a, ready_a) = apply_set_fields_pos(&prop_a, move_fields, &live, 1)?;
    assert!(
        commit_a.is_none() && ready_a.is_some(),
        "expected POS batch accepted into ReadyEdit, got commit={commit_a:?}"
    );

    // User B (actor 2) concurrently wires Node 2 (entity 12, comp 102) without SoftLease conflict.
    let prop_b = make_proposal(2, vec![Op::SetField(wire_field.clone())]);
    let (commit_b, ready_b) = apply_set_field(&prop_b, wire_field, &live, 2)?;
    assert!(
        commit_b.is_none() && ready_b.is_some()
            || commit_b.as_ref().map(|c| c.reject_reason) == Some(edit_reject::NONE),
        "expected wire SetField accepted, got commit={commit_b:?}"
    );

    // User B attempting to move Node 1 while User A holds SoftLease on entity 11 is rejected.
    let conflict_move = EditSetField {
        entity_id: 11,
        field_id: edit_field_id::POS_X,
        value: encode_f64(9.0).to_vec(),
        expected_value_hash: hash_f64(1.5).to_vec(),
        component_id: 0,
    };
    let prop_conflict = make_proposal(3, vec![Op::SetField(conflict_move.clone())]);
    let (rej_lease, _) = apply_set_field(&prop_conflict, conflict_move, &live, 2)?;
    assert_eq!(
        rej_lease.map(|c| c.reject_reason),
        Some(edit_reject::SOFT_LEASE)
    );

    // Verify client A and client B SceneStores converge identically regardless of arrival order,
    // produce identical Formula DSL text, and produce identical 60Hz DualAstKernel output.
    let mut store_a = SceneStore::new();
    let mut store_b = SceneStore::new();
    seed_base_scene(&mut store_a);
    seed_base_scene(&mut store_b);

    let op_move_x = CrdtOp::SetProperty {
        node: 11,
        prop_key: edit_field_id::POS_X,
        value: PropValue::F32(1.5),
        ts: OpTimestamp::new(100, 1),
    };
    let op_move_y = CrdtOp::SetProperty {
        node: 11,
        prop_key: edit_field_id::POS_Y,
        value: PropValue::F32(2.25),
        ts: OpTimestamp::new(100, 1),
    };
    let op_move_z = CrdtOp::SetProperty {
        node: 11,
        prop_key: edit_field_id::POS_Z,
        value: PropValue::F32(-0.5),
        ts: OpTimestamp::new(100, 1),
    };
    let op_wire = CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: edit_field_id::FORMULA_NODE_IN_A,
        value: PropValue::ComponentRef(101),
        ts: OpTimestamp::new(100, 2),
    };

    // Order A: move then wire. Order B: wire then move.
    for op in [
        op_move_x.clone(),
        op_move_y.clone(),
        op_move_z.clone(),
        op_wire.clone(),
    ] {
        assert!(store_a.apply_sparse(op).is_success());
    }
    for op in [op_wire, op_move_z, op_move_y, op_move_x] {
        assert!(store_b.apply_sparse(op).is_success());
    }

    let dsl_host = {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        format_formula_root_dsl(led.store(), 10)
            .ok_or_else(|| anyhow::anyhow!("format_formula_root_dsl(host) failed"))?
    };
    let dsl_a = format_formula_root_dsl(&store_a, 10)
        .ok_or_else(|| anyhow::anyhow!("format_formula_root_dsl(a) failed"))?;
    let dsl_b = format_formula_root_dsl(&store_b, 10)
        .ok_or_else(|| anyhow::anyhow!("format_formula_root_dsl(b) failed"))?;
    assert_eq!(dsl_a, dsl_b);
    assert_eq!(dsl_a, dsl_host);
    assert!(
        dsl_host.contains("drive comp(200).LIGHT_COLOR_RGBA.w"),
        "expected wired drive statement in DSL text, got:\n{dsl_host}"
    );

    let mut kernel_host = DualAstKernel::default();
    let mut kernel_a = DualAstKernel::default();
    let mut kernel_b = DualAstKernel::default();
    let ring2_host = {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        kernel_host
            .step_split(led.store(), 1.0 / 60.0)
            .ring2
            .to_vec()
    };
    let ring2_a = kernel_a.step_split(&store_a, 1.0 / 60.0).ring2.to_vec();
    let ring2_b = kernel_b.step_split(&store_b, 1.0 / 60.0).ring2.to_vec();
    assert_eq!(ring2_a, ring2_b);
    assert_eq!(ring2_a, ring2_host);
    assert!(
        ring2_host.iter().any(|eff| matches!(
            eff,
            VolatileRing2Effect::SetLightIntensityOverride {
                component_id: 200,
                intensity,
            } if (*intensity - 2.75).abs() < 1e-4
        )),
        "expected SetLightIntensityOverride(2.75) from wired FormulaGraph, got {:?}",
        ring2_host
    );

    // Protection lock on FormulaRoot (10) blocks child FormulaNode edits for non-privileged actors.
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                node: 10,
                prop_key: edit_field_id::FLAGS,
                value: PropValue::U32(SCENE_FLAG_LOCKED),
                ts: OpTimestamp::new(200, 1),
            })
            .is_success());
        let op = OpKind::SetField(EditSetField {
            entity_id: 12,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value: encode_component_ref(0).to_vec(),
            expected_value_hash: UNSET_FIELD_HASH.to_vec(),
            component_id: 102,
        });
        assert!(op_blocked_by_protection_lock_locked(&op, &led));
    }

    Ok(())
}
