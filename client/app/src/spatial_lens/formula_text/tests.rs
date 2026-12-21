//! Unit tests for Spatial Lens Formula DSL text surface state machine (s-912).

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, edit_reject, DuplicateComponentMapping, DuplicateEntityMapping, EditCommit,
    EditOp, EditSpawnPrefab,
};
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, FormulaOp, FormulaValueType, OpTimestamp, PropValue, SceneStore,
    FORMULA_ROOT_SCHEMA_VERSION_V1,
};

use super::commit::{FormulaApplyDispatch, FormulaApplyPhase};
use super::state::FormulaTextSurfaceState;

fn seed_formula_root_with_var(initial_val: f32) -> (SceneStore, u32, u32, u64) {
    let mut store = SceneStore::default();
    let mut ts_seq = 1u64;
    let mut next_ts = || {
        ts_seq += 1;
        OpTimestamp::new(ts_seq, 1)
    };
    let root_eid = 10u32;
    let child_eid = 11u32;
    let child_cid = 101u64;

    store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: root_eid,
        parent: None,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        component_id: 100,
        owner: root_eid,
        kind: ComponentKind::FormulaRoot,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: 100,
        prop_key: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
        value: PropValue::U32(FORMULA_ROOT_SCHEMA_VERSION_V1),
    });

    store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: child_eid,
        parent: Some(root_eid),
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: child_eid,
        prop_key: edit_field_id::NODE_NAME,
        value: PropValue::Bytes(b"gain".to_vec()),
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        component_id: child_cid,
        owner: child_eid,
        kind: ComponentKind::FormulaNode,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: child_cid,
        prop_key: edit_field_id::FORMULA_NODE_OP,
        value: PropValue::U32(FormulaOp::StateVar as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: child_cid,
        prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
        value: PropValue::U32(FormulaValueType::F32 as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: child_cid,
        prop_key: edit_field_id::FORMULA_NODE_CONST_F32X4,
        value: PropValue::F32x4([initial_val, 0.0, 0.0, 0.0]),
    });

    (store, root_eid, child_eid, child_cid)
}

#[test]
fn remote_peer_update_preserves_dirty_local_buffer_and_revert_restores_remote() {
    let (mut store, root_eid, _child_eid, child_cid) = seed_formula_root_with_var(1.0);
    let mut ui = FormulaTextSurfaceState::default();
    ui.sync_from_scene(&store, Some(root_eid));
    assert_eq!(ui.buffer, "var gain: f32 = 1.0;\n");
    assert!(!ui.dirty);

    // User begins local unapplied edits.
    assert!(ui.set_buffer("var gain: f32 = 9.0;\n", false));
    assert!(ui.dirty);
    assert!(!ui.remote_changed_while_dirty);

    // Another user mutates the same FormulaRoot in SceneStore.
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(999, 2),
        component_id: child_cid,
        prop_key: edit_field_id::FORMULA_NODE_CONST_F32X4,
        value: PropValue::F32x4([5.0, 0.0, 0.0, 0.0]),
    });
    ui.sync_from_scene(&store, Some(root_eid));

    // Local unapplied editing buffer MUST NOT be overwritten!
    assert_eq!(ui.buffer, "var gain: f32 = 9.0;\n");
    assert_eq!(ui.source_snapshot, "var gain: f32 = 5.0;\n");
    assert!(ui.dirty);
    assert!(ui.remote_changed_while_dirty);

    // Revert explicitly brings buffer back to the latest remote snapshot.
    ui.revert();
    assert_eq!(ui.buffer, "var gain: f32 = 5.0;\n");
    assert!(!ui.dirty);
    assert!(!ui.remote_changed_while_dirty);
}

#[test]
fn fail_closed_on_read_only_missing_edit_scene_syntax_and_type_errors() {
    let (store, root_eid, _, _) = seed_formula_root_with_var(1.0);
    let mut ui = FormulaTextSurfaceState::default();
    ui.sync_from_scene(&store, Some(root_eid));

    // read_only blocks buffer mutation and Apply.
    assert!(!ui.set_buffer("var gain: f32 = 2.0;\n", true));
    assert!(ui.prepare_apply(&store, true, true).is_none());
    assert!(!ui.diagnostics.is_empty());

    // Missing EDIT_SCENE (view-only guest) blocks Apply fail-closed.
    assert!(ui.set_buffer("var gain: f32 = 2.0;\n", false));
    assert!(ui.prepare_apply(&store, false, false).is_none());
    assert!(!ui.diagnostics.is_empty());

    // Syntax error populates line/column diagnostic and emits zero Ops.
    assert!(ui.set_buffer("var gain: f32 = ;\n", false));
    assert!(ui.prepare_apply(&store, false, true).is_none());
    assert_eq!(ui.diagnostics.len(), 1);
    assert_eq!(ui.diagnostics[0].line, 1);
    assert!(ui.diagnostics[0].column >= 1);

    // Type mismatch populates structured diagnostic and emits zero Ops.
    assert!(ui.set_buffer("var gain: bool = 3.5;\n", false));
    assert!(ui.prepare_apply(&store, false, true).is_none());
    assert_eq!(ui.diagnostics.len(), 1);
    assert!(ui.diagnostics[0].line >= 1);
}

#[test]
fn two_phase_apply_phase_a_reject_aborts_cleanly_and_phase_b_reject_surfaces_diagnostic() {
    let (store, root_eid, _, _) = seed_formula_root_with_var(1.0);
    let mut ui = FormulaTextSurfaceState::default();
    ui.sync_from_scene(&store, Some(root_eid));

    // Edit adding two new nodes -> requires Phase A (`EditSpawnPrefab`) + Phase B (`apply_batch`).
    let new_dsl = "\
var gain: f32 = 2.0;
var offset: f32 = 0.5;
let out: f32 = gain + offset;
";
    assert!(ui.set_buffer(new_dsl, false));
    let Some(FormulaApplyDispatch::PhaseASpawnPrefab { plan, .. }) =
        ui.prepare_apply(&store, false, true)
    else {
        panic!("expected PhaseASpawnPrefab dispatch");
    };

    // Case 1: Phase A rejected by host (e.g. AUTH / SOFT_LEASE) -> clean abort, phase_b_partial = false.
    ui.mark_phase_a_in_flight(70, plan.clone());
    let rej_a = EditCommit {
        op_id: 70,
        reject_reason: edit_reject::SOFT_LEASE,
        ..Default::default()
    };
    assert!(ui.on_edit_commit(&rej_a).is_none());
    assert!(matches!(
        ui.apply_phase,
        FormulaApplyPhase::Failed {
            phase_b_partial: false,
            ..
        }
    ));
    assert!(ui.dirty, "dirty buffer remains so user can retry or revert");

    // Case 2: Phase A succeeds -> emits Phase B batch -> Phase B rejected -> diagnostic with phase_b_partial = true.
    ui.mark_phase_a_in_flight(71, plan);
    let ok_a = EditCommit {
        op_id: 71,
        reject_reason: edit_reject::NONE,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(EditSpawnPrefab {
                entity_remap: vec![
                    DuplicateEntityMapping {
                        old_entity_id: 1,
                        new_entity_id: 501,
                    },
                    DuplicateEntityMapping {
                        old_entity_id: 2,
                        new_entity_id: 502,
                    },
                ],
                component_remap: vec![
                    DuplicateComponentMapping {
                        old_component_id: 1,
                        new_component_id: 5001,
                    },
                    DuplicateComponentMapping {
                        old_component_id: 2,
                        new_component_id: 5002,
                    },
                ],
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    let Some(FormulaApplyDispatch::PhaseBBatch { ops }) = ui.on_edit_commit(&ok_a) else {
        panic!("expected PhaseBBatch after Phase A success");
    };
    assert!(!ops.is_empty());

    ui.mark_phase_b_in_flight(72);
    let rej_b = EditCommit {
        op_id: 72,
        reject_reason: edit_reject::SOFT_LEASE,
        ..Default::default()
    };
    assert!(ui.on_edit_commit(&rej_b).is_none());
    assert!(matches!(
        ui.apply_phase,
        FormulaApplyPhase::Failed {
            phase_b_partial: true,
            ..
        }
    ));
    assert!(!ui.diagnostics.is_empty());

    // Case 3: Phase B succeeds -> Idle and clean.
    ui.mark_phase_b_in_flight(73);
    let ok_b = EditCommit {
        op_id: 73,
        reject_reason: edit_reject::NONE,
        ..Default::default()
    };
    assert!(ui.on_edit_commit(&ok_b).is_none());
    assert_eq!(ui.apply_phase, FormulaApplyPhase::Idle);
    assert!(!ui.dirty);
    assert!(ui.diagnostics.is_empty());
}
