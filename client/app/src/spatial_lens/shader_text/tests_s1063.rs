//! Integration tests for s-1063: shared `code_editor` (`CodeLanguage::Shader`) highlighting,
//! diagnostic jump, `NodeCatalog` (`NodeDomain::Shader`) completion, and 3D `ShaderNode`
//! spawn/wiring <-> Shader DSL text surface round-trip consistency.

use alchemy_protocol::{edit_field_id as fid, sim_capability::EDIT_SCENE, EditSpawnPrefab};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, extract_shader_root_graph, lookup_node_entry, parse_shader_dsl,
    remap_subtree_with_fixed_map, subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp,
    ExternalRefPolicy, OpTimestamp, PropValue, SceneStore, ShaderOp,
};
use glam::Vec3;

use super::ShaderTextSurfaceState;
use crate::code_editor::{
    push_code_editor_view, CodeEditorBindings, CodeEditorKey, CodeEditorLayoutParams,
    CodeEditorModifiers,
};
use crate::dual_editor::{DualEditorCommand, DualEditorInteraction, PoseSource};
use crate::node_browser::{build_node_spawn_prefab, NodeSpawnAuthContext};
use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::world_hit::Ray;

fn materialize_prefab(
    scene: &mut SceneStore,
    prefab: &EditSpawnPrefab,
    parent_override: Option<u32>,
    eid_base: u32,
    cid_base: u64,
    ts_tick: u64,
) {
    let Some(subtree) = subtree_prefab_from_edit_spawn_prefab(prefab) else {
        panic!("EditSpawnPrefab must pass wire validation");
    };
    let entity_map: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .map(|n| (n.local_entity_id, eid_base + n.local_entity_id))
        .collect();
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .map(|c| (c.local_component_id, cid_base + c.local_component_id))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &subtree.prefab,
        Some(parent_override),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(ts_tick, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(apply_duplicate_plan_sparse(scene, &plan));
    for n in &prefab.nodes {
        let eid = eid_base + n.local_entity_id;
        for (key, val) in [
            (fid::POS_X, PropValue::F32(n.x as f32)),
            (fid::POS_Y, PropValue::F32(n.y as f32)),
            (fid::POS_Z, PropValue::F32(n.z as f32)),
        ] {
            let _ = scene.apply_sparse(CrdtOp::SetProperty {
                node: eid,
                prop_key: key,
                value: val,
                ts: OpTimestamp::new(ts_tick + 1, 1),
            });
        }
    }
}

fn seed_unpacked_shader_root(scene: &mut SceneStore, root_eid: u32, root_cid: u64) {
    let ts = OpTimestamp::new(1, 1);
    let _ = scene.apply_sparse(CrdtOp::SpawnNode {
        node: root_eid,
        parent: None,
        ts,
    });
    let _ = scene.apply_sparse(CrdtOp::AttachComponent {
        component_id: root_cid,
        owner: root_eid,
        kind: ComponentKind::ShaderRoot,
        ts,
    });
    let _ = scene.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: root_cid,
        prop_key: fid::SHADER_ROOT_UNPACKED,
        value: PropValue::Bool(true),
        ts,
    });
}

#[test]
fn shader_code_editor_highlight_diag_jump_catalog_completion_and_3d_sync() {
    let mut scene = SceneStore::new();
    seed_unpacked_shader_root(&mut scene, 10, 100);

    // 1. Spawn Const + Add + SurfaceOut ShaderNodes via NodeBrowser -> FluxTool under ShaderRoot 10.
    let Some(const_entry) = lookup_node_entry("shader.input.const") else {
        panic!("shader.input.const must exist");
    };
    let Some(add_entry) = lookup_node_entry("shader.math.add") else {
        panic!("shader.math.add must exist");
    };
    let Some(out_entry) = lookup_node_entry("shader.output.surface_out") else {
        panic!("shader.output.surface_out must exist");
    };
    let Some(color_entry) = lookup_node_entry("shader.param.color") else {
        panic!("shader.param.color must exist");
    };
    let auth = NodeSpawnAuthContext {
        read_only: false,
        edit_caps: EDIT_SCENE,
        scene_flags: 0,
    };

    let Some(const_prefab) = build_node_spawn_prefab(
        &scene,
        const_entry,
        Vec3::new(0.0, 1.0, 0.0),
        Some(10),
        auth,
    ) else {
        panic!("Const ShaderNode spawn must succeed");
    };
    materialize_prefab(&mut scene, &const_prefab, Some(10), 110, 1100, 10);
    let const_cid = 1101_u64;

    let Some(add_prefab) =
        build_node_spawn_prefab(&scene, add_entry, Vec3::new(0.8, 1.0, 0.0), Some(10), auth)
    else {
        panic!("Add ShaderNode spawn must succeed");
    };
    materialize_prefab(&mut scene, &add_prefab, Some(10), 120, 1200, 20);
    let add_eid = 121_u32;
    let add_cid = 1201_u64;

    let Some(color_prefab) = build_node_spawn_prefab(
        &scene,
        color_entry,
        Vec3::new(0.0, 1.6, 0.0),
        Some(10),
        auth,
    ) else {
        panic!("ParamColor ShaderNode spawn must succeed");
    };
    materialize_prefab(&mut scene, &color_prefab, Some(10), 140, 1400, 22);
    let color_cid = 1401_u64;

    let Some(out_prefab) =
        build_node_spawn_prefab(&scene, out_entry, Vec3::new(1.6, 1.0, 0.0), Some(10), auth)
    else {
        panic!("SurfaceOut ShaderNode spawn must succeed");
    };
    materialize_prefab(&mut scene, &out_prefab, Some(10), 130, 1300, 25);
    let out_cid = 1301_u64;

    // 2. Wire Const -> Add IN_A via DualEditorInteraction and apply the resulting command.
    let mut inter = DualEditorInteraction::new();
    let const_out = Vec3::new(0.0, 1.0, 0.0) + Vec3::new(0.14, -0.0064, 0.002);
    let add_in_a = Vec3::new(0.8, 1.0, 0.0) + Vec3::new(-0.14, 0.0128, 0.002);
    let ray_to = |target: Vec3| Ray {
        origin: target + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::NEG_Z,
    };
    assert!(inter.begin_wire_drag(
        &scene,
        PoseSource::StoreOnly,
        ray_to(const_out),
        None,
        false,
    ));
    let Some(DualEditorCommand::SetComponentField {
        entity_id,
        component_id,
        field_id,
        value,
    }) = inter.end_wire_drag(&scene, PoseSource::StoreOnly, ray_to(add_in_a), false)
    else {
        panic!("expected SetComponentField wiring Const -> Add IN_A");
    };
    assert_eq!(entity_id, add_eid);
    assert_eq!(component_id, add_cid);
    assert_eq!(field_id, fid::SHADER_NODE_IN_A);
    let _ = scene.apply_sparse(CrdtOp::SetComponentProperty {
        component_id,
        prop_key: field_id,
        value,
        ts: OpTimestamp::new(30, 1),
    });
    // Also wire IN_B and SurfaceOut.albedo so the Shader graph is complete and parseable.
    let _ = scene.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: add_cid,
        prop_key: fid::SHADER_NODE_IN_B,
        value: PropValue::ComponentRef(const_cid),
        ts: OpTimestamp::new(31, 1),
    });
    let _ = scene.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: out_cid,
        prop_key: fid::SHADER_NODE_IN_A,
        value: PropValue::ComponentRef(color_cid),
        ts: OpTimestamp::new(32, 1),
    });

    // 3. Text surface sync reflects the 3D-spawned & wired ShaderNodes cleanly.
    let mut surface = ShaderTextSurfaceState::default();
    surface.sync_from_scene(&scene, Some(10));
    let synced_dsl = surface.buffer().to_owned();
    assert!(
        synced_dsl.contains(" + "),
        "expected infix `+` for Add ShaderNode in formatted DSL:\n{synced_dsl}"
    );
    assert!(synced_dsl.contains("albedo:"));
    if let Err(err) = parse_shader_dsl(&synced_dsl) {
        panic!("synced Shader DSL must parse cleanly: {err}\n{synced_dsl}");
    }

    let Some(graph) = extract_shader_root_graph(&scene, 10) else {
        panic!("ShaderGraph must extract");
    };
    assert_eq!(graph.nodes.len(), 4);
    assert!(graph
        .nodes
        .iter()
        .any(|n| n.op == ShaderOp::Add && n.inputs[0] == const_cid));

    // 4. Shared code_editor highlights Shader DSL tokens via HighlightCache.
    let mut layout = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut layout);
        let _ = push_code_editor_view(
            &mut view,
            &mut surface.editor,
            CodeEditorLayoutParams {
                x: 0.0,
                y: 0.0,
                width: 360.0,
                visible_lines: 10,
                clip_top: 0.0,
                clip_bottom: 400.0,
                hovered_binding: 0,
                border: 0xffff_ffff,
                read_only: false,
            },
            CodeEditorBindings {
                focus_binding: 1,
                scroll_up_binding: 2,
                scroll_down_binding: 3,
                scroll_left_binding: 4,
                scroll_right_binding: 5,
                diag_binding: |_| 6,
                trigger_completion_binding: 7,
                completion_binding: |_| 8,
                template_binding: |_| 9,
            },
        );
    }
    assert_eq!(surface.editor.highlight_cache.rebuild_count(), 1);
    assert!(!layout.paint.prims.is_empty());

    // 5. NodeCatalog-driven Shader completion works inside ShaderTextSurfaceState.
    surface.begin_edit(false);
    let _ = surface.on_key(CodeEditorKey::End, CodeEditorModifiers::default(), false);
    surface.on_text_input("\nlet r: Float = toon", false);
    assert!(surface.trigger_completion(false));
    assert!(surface.editor.completion.open);
    let Some(toon_idx) = surface
        .editor
        .completion
        .candidates
        .iter()
        .position(|c| c.label == "toon_ramp")
    else {
        panic!("NodeDomain::Shader completion must offer toon_ramp");
    };
    assert!(surface.confirm_completion_at(toon_idx, false));
    assert!(surface.buffer().contains("toon_ramp("));

    // 6. Syntax error produces structured diagnostic with clickable jump.
    assert!(surface.set_buffer("shader {\n  let broken = @@@;\n}\n", false));
    assert!(surface.prepare_apply(&scene, false, true).is_none());
    assert!(!surface.diagnostics().is_empty());
    assert!(surface.jump_to_diagnostic(0, false));
    assert!(surface.editor.buffer.caret_line_col().0 >= 1);

    // 7. Starter template insertion from NodeCatalog produces parseable Shader DSL.
    surface.revert();
    assert!(surface.set_buffer("", false));
    assert!(surface.insert_template_by_index(0, false));
    assert!(parse_shader_dsl(surface.buffer()).is_ok());
}
