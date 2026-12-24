//! Unit & E2E tests for Spatial Lens Shader DSL text surface state machine,
//! UI integration, remote-change protection, and MaterialTableCpu + AsyncPsoCacheCore roundtrip (s-1051).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, edit_reject, DuplicateComponentMapping, DuplicateEntityMapping, EditCommit,
    EditOp, EditSpawnPrefab,
};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, builtin_liltoon_dsl, builtin_pbs_dsl, extract_shader_root_graph,
    format_shader_dsl, lookup_field_spec, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp,
    PropValue, SceneStore, ShaderMode, SHADER_ROOT_SCHEMA_VERSION_V1, TRASH_ENTITY_ID,
};

use super::commit::{ShaderApplyDispatch, ShaderApplyPhase};
use super::state::{ShaderEditorDisplayMode, ShaderTextSurfaceState};
use super::ui::pack_detached_shader_code_editor_panel;
use crate::material::{validate_dual_ast_wgsl, AsyncPsoCacheCore, MaterialTableCpu, PsoBuildState};
use crate::spatial_lens::binding::{
    action_binding, ACTION_SHADER_APPLY, ACTION_SHADER_TEMPLATE_LILTOON,
    ACTION_SHADER_TEMPLATE_PBS, ACTION_SHADER_TOGGLE_DETACH,
};
use crate::spatial_lens::extract::{InspectorAction, SpatialLensState};
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::sync::epoch_view::EpochViewState;
use alchemy_client_core::pending_edits::PendingEditOverlay;

fn make_shader_scene() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    for node in [1, 2, 3] {
        store.apply_sparse(CrdtOp::SpawnNode {
            node,
            parent: None,
            ts,
        });
    }
    for (owner, component_id, kind) in [
        (1, 10, ComponentKind::MeshRenderer),
        (2, 100, ComponentKind::Material),
        (3, 200, ComponentKind::ShaderRoot),
    ] {
        store.apply_sparse(CrdtOp::AttachComponent {
            owner,
            component_id,
            kind,
            ts,
        });
    }
    let props = [
        (
            10,
            edit_field_id::MESH_RENDERER_MATERIAL,
            PropValue::ComponentRef(100),
        ),
        (
            100,
            edit_field_id::MATERIAL_SHADER_REF,
            PropValue::ComponentRef(200),
        ),
        (
            200,
            edit_field_id::SHADER_ROOT_MODE,
            PropValue::U32(ShaderMode::Pbs as u32),
        ),
        (
            200,
            edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
        ),
    ];
    for (component_id, prop_key, value) in props {
        store.apply_sparse(CrdtOp::SetComponentProperty {
            component_id,
            prop_key,
            value,
            ts,
        });
    }
    store
}

struct MockHost {
    store: SceneStore,
    lamport: u64,
    next_eid: u32,
    next_cid: u64,
    positions: BTreeMap<u32, [f64; 3]>,
}

impl MockHost {
    fn new(store: SceneStore) -> Self {
        Self {
            store,
            lamport: 10,
            next_eid: 50,
            next_cid: 500,
            positions: BTreeMap::new(),
        }
    }

    fn next_ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp::new(self.lamport, 1)
    }

    fn apply_phase_a(&mut self, op_id: u64, spawn: &EditSpawnPrefab) -> Result<EditCommit, String> {
        let doc = subtree_prefab_from_edit_spawn_prefab(spawn)
            .ok_or_else(|| "invalid spawn prefab".to_owned())?;
        let mut entity_map = Vec::with_capacity(doc.prefab.nodes.len());
        for node in &doc.prefab.nodes {
            let new_eid = self.next_eid;
            self.next_eid += 1;
            entity_map.push((node.entity_id, new_eid));
            self.positions.insert(new_eid, [0.0, 0.0, 0.0]);
        }
        let mut component_map = Vec::with_capacity(doc.prefab.components.len());
        for comp in &doc.prefab.components {
            let new_cid = self.next_cid;
            self.next_cid += 1;
            component_map.push((comp.component_id, new_cid));
        }
        let parent = (spawn.parent_entity_id != 0).then_some(spawn.parent_entity_id);
        let ts = self.next_ts();
        let plan = remap_subtree_with_fixed_map(
            &doc.prefab,
            Some(parent),
            &entity_map,
            &component_map,
            ExternalRefPolicy::Clear,
            ts,
        )
        .ok_or_else(|| "remap failed".to_owned())?;
        apply_duplicate_plan_sparse(&mut self.store, &plan);
        let mut sp_out = spawn.clone();
        sp_out.entity_remap = entity_map
            .iter()
            .map(|&(old, new)| DuplicateEntityMapping {
                old_entity_id: old,
                new_entity_id: new,
            })
            .collect();
        sp_out.component_remap = component_map
            .iter()
            .map(|&(old, new)| DuplicateComponentMapping {
                old_component_id: old,
                new_component_id: new,
            })
            .collect();
        Ok(EditCommit {
            op_id,
            reject_reason: edit_reject::NONE,
            ops: vec![EditOp {
                op: Some(Op::SpawnPrefab(sp_out)),
            }],
            ..Default::default()
        })
    }

    fn apply_phase_b(&mut self, op_id: u64, ops: &[EditOp]) -> Result<EditCommit, String> {
        for edit_op in ops {
            let Some(ref op) = edit_op.op else {
                return Err("empty EditOp".to_owned());
            };
            let ts = self.next_ts();
            match op {
                Op::SetField(f) => {
                    let spec = lookup_field_spec(f.field_id)
                        .ok_or_else(|| format!("unknown field {}", f.field_id))?;
                    let prop = spec
                        .decode_and_validate(&f.value)
                        .ok_or_else(|| format!("invalid field {}", f.field_id))?;
                    if f.component_id == 0 {
                        self.store.apply_sparse(CrdtOp::SetProperty {
                            ts,
                            node: f.entity_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    } else {
                        self.store.apply_sparse(CrdtOp::SetComponentProperty {
                            ts,
                            component_id: f.component_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    }
                }
                Op::Reparent(r) => {
                    let new_parent =
                        (r.new_parent_entity_id != 0).then_some(r.new_parent_entity_id);
                    self.store.apply_sparse(CrdtOp::MoveNode {
                        ts,
                        node: r.child_entity_id,
                        new_parent,
                    });
                }
                Op::Despawn(d) => {
                    self.store.apply_sparse(CrdtOp::MoveNode {
                        ts,
                        node: d.entity_id,
                        new_parent: Some(TRASH_ENTITY_ID),
                    });
                    self.positions.remove(&d.entity_id);
                }
                other => return Err(format!("unexpected Phase B op: {other:?}")),
            }
        }
        Ok(EditCommit {
            op_id,
            reject_reason: edit_reject::NONE,
            ..Default::default()
        })
    }
}

#[test]
fn sync_preserves_dirty_buffer_on_remote_change_and_revert_restores_latest() -> Result<(), String> {
    let mut host = MockHost::new(make_shader_scene());
    let mut surface = ShaderTextSurfaceState::default();
    surface.sync_from_scene(&host.store, Some(3));
    assert_eq!(surface.root_entity_id, Some(3));
    assert!(!surface.dirty);

    // Local edit makes buffer dirty.
    assert!(surface.set_buffer("param local_edit: float = 0.5;\n", false));
    assert!(surface.dirty);
    assert!(!surface.remote_changed_while_dirty);

    // Remote peer applies PBS template onto the same ShaderRoot.
    let remote_plan = alchemy_shared_sim::plan_shader_text_diff(&host.store, 3, builtin_pbs_dsl())
        .map_err(|e| e.to_string())?;
    let sp = remote_plan
        .phase_a_spawn
        .as_ref()
        .ok_or_else(|| "missing remote spawn".to_owned())?;
    let commit_a = host.apply_phase_a(1, sp)?;
    let (er, cr) = super::commit::extract_spawn_remaps(&commit_a)
        .ok_or_else(|| "missing remaps".to_owned())?;
    let ops_b = remote_plan
        .resolve_phase_b_ops(&er, &cr)
        .map_err(|e| e.to_string())?;
    let _ = host.apply_phase_b(2, &ops_b)?;

    // Syncing from scene must preserve local dirty buffer and flag remote_changed_while_dirty.
    surface.sync_from_scene(&host.store, Some(3));
    assert_eq!(surface.buffer(), "param local_edit: float = 0.5;\n");
    assert!(surface.dirty);
    assert!(surface.remote_changed_while_dirty);

    // Revert restores the latest remote canonical snapshot.
    surface.revert();
    assert!(!surface.dirty);
    assert!(!surface.remote_changed_while_dirty);
    assert_eq!(surface.buffer(), builtin_pbs_dsl());
    Ok(())
}

#[test]
fn read_only_missing_cap_and_parse_errors_fail_closed_with_diagnostics() {
    let store = make_shader_scene();
    let mut surface = ShaderTextSurfaceState::default();
    surface.sync_from_scene(&store, Some(3));

    // read_only blocks edit, template expansion, and Apply.
    assert!(!surface.set_buffer("param a: float = 1.0;\n", true));
    assert!(!surface.expand_liltoon_template(true));
    assert!(!surface.expand_pbs_template(true));
    assert!(surface.prepare_apply(&store, true, true).is_none());
    assert!(!surface.diagnostics().is_empty());

    // Missing EDIT_SCENE blocks Apply fail-closed (zero Ops).
    assert!(surface.expand_pbs_template(false));
    assert!(surface.prepare_apply(&store, false, false).is_none());
    assert!(surface.diagnostics()[0].message.contains("EDIT_SCENE"));

    // Syntax error records 1-based line/col and supports clickable diagnostic jump.
    assert!(surface.set_buffer("param a: float = 1.0;\nparam bad: float = ;\n", false));
    assert!(surface.prepare_apply(&store, false, true).is_none());
    assert_eq!(surface.diagnostics().len(), 1);
    assert_eq!(surface.diagnostics()[0].line, 2);
    assert!(surface.diagnostics()[0].column > 1);
    assert!(surface.jump_to_diagnostic(0, false));
    // `caret_line_col()` returns 0-based (line, col); 1-based diagnostic line 2 maps to index 1.
    assert_eq!(surface.editor.buffer.caret_line_col().0, 1);
}

#[test]
fn template_buttons_and_detached_panel_pack_work_via_spatial_lens() {
    let store = make_shader_scene();
    let epoch = EpochViewState::default();
    let frame = FrameViewPair::new(epoch.display_frame_snapshot(), Arc::new(store));
    let pending = PendingEditOverlay::default();

    let mut state = SpatialLensState::default();
    state.visible = true;
    state.selected_entity_id = Some(3);
    state.shader_text.sync_from_scene(&frame.scene, Some(3));

    let click = |st: &mut SpatialLensState, act: u16| {
        st.handle_click_with_held_ref(action_binding(act), &frame, &pending, &epoch, None)
    };
    let (c1, a1) = click(&mut state, ACTION_SHADER_TEMPLATE_LILTOON);
    assert!(c1 && a1.is_none() && state.shader_text.buffer() == builtin_liltoon_dsl());
    let (c2, _) = click(&mut state, ACTION_SHADER_TEMPLATE_PBS);
    assert!(c2 && state.shader_text.buffer() == builtin_pbs_dsl());
    let (c3, a3) = click(&mut state, ACTION_SHADER_APPLY);
    assert!(
        c3 && matches!(
            a3,
            Some(InspectorAction::ApplyShaderText { root_entity_id: 3 })
        )
    );
    let (c4, _) = click(&mut state, ACTION_SHADER_TOGGLE_DETACH);
    assert!(c4 && state.shader_text.display_mode == ShaderEditorDisplayMode::Detached);
    let (mut headers, mut prims) = (Vec::new(), Vec::new());
    pack_detached_shader_code_editor_panel(&mut state, &mut headers, &mut prims, None);
    assert_eq!(headers.len(), 1);
    assert!(!prims.is_empty());
}

#[test]
fn two_phase_apply_e2e_roundtrip_updates_scene_format_wgsl_and_async_pso() -> Result<(), String> {
    let mut host = MockHost::new(make_shader_scene());
    let mut surface = ShaderTextSurfaceState::default();
    surface.sync_from_scene(&host.store, Some(3));

    // Step 1: Expand standard lilToon template and run Phase A -> Phase B Apply.
    assert!(surface.expand_liltoon_template(false));
    let dispatch_a = surface
        .prepare_apply(&host.store, false, true)
        .ok_or_else(|| "expected Phase A dispatch".to_owned())?;
    let (spawn_prefab, plan) = match dispatch_a {
        ShaderApplyDispatch::PhaseASpawnPrefab { spawn_prefab, plan } => (spawn_prefab, plan),
        ShaderApplyDispatch::PhaseBBatch { .. } => {
            return Err("expected Phase A spawn".to_owned());
        }
    };
    surface.mark_phase_a_in_flight(10, plan);
    let commit_a = host.apply_phase_a(10, &spawn_prefab)?;
    let dispatch_b = surface
        .on_edit_commit(&commit_a)
        .ok_or_else(|| "expected Phase B dispatch".to_owned())?;
    let ops_b = match dispatch_b {
        ShaderApplyDispatch::PhaseBBatch { ops } => ops,
        ShaderApplyDispatch::PhaseASpawnPrefab { .. } => {
            return Err("expected Phase B batch".to_owned());
        }
    };
    surface.mark_phase_b_in_flight(11);
    let commit_b = host.apply_phase_b(11, &ops_b)?;
    assert!(surface.on_edit_commit(&commit_b).is_none());
    assert_eq!(surface.apply_phase, ShaderApplyPhase::Idle);
    assert!(!surface.dirty);

    // Record existing node IDs and simulated 3D coordinates.
    let g1 =
        extract_shader_root_graph(&host.store, 3).ok_or_else(|| "extract g1 failed".to_owned())?;
    assert!(g1.is_valid());
    assert_eq!(format_shader_dsl(&g1), builtin_liltoon_dsl());
    let base_node_v1 = g1
        .nodes
        .iter()
        .find(|n| n.name == "base_color")
        .ok_or_else(|| "missing base_color".to_owned())?;
    host.positions
        .insert(base_node_v1.owner_entity_id, [1.25, 2.5, -0.75]);

    // Step 2: Edit parameter default only -> existing-only single Phase B batch preserves ID & 3D pos.
    surface.sync_from_scene(&host.store, Some(3));
    let edited = builtin_liltoon_dsl().replace(
        "color(1.0, 1.0, 1.0, 1.0);\nparam shadow_color",
        "color(0.8, 0.9, 1.0, 1.0);\nparam shadow_color",
    );
    assert!(surface.set_buffer(&edited, false));
    let dispatch_edit = surface
        .prepare_apply(&host.store, false, true)
        .ok_or_else(|| "expected existing-only Phase B dispatch".to_owned())?;
    let ops_edit = match dispatch_edit {
        ShaderApplyDispatch::PhaseBBatch { ops } => ops,
        ShaderApplyDispatch::PhaseASpawnPrefab { .. } => {
            return Err("existing-only edit must not trigger Phase A".to_owned());
        }
    };
    surface.mark_phase_b_in_flight(12);
    let commit_edit = host.apply_phase_b(12, &ops_edit)?;
    assert!(surface.on_edit_commit(&commit_edit).is_none());

    let g2 =
        extract_shader_root_graph(&host.store, 3).ok_or_else(|| "extract g2 failed".to_owned())?;
    assert!(g2.is_valid());
    let base_node_v2 = g2
        .nodes
        .iter()
        .find(|n| n.name == "base_color")
        .ok_or_else(|| "missing base_color v2".to_owned())?;
    assert_eq!(base_node_v2.owner_entity_id, base_node_v1.owner_entity_id);
    assert_eq!(base_node_v2.component_id, base_node_v1.component_id);
    assert_eq!(
        host.positions.get(&base_node_v2.owner_entity_id),
        Some(&[1.25, 2.5, -0.75])
    );
    assert_eq!(format_shader_dsl(&g2), edited);

    // Step 3: Sync MaterialTableCpu -> validate WGSL -> run AsyncPsoCacheCore to Ready.
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&host.store, None, None));
    assert_eq!(table.resolve_entity_dual_ast_root(1), Some(200));
    let entry = table
        .dual_ast_shaders()
        .get(&200)
        .ok_or_else(|| "missing DualAstShaderEntry".to_owned())?;
    validate_dual_ast_wgsl(&entry.wgsl).map_err(|e| format!("WGSL invalid: {e:?}"))?;

    let mut pso_cache: AsyncPsoCacheCore<()> =
        AsyncPsoCacheCore::new(Arc::new(|wgsl: &str| validate_dual_ast_wgsl(wgsl)), 2, 8);
    assert_eq!(
        pso_cache.request(entry.wgsl_hash, &entry.wgsl),
        PsoBuildState::Pending
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        pso_cache.poll_completed();
        if pso_cache.get_ready(&entry.wgsl_hash).is_some() {
            break;
        }
        if Instant::now() >= deadline {
            return Err("async PSO build timed out".to_owned());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[test]
fn phase_a_and_phase_b_reject_surface_diagnostics_cleanly() -> Result<(), String> {
    let store = make_shader_scene();
    let mut surface = ShaderTextSurfaceState::default();
    surface.sync_from_scene(&store, Some(3));
    assert!(surface.expand_pbs_template(false));

    let plan = match surface.prepare_apply(&store, false, true) {
        Some(ShaderApplyDispatch::PhaseASpawnPrefab { plan, .. }) => plan,
        _ => return Err("expected Phase A".to_owned()),
    };
    surface.mark_phase_a_in_flight(50, plan);
    let rej_a = EditCommit {
        op_id: 50,
        reject_reason: edit_reject::SOFT_LEASE,
        ..Default::default()
    };
    assert!(surface.on_edit_commit(&rej_a).is_none());
    assert!(matches!(
        surface.apply_phase,
        ShaderApplyPhase::Failed {
            phase_b_partial: false,
            ..
        }
    ));

    // Phase B reject sets phase_b_partial = true.
    surface.mark_phase_b_in_flight(51);
    let rej_b = EditCommit {
        op_id: 51,
        reject_reason: edit_reject::AUTH,
        ..Default::default()
    };
    assert!(surface.on_edit_commit(&rej_b).is_none());
    assert!(matches!(
        surface.apply_phase,
        ShaderApplyPhase::Failed {
            phase_b_partial: true,
            ..
        }
    ));
    Ok(())
}
