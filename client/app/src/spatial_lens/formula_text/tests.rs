//! Unit tests for Spatial Lens Formula DSL text surface state machine & code editor integration (s-912 / s-1061).

use alchemy_client_core::pending_edits::PendingEditOverlay;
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
use super::state::{CodeEditorDisplayMode, FormulaTextSurfaceState};
use crate::code_editor::{CodeEditorKey, CodeEditorModifiers};
use crate::spatial_lens::binding::{
    action_binding, formula_diag_binding, ACTION_FORMULA_SCROLL_DOWN, ACTION_FORMULA_TOGGLE_DETACH,
};
use crate::spatial_lens::extract::{pack_personal_lens_with_frame, SpatialLensState};
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::sync::epoch_view::EpochViewState;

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
    assert_eq!(ui.buffer(), "var gain: f32 = 1.0;\n");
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
    assert_eq!(ui.buffer(), "var gain: f32 = 9.0;\n");
    assert_eq!(ui.source_snapshot, "var gain: f32 = 5.0;\n");
    assert!(ui.dirty);
    assert!(ui.remote_changed_while_dirty);

    // Revert explicitly brings buffer back to the latest remote snapshot.
    ui.revert();
    assert_eq!(ui.buffer(), "var gain: f32 = 5.0;\n");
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
    assert!(!ui.diagnostics().is_empty());

    // Missing EDIT_SCENE (view-only guest) blocks Apply fail-closed.
    assert!(ui.set_buffer("var gain: f32 = 2.0;\n", false));
    assert!(ui.prepare_apply(&store, false, false).is_none());
    assert!(!ui.diagnostics().is_empty());

    // Syntax error populates line/column diagnostic and emits zero Ops.
    assert!(ui.set_buffer("var gain: f32 = ;\n", false));
    assert!(ui.prepare_apply(&store, false, true).is_none());
    assert_eq!(ui.diagnostics().len(), 1);
    assert_eq!(ui.diagnostics()[0].line, 1);
    assert!(ui.diagnostics()[0].column >= 1);

    // Type mismatch populates structured diagnostic and emits zero Ops.
    assert!(ui.set_buffer("var gain: bool = 3.5;\n", false));
    assert!(ui.prepare_apply(&store, false, true).is_none());
    assert_eq!(ui.diagnostics().len(), 1);
    assert!(ui.diagnostics()[0].line >= 1);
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
    assert!(!ui.diagnostics().is_empty());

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
    assert!(ui.diagnostics().is_empty());
}

#[test]
fn multi_line_formula_beyond_8_lines_supports_scroll_diag_jump_paste_apply_and_revert() {
    let (store, root_eid, _, _) = seed_formula_root_with_var(1.0);
    let mut ui = FormulaTextSurfaceState::default();
    ui.sync_from_scene(&store, Some(root_eid));

    // Build a 14-line Formula DSL program (well beyond the legacy 8-line cap).
    let mut long_dsl = String::from("var gain: f32 = 1.0;\n");
    for i in 1..=12 {
        long_dsl.push_str(&format!("var v{i}: f32 = {i}.0;\n"));
    }
    long_dsl.push_str("let total: f32 = gain + v12;\n");
    assert!(ui.set_buffer(&long_dsl, false));
    assert!(ui.editor.buffer.line_count() >= 14);
    assert!(ui.dirty);

    // Apply succeeds for >8-line Formula DSL.
    assert!(matches!(
        ui.prepare_apply(&store, false, true),
        Some(FormulaApplyDispatch::PhaseASpawnPrefab { .. })
    ));

    // Inject syntax error on line 14 and verify diagnostic jump scrolls & moves caret there.
    let broken = format!("{long_dsl}let broken: f32 = ;\n");
    assert!(ui.set_buffer(&broken, false));
    ui.editor.viewport.visible_lines = 6;
    ui.editor.viewport.scroll_line = 0;
    assert!(ui.prepare_apply(&store, false, true).is_none());
    assert_eq!(ui.diagnostics().len(), 1);
    let err_line = ui.diagnostics()[0].line;
    assert!(err_line >= 14);
    assert!(ui.jump_to_diagnostic(0, false));
    assert_eq!(ui.editor.buffer.caret_line_col().0 + 1, err_line);
    assert!(ui.editor.viewport.scroll_line > 0);
    assert!(ui.is_editing());

    // Paste & Undo work seamlessly inside FormulaTextSurfaceState.
    assert!(ui.on_paste("0.0", false));
    assert!(ui.on_key(CodeEditorKey::Undo, CodeEditorModifiers::default(), false));

    // Revert cleanly restores canonical snapshot.
    ui.revert();
    assert_eq!(ui.buffer(), "var gain: f32 = 1.0;\n");
    assert!(!ui.dirty);
}

#[test]
fn embedded_and_detached_panel_toggle_and_pointer_scroll_routing() {
    let (store, root_eid, _, _) = seed_formula_root_with_var(1.0);
    let frame = FrameViewPair::new(None, std::sync::Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();

    let mut state = SpatialLensState::default();
    state.visible = true;
    state.selected_entity_id = Some(root_eid);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    let _ = pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );
    assert_eq!(
        state.formula_text.display_mode,
        CodeEditorDisplayMode::Embedded
    );

    // Populate >12 lines so scroll has room to move.
    let mut lines = String::from("var gain: f32 = 1.0;\n");
    for i in 1..=14 {
        lines.push_str(&format!("var p{i}: f32 = {i}.0;\n"));
    }
    assert!(state.formula_text.set_buffer(&lines, false));
    let _ = pack_personal_lens_with_frame(
        &mut state,
        &frame,
        &pending,
        &epoch,
        &mut headers,
        &mut prims,
    );

    // Scroll Inspector down so the embedded code box enters the visible clipped viewport.
    let box_rect = state.formula_text.editor.last_box_rect;
    assert!(box_rect[2] > 0.0 && box_rect[3] > 0.0);
    if state.formula_text.editor.last_visible_rect[3] <= 0.0 {
        // While clipped out, wheel scroll must NOT hijack into the hidden code editor.
        state.last_hover_uv = Some([box_rect[0] + 10.0, 120.0]);
        state.scroll_at_hover_xy(6, 0);
        assert_eq!(state.formula_text.editor.viewport.scroll_line, 0);
        let _ = pack_personal_lens_with_frame(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
    }

    // Hovering inside the visible clipped embedded code box routes scroll_at_hover_xy into code editor viewport.
    let vis_rect = state.formula_text.editor.last_visible_rect;
    assert!(vis_rect[2] > 0.0 && vis_rect[3] > 0.0);
    state.last_hover_uv = Some([vis_rect[0] + 10.0, vis_rect[1] + 10.0]);
    state.scroll_at_hover_xy(3, 0);
    assert_eq!(state.formula_text.editor.viewport.scroll_line, 3);

    // Clicking Pop Out toggles to Detached mode.
    let (consumed, act) = state.handle_click_with_frame(
        action_binding(ACTION_FORMULA_TOGGLE_DETACH),
        &frame,
        &pending,
        &epoch,
    );
    assert!(consumed);
    assert!(act.is_none());
    assert_eq!(
        state.formula_text.display_mode,
        CodeEditorDisplayMode::Detached
    );
    assert!(state.formula_text.is_detached_visible());

    // Pack detached code editor panel and verify non-empty header + prims.
    let mut det_headers = Vec::new();
    let mut det_prims = Vec::new();
    super::pack_detached_code_editor_panel(&mut state, &mut det_headers, &mut det_prims, None);
    assert_eq!(det_headers.len(), 1);
    assert!(!det_prims.is_empty());

    // Hovering detached panel routes scroll directly to code editor.
    state.last_hover_detached_code = true;
    state.formula_text.editor.viewport.visible_lines = 8;
    let before = state.formula_text.editor.viewport.scroll_line;
    state.scroll_at_hover_xy(2, 0);
    assert!(state.formula_text.editor.viewport.scroll_line > before);

    // Clicking scroll button and diagnostic binding both route cleanly.
    let (c_scroll, _) = state.handle_click_with_frame(
        action_binding(ACTION_FORMULA_SCROLL_DOWN),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c_scroll);
    state
        .formula_text
        .editor
        .push_diagnostic(12, 5, "test diag");
    let (c_diag, _) =
        state.handle_click_with_frame(formula_diag_binding(0), &frame, &pending, &epoch);
    assert!(c_diag);
    assert_eq!(state.formula_text.editor.buffer.caret_line_col(), (11, 4));

    // Clicking Dock toggles back to Embedded.
    let (c_dock, _) = state.handle_click_with_frame(
        action_binding(ACTION_FORMULA_TOGGLE_DETACH),
        &frame,
        &pending,
        &epoch,
    );
    assert!(c_dock);
    assert_eq!(
        state.formula_text.display_mode,
        CodeEditorDisplayMode::Embedded
    );
}
