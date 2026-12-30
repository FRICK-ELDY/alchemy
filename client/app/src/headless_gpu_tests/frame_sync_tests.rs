//! Headless `SceneGpu::sync_frame_start` applies material, light, and Dual-AST state (s-1215).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, ShaderMode, ShaderOp,
    ShaderValueType,
};

use crate::material::EntityMaterialSlot;
use crate::mesh::unit_cube_cpu_mesh;
use crate::scene::{SceneGpu, SharedState};
use crate::spatial_lens::FrameViewPair;

use super::harness::HeadlessGpu;

fn complete_dual_ast_graph(store: &mut SceneStore) -> Result<(), String> {
    let ts2 = OpTimestamp::new(2, 1);
    for (node, cid, op, vtype) in [
        (10, 300, ShaderOp::Const, ShaderValueType::Color),
        (
            11,
            301,
            ShaderOp::SurfaceOut,
            ShaderValueType::SurfaceOutput,
        ),
    ] {
        if !store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: Some(3),
                ts: ts2,
            })
            .is_success()
        {
            return Err(format!("failed to spawn shader node {node}"));
        }
        if !store
            .apply(CrdtOp::AttachComponent {
                owner: node,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts: ts2,
            })
            .is_success()
        {
            return Err(format!("failed to attach ShaderNode {cid}"));
        }
        for (prop_key, value) in [
            (edit_field_id::SHADER_NODE_OP, PropValue::U32(op as u32)),
            (
                edit_field_id::SHADER_NODE_VALUE_TYPE,
                PropValue::U32(vtype as u32),
            ),
        ] {
            if !store
                .apply(CrdtOp::SetComponentProperty {
                    component_id: cid,
                    prop_key,
                    value,
                    ts: ts2,
                })
                .is_success()
            {
                return Err(format!("failed to configure ShaderNode {cid}"));
            }
        }
    }
    if !store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 300,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.2, 0.8, 0.4, 1.0]),
            ts: ts2,
        })
        .is_success()
    {
        return Err("failed to set Dual-AST const color".to_owned());
    }
    if !store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 301,
            prop_key: edit_field_id::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(300),
            ts: ts2,
        })
        .is_success()
    {
        return Err("failed to wire Dual-AST SurfaceOut".to_owned());
    }
    Ok(())
}

fn build_material_light_dual_ast_scene() -> Result<SceneStore, String> {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    for (node, parent) in [(1, None), (2, None), (3, None), (20, None)] {
        if !store
            .apply(CrdtOp::SpawnNode { node, parent, ts })
            .is_success()
        {
            return Err(format!("failed to spawn node {node}"));
        }
    }
    for (owner, component_id, kind) in [
        (1, 10, ComponentKind::MeshRenderer),
        (2, 100, ComponentKind::Material),
        (3, 200, ComponentKind::ShaderRoot),
        (20, 400, ComponentKind::Light),
    ] {
        if !store
            .apply(CrdtOp::AttachComponent {
                owner,
                component_id,
                kind,
                ts,
            })
            .is_success()
        {
            return Err(format!("failed to attach component {component_id}"));
        }
    }
    for (component_id, prop_key, value) in [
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
            PropValue::U32(ShaderMode::DualAst as u32),
        ),
        (400, edit_field_id::LIGHT_KIND, PropValue::U32(1)),
        (
            400,
            edit_field_id::LIGHT_COLOR_RGBA,
            PropValue::F32x4([0.5, 0.6, 0.7, 2.5]),
        ),
    ] {
        if !store
            .apply(CrdtOp::SetComponentProperty {
                component_id,
                prop_key,
                value,
                ts,
            })
            .is_success()
        {
            return Err(format!("failed to set prop {prop_key} on {component_id}"));
        }
    }
    complete_dual_ast_graph(&mut store)?;
    Ok(store)
}

#[test]
fn sync_frame_start_applies_material_light_and_dual_ast() -> Result<(), String> {
    let gpu = HeadlessGpu::new()?;
    let shared = Arc::new(SharedState::new_for_test());
    let mesh = unit_cube_cpu_mesh();
    let mut scene = gpu
        .with_validation_scope("s1215-from-device", || {
            SceneGpu::from_device(
                gpu.device.clone(),
                gpu.queue.clone(),
                wgpu::TextureFormat::Rgba8UnormSrgb,
                &mesh,
                shared,
            )
        })?
        .map_err(|err| format!("SceneGpu::from_device failed: {err}"))?;

    let store = build_material_light_dual_ast_scene()?;
    let frame = FrameViewPair::new(None, Arc::new(store));
    gpu.with_validation_scope("s1215-sync-frame-start", || {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("s1215-sync-frame-start"),
            });
        scene.sync_frame_start(&mut encoder, &frame);
        gpu.queue.submit(Some(encoder.finish()));
    })?;

    let cpu = scene.test_material_cpu();
    if cpu.resolve_entity_dual_ast_root(1) != Some(200) {
        return Err(format!(
            "Dual-AST root not applied: {:?}",
            cpu.resolve_entity_dual_ast_root(1)
        ));
    }
    if !cpu.dual_ast_shaders().contains_key(&200) {
        return Err("Dual-AST shader entry missing after sync_frame_start".to_owned());
    }
    if !cpu.dual_ast_materials().contains_key(&100) {
        return Err("Dual-AST material instance missing after sync_frame_start".to_owned());
    }
    match cpu.resolve_entity(1) {
        EntityMaterialSlot::Pbs(_) => {}
        other => {
            return Err(format!(
                "entity 1 should keep PBS fallback until Dual-AST PSO is Ready, got {other:?}"
            ));
        }
    }

    let dir = scene.test_last_packed_dir_color();
    if (dir[0] - 0.5).abs() > 1e-5
        || (dir[1] - 0.6).abs() > 1e-5
        || (dir[2] - 0.7).abs() > 1e-5
        || (dir[3] - 2.5).abs() > 1e-5
    {
        return Err(format!("directional light not packed from frame: {dir:?}"));
    }
    if scene.test_last_packed_punctual_count() != 0 {
        return Err(format!(
            "expected 0 punctual lights, got {}",
            scene.test_last_packed_punctual_count()
        ));
    }
    Ok(())
}
