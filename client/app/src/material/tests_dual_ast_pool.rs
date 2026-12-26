//! Dual-AST CPU `SlotPool` recycle, stale-handle fail-closed, and buffer-capacity tests (s-1093).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, ShaderOp, ShaderValueType,
};

use super::cpu::MaterialTableCpu;
use super::tests_dual_ast_sync::setup_dual_ast_root_scene;
use super::tests_dynamic_params::setup_parameterized_dual_ast_scene;
use crate::spatial_lens::frame_view::InspectorDraft;

fn complete_minimal_dual_ast_graph(store: &mut SceneStore) {
    let ts = OpTimestamp::new(2, 1);
    for (node, cid, op, vtype) in [
        (10, 300, ShaderOp::Const, ShaderValueType::Color),
        (
            11,
            301,
            ShaderOp::SurfaceOut,
            ShaderValueType::SurfaceOutput,
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: Some(3),
                ts,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: node,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_OP,
                value: PropValue::U32(op as u32),
                ts,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
                value: PropValue::U32(vtype as u32),
                ts,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 300,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.2, 0.8, 0.4, 1.0]),
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 301,
            prop_key: edit_field_id::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(300),
            ts,
        })
        .is_success());
}

#[test]
fn recycled_stale_handles_fail_closed_after_delete_reextract_and_room_switch() {
    let mut store = setup_dual_ast_root_scene();
    complete_minimal_dual_ast_graph(&mut store);
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    let Some(shader_handle) = table.dual_ast_shader_handle(200) else {
        panic!("expected live shader handle");
    };
    let Some(material_handle) = table.dual_ast_material_handle(100) else {
        panic!("expected live material handle");
    };
    assert!(table.dual_ast_shader_by_handle(shader_handle).is_some());
    assert!(table.dual_ast_material_by_handle(material_handle).is_some());

    // Shader re-extract: const color change rebuilds Dual-AST slots.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 300,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.9, 0.1, 0.2, 1.0]),
            ts: OpTimestamp::new(3, 1),
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert!(
        table.dual_ast_shader_by_handle(shader_handle).is_none(),
        "stale shader handle must fail closed after re-extract"
    );
    assert!(
        table.dual_ast_material_by_handle(material_handle).is_none(),
        "stale material handle must fail closed after re-extract"
    );
    let Some(reextract_shader) = table.dual_ast_shader_handle(200) else {
        panic!("shader must be live again after re-extract");
    };
    assert_ne!(reextract_shader.generation(), shader_handle.generation());
    assert!(table.dual_ast_shaders().get(&200).is_some());

    // Delete Dual-AST material reference (switch MeshRenderer to unresolved / empty room).
    let empty = SceneStore::new();
    assert!(table.sync_from_scene(&empty, None, None));
    assert!(table.dual_ast_shader_by_handle(reextract_shader).is_none());
    assert!(table.dual_ast_shaders().get(&200).is_none());
    assert!(table.dual_ast_materials().get(&100).is_none());
    assert_eq!(table.resolve_entity_dual_ast_root(1), None);

    // Room switch back: new live handles, old generations remain invalid.
    assert!(table.sync_from_scene(&store, None, None));
    assert!(table.dual_ast_shader_by_handle(shader_handle).is_none());
    assert!(table.dual_ast_shader_by_handle(reextract_shader).is_none());
    assert!(table.dual_ast_shaders().contains_key(&200));
    assert!(table.dual_ast_materials().contains_key(&100));
    assert_eq!(
        table.resolve_entity(1),
        super::cpu::EntityMaterialSlot::Pbs(1)
    );
}

#[test]
fn recycle_cycle_retains_wgsl_and_uniform_buffer_capacity() {
    let mut store = setup_dual_ast_root_scene();
    complete_minimal_dual_ast_graph(&mut store);
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    let Some((wgsl_cap, default_cap)) = table.dual_ast_shader_buffer_capacities(200) else {
        panic!("expected shader buffer capacities");
    };
    let Some(uniform_cap) = table.dual_ast_material_uniform_capacity(100) else {
        panic!("expected material uniform capacity");
    };
    assert!(wgsl_cap > 0);
    assert!(default_cap > 0);
    assert!(uniform_cap > 0);

    let empty = SceneStore::new();
    for _ in 0..8 {
        assert!(table.sync_from_scene(&empty, None, None));
        assert!(table.dual_ast_shaders().is_empty());
        assert!(table.dual_ast_materials().is_empty());
        assert_eq!(table.dual_ast_materials().len(), 0);
        assert!(table.sync_from_scene(&store, None, None));
        assert_eq!(table.dual_ast_materials().len(), 1);
        let Some((wgsl_cap_after, default_cap_after)) =
            table.dual_ast_shader_buffer_capacities(200)
        else {
            panic!("expected shader capacities after reuse");
        };
        let Some(uniform_cap_after) = table.dual_ast_material_uniform_capacity(100) else {
            panic!("expected material uniform capacity after reuse");
        };
        assert_eq!(wgsl_cap_after, wgsl_cap);
        assert_eq!(default_cap_after, default_cap);
        assert_eq!(uniform_cap_after, uniform_cap);
    }
}

#[test]
fn dual_ast_slot_recycle_microbench_keeps_capacity_across_rebuilds() {
    let mut store = setup_dual_ast_root_scene();
    complete_minimal_dual_ast_graph(&mut store);
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    let Some((wgsl_cap, default_cap)) = table.dual_ast_shader_buffer_capacities(200) else {
        panic!("expected shader buffer capacities");
    };
    let Some(uniform_cap) = table.dual_ast_material_uniform_capacity(100) else {
        panic!("expected material uniform capacity");
    };

    let empty = SceneStore::new();
    let started = std::time::Instant::now();
    for _ in 0..64 {
        assert!(table.sync_from_scene(&empty, None, None));
        assert!(table.sync_from_scene(&store, None, None));
    }
    let _elapsed = started.elapsed();

    let Some((wgsl_cap_after, default_cap_after)) = table.dual_ast_shader_buffer_capacities(200)
    else {
        panic!("expected shader capacities after microbench");
    };
    let Some(uniform_cap_after) = table.dual_ast_material_uniform_capacity(100) else {
        panic!("expected material uniform capacity after microbench");
    };
    assert_eq!(wgsl_cap_after, wgsl_cap);
    assert_eq!(default_cap_after, default_cap);
    assert_eq!(uniform_cap_after, uniform_cap);
}

#[test]
fn steady_drag_scrub_reuses_uniform_capacity_without_realloc() {
    let store = setup_parameterized_dual_ast_scene();
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    let Some(uniform_cap) = table.dual_ast_material_uniform_capacity(100) else {
        panic!("expected material uniform capacity");
    };
    let Some((wgsl_cap, default_cap)) = table.dual_ast_shader_buffer_capacities(200) else {
        panic!("expected shader buffer capacities");
    };

    for step in 1..=24 {
        let value = 0.5 + (step as f32) * 0.01;
        let draft = InspectorDraft::DynamicShaderParam {
            entity_id: 2,
            component_id: 100,
            param_name: "intensity".to_owned(),
            value_type: ShaderValueType::Float,
            sub_slot: 0,
            binding: 0,
            start_u: 0.0,
            base_value: [0.5, 0.0, 0.0, 0.0],
            current_value: [value, 0.0, 0.0, 0.0],
            base_params: alchemy_shared_sim::MaterialDynamicParams::default(),
        };
        assert!(table.sync_from_scene(&store, None, Some(&draft)));
        let Some(uniform_cap_after) = table.dual_ast_material_uniform_capacity(100) else {
            panic!("expected material uniform capacity during scrub");
        };
        let Some((wgsl_cap_after, default_cap_after)) =
            table.dual_ast_shader_buffer_capacities(200)
        else {
            panic!("expected shader capacities during scrub");
        };
        assert_eq!(uniform_cap_after, uniform_cap);
        assert_eq!(wgsl_cap_after, wgsl_cap);
        assert_eq!(default_cap_after, default_cap);
        assert!(table.dual_ast_materials().get(&100).is_some());
        assert_eq!(table.resolve_entity_dual_ast_root(1), Some(200));
    }
}
