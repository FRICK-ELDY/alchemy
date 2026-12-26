//! Unit tests for Dual-AST per-material dynamic parameter overrides,
//! zero-PSO-rebuild scrub updates, and multi-material / multi-entity sharing (s-1050).

use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, DynamicParamValue, MaterialDynamicParams, OpTimestamp, PropValue,
    SceneStore, ShaderOp, ShaderValueType,
};

use super::async_pso::{validate_dual_ast_wgsl, AsyncPsoCacheCore, PsoBuildState};
use super::tests_dual_ast_sync::setup_dual_ast_root_scene;
use super::MaterialTableCpu;
use crate::spatial_lens::frame_view::InspectorDraft;

pub(super) fn setup_parameterized_dual_ast_scene() -> SceneStore {
    let mut store = setup_dual_ast_root_scene();
    let ts2 = OpTimestamp::new(2, 1);
    for (node, cid, name, op, vtype) in [
        (
            10,
            300,
            "tint",
            ShaderOp::ParamColor,
            ShaderValueType::Color,
        ),
        (
            11,
            301,
            "intensity",
            ShaderOp::ParamFloat,
            ShaderValueType::Float,
        ),
        (
            12,
            302,
            "surface_out",
            ShaderOp::SurfaceOut,
            ShaderValueType::SurfaceOutput,
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: Some(3),
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetProperty {
                node,
                prop_key: edit_field_id::NODE_NAME,
                value: PropValue::Bytes(name.as_bytes().to_vec()),
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: node,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
                value: PropValue::U32(vtype as u32),
                ts: ts2,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 300,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.2, 0.4, 0.6, 1.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 301,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.5, 0.0, 0.0, 0.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 302,
            prop_key: edit_field_id::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(300),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 302,
            prop_key: edit_field_id::SHADER_NODE_IN_C,
            value: PropValue::ComponentRef(301),
            ts: ts2,
        })
        .is_success());
    store
}

fn read_uniform_f32(bytes: &[u8], offset: u32) -> f32 {
    let start = offset as usize;
    let Ok(raw) = <[u8; 4]>::try_from(&bytes[start..start + 4]) else {
        panic!("uniform offset {offset} out of bounds");
    };
    f32::from_le_bytes(raw)
}

#[test]
fn dynamic_param_scrub_updates_uniform_bytes_only_with_zero_pso_rebuilds() {
    let mut store = setup_parameterized_dual_ast_scene();
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    let Some(entry_initial) = table.dual_ast_shaders().get(&200).cloned() else {
        panic!("expected DualAstShaderEntry for ShaderRoot(200)");
    };
    let Some(inst_initial) = table.dual_ast_materials().get(&100).cloned() else {
        panic!("expected DualAstMaterialInstance for Material(100)");
    };
    let Some(intensity_field) = entry_initial.layout.find_field("intensity") else {
        panic!("expected intensity uniform field");
    };
    assert!(
        (read_uniform_f32(&inst_initial.uniform_bytes, intensity_field.byte_offset) - 0.5).abs()
            < 1e-6
    );

    // Build PSO once and wait until Ready.
    let mut pso_cache: AsyncPsoCacheCore<()> =
        AsyncPsoCacheCore::new(Arc::new(|wgsl: &str| validate_dual_ast_wgsl(wgsl)), 2, 8);
    assert_eq!(
        pso_cache.request(entry_initial.wgsl_hash, &entry_initial.wgsl),
        PsoBuildState::Pending
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        pso_cache.poll_completed();
        if pso_cache.get_ready(&entry_initial.wgsl_hash).is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "PSO build timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(pso_cache.compile_dispatch_count(), 1);

    // 1) Scrub draft update: uniform bytes change immediately, wgsl_hash unchanged, PSO rebuilds = 0.
    let draft = InspectorDraft::DynamicShaderParam {
        entity_id: 2,
        component_id: 100,
        param_name: "intensity".to_owned(),
        value_type: ShaderValueType::Float,
        sub_slot: 0,
        binding: 0,
        start_u: 0.0,
        base_value: [0.5, 0.0, 0.0, 0.0],
        current_value: [0.85, 0.0, 0.0, 0.0],
        base_params: MaterialDynamicParams::default(),
    };
    assert!(table.sync_from_scene(&store, None, Some(&draft)));
    let Some(entry_scrub) = table.dual_ast_shaders().get(&200) else {
        panic!("expected DualAstShaderEntry during scrub");
    };
    let Some(inst_scrub) = table.dual_ast_materials().get(&100) else {
        panic!("expected DualAstMaterialInstance during scrub");
    };
    assert_eq!(entry_scrub.wgsl_hash, entry_initial.wgsl_hash);
    assert_ne!(inst_scrub.uniform_hash, inst_initial.uniform_hash);
    assert!(
        (read_uniform_f32(&inst_scrub.uniform_bytes, intensity_field.byte_offset) - 0.85).abs()
            < 1e-6
    );
    assert_eq!(
        pso_cache.request(entry_scrub.wgsl_hash, &entry_scrub.wgsl),
        PsoBuildState::Ready
    );
    assert_eq!(pso_cache.compile_dispatch_count(), 1);

    // 2) Committed dynamic params override + unknown removed key ignored fail-closed.
    let mut overrides = MaterialDynamicParams::new();
    assert!(overrides
        .set("intensity", DynamicParamValue::Float(0.25))
        .is_ok());
    assert!(overrides
        .set("tint", DynamicParamValue::Color([0.9, 0.1, 0.2, 1.0]))
        .is_ok());
    assert!(overrides
        .set("removed_param", DynamicParamValue::Float(99.0))
        .is_ok());
    let Ok(packed) = overrides.encode() else {
        panic!("encoding overrides must succeed");
    };
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
            value: PropValue::Bytes(packed),
            ts: OpTimestamp::new(3, 1),
        })
        .is_success());

    assert!(table.sync_from_scene(&store, None, None));
    let Some(entry_committed) = table.dual_ast_shaders().get(&200) else {
        panic!("expected DualAstShaderEntry after commit");
    };
    let Some(inst_committed) = table.dual_ast_materials().get(&100) else {
        panic!("expected DualAstMaterialInstance after commit");
    };
    assert_eq!(entry_committed.wgsl_hash, entry_initial.wgsl_hash);
    assert!(
        (read_uniform_f32(&inst_committed.uniform_bytes, intensity_field.byte_offset) - 0.25).abs()
            < 1e-6
    );
    let Some(tint_field) = entry_committed.layout.find_field("tint") else {
        panic!("expected tint uniform field");
    };
    assert!(
        (read_uniform_f32(&inst_committed.uniform_bytes, tint_field.byte_offset) - 0.9).abs()
            < 1e-6
    );
    assert_eq!(
        pso_cache.request(entry_committed.wgsl_hash, &entry_committed.wgsl),
        PsoBuildState::Ready
    );
    assert_eq!(
        pso_cache.compile_dispatch_count(),
        1,
        "dynamic parameter updates must never trigger a PSO rebuild"
    );
}

#[test]
fn shared_shader_root_keeps_independent_material_uniforms_and_shared_material_propagates() {
    let mut store = setup_parameterized_dual_ast_scene();
    // Entity 20 owns a second Material (cid 101) referencing the same ShaderRoot (cid 200).
    // Entity 21 shares Material cid 100 via MeshRenderer.Material.
    let ts = OpTimestamp::new(10, 1);
    for (eid, name) in [(20u32, "MatB"), (21u32, "ShareA")] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: None,
                ts,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetProperty {
                node: eid,
                prop_key: edit_field_id::NODE_NAME,
                value: PropValue::Bytes(name.as_bytes().to_vec()),
                ts,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 20,
            component_id: 101,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(200),
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 21,
            component_id: 102,
            kind: ComponentKind::MeshRenderer,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 102,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(100),
            ts,
        })
        .is_success());

    let mut p_a = MaterialDynamicParams::new();
    assert!(p_a.set("intensity", DynamicParamValue::Float(0.2)).is_ok());
    let mut p_b = MaterialDynamicParams::new();
    assert!(p_b.set("intensity", DynamicParamValue::Float(0.8)).is_ok());
    let (Ok(enc_a), Ok(enc_b)) = (p_a.encode(), p_b.encode()) else {
        panic!("encoding dynamic params must succeed");
    };
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
            value: PropValue::Bytes(enc_a),
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
            value: PropValue::Bytes(enc_b),
            ts,
        })
        .is_success());

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.dual_ast_shaders().len(), 1);
    assert_eq!(table.resolve_entity_dual_ast_material(1), Some(100));
    assert_eq!(table.resolve_entity_dual_ast_material(20), Some(101));
    assert_eq!(table.resolve_entity_dual_ast_material(21), Some(100));

    let Some(entry) = table.dual_ast_shaders().get(&200) else {
        panic!("expected shared ShaderRoot(200) entry");
    };
    let Some(field) = entry.layout.find_field("intensity") else {
        panic!("expected intensity field");
    };
    let (Some(inst_a), Some(inst_b)) = (
        table.dual_ast_materials().get(&100),
        table.dual_ast_materials().get(&101),
    ) else {
        panic!("expected independent Material(100) and Material(101) instances");
    };
    assert_eq!(inst_a.shader_root_cid, 200);
    assert_eq!(inst_b.shader_root_cid, 200);
    assert_ne!(inst_a.uniform_hash, inst_b.uniform_hash);
    assert!((read_uniform_f32(&inst_a.uniform_bytes, field.byte_offset) - 0.2).abs() < 1e-6);
    assert!((read_uniform_f32(&inst_b.uniform_bytes, field.byte_offset) - 0.8).abs() < 1e-6);
}
