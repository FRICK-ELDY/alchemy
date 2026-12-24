//! Integration tests for `MaterialTableCpu` Dual-AST `ShaderRoot` extraction, fail-closed
//! fallback on missing SurfaceOut / cyclic graphs, and async PSO completion (s-1049).

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, ShaderMode, ShaderOp,
    ShaderValueType,
};

use super::async_pso::{validate_dual_ast_wgsl, AsyncPsoCacheCore, PsoBuildState};
use super::cpu::{EntityMaterialSlot, MaterialTableCpu};

pub(super) fn setup_dual_ast_root_scene() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    for (node, parent) in [(1, None), (2, None), (3, None)] {
        assert!(store
            .apply(CrdtOp::SpawnNode { node, parent, ts })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 10,
            kind: ComponentKind::MeshRenderer,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 100,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 3,
            component_id: 200,
            kind: ComponentKind::ShaderRoot,
            ts,
        })
        .is_success());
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
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id,
                prop_key,
                value,
                ts,
            })
            .is_success());
    }
    store
}

#[test]
fn material_table_extracts_valid_dual_ast_and_falls_back_when_incomplete() {
    let mut store = setup_dual_ast_root_scene();
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));
    assert_eq!(table.resolve_entity_dual_ast_root(1), None);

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
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: Some(3),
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
            value: PropValue::F32x4([0.2, 0.8, 0.4, 1.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 301,
            prop_key: edit_field_id::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(300),
            ts: ts2,
        })
        .is_success());

    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));
    assert_eq!(table.resolve_entity_dual_ast_root(1), Some(200));

    let Some(entry) = table.dual_ast_shaders().get(&200) else {
        panic!("expected DualAstShaderEntry for ShaderRoot(200)");
    };
    assert!(validate_dual_ast_wgsl(&entry.wgsl).is_ok());
    assert_eq!(entry.default_uniform_bytes.len() % 16, 0);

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
        assert!(Instant::now() < deadline, "PSO build timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn material_table_fails_closed_for_cyclic_dual_ast_graph_and_keeps_pbs_fallback() {
    let mut store = setup_dual_ast_root_scene();
    let ts2 = OpTimestamp::new(2, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: Some(3),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 300,
            kind: ComponentKind::ShaderNode,
            ts: ts2,
        })
        .is_success());
    for (prop_key, value) in [
        (
            edit_field_id::SHADER_NODE_OP,
            PropValue::U32(ShaderOp::Add as u32),
        ),
        (
            edit_field_id::SHADER_NODE_IN_A,
            PropValue::ComponentRef(300),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 300,
                prop_key,
                value,
                ts: ts2,
            })
            .is_success());
    }

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));
    assert_eq!(table.resolve_entity_dual_ast_root(1), None);
    assert!(!table.dual_ast_shaders().contains_key(&200));
}
