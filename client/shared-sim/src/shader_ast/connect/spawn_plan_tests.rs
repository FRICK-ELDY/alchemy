//! Unit tests for `shader_ast::connect::spawn_plan` (`Const` pull & `Texture2D` ref spawn · s-1063).

use alchemy_protocol::edit_field_id;

use super::*;
use crate::scene_store::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use crate::shader_ast::graph::ShaderGraph;
use crate::shader_ast::types::{ShaderOp, ShaderValueType};

fn build_shader_scene() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    for (node, parent) in [(1, None), (2, Some(1)), (3, Some(1)), (4, None), (5, None)] {
        store.apply_sparse(CrdtOp::SpawnNode { node, parent, ts });
    }
    store.apply_sparse(CrdtOp::AttachComponent {
        owner: 1,
        component_id: 100,
        kind: ComponentKind::ShaderRoot,
        ts,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 100,
        prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
        value: PropValue::U32(1),
        ts,
    });
    // Node 2: SampleTex2D (slot 0 = Texture2D, slot 1 = Vec2)
    store.apply_sparse(CrdtOp::AttachComponent {
        owner: 2,
        component_id: 101,
        kind: ComponentKind::ShaderNode,
        ts,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 101,
        prop_key: edit_field_id::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::SampleTex2D as u32),
        ts,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 101,
        prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::Color as u32),
        ts,
    });
    // Node 3: ToonRamp (slot 0/1 = Color, slot 2/3 = Float)
    store.apply_sparse(CrdtOp::AttachComponent {
        owner: 3,
        component_id: 102,
        kind: ComponentKind::ShaderNode,
        ts,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: edit_field_id::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::ToonRamp as u32),
        ts,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::Color as u32),
        ts,
    });
    // Node 4: Texture2D
    store.apply_sparse(CrdtOp::AttachComponent {
        owner: 4,
        component_id: 200,
        kind: ComponentKind::Texture2D,
        ts,
    });
    // Node 5: Material (non-Texture role)
    store.apply_sparse(CrdtOp::AttachComponent {
        owner: 5,
        component_id: 201,
        kind: ComponentKind::Material,
        ts,
    });
    store
}

#[test]
fn pull_input_const_infers_arithmetic_types_and_rejects_texture2d_port() {
    let store = build_shader_scene();
    let Some(graph) = ShaderGraph::from_scene_store(&store, 100) else {
        panic!("ShaderGraph must extract");
    };

    // SampleTex2D slot 0 expects Texture2D -> Const cannot output Texture2D -> fail-closed.
    assert_eq!(
        plan_shader_pull_input_const(&graph, 101, ShaderInputPort::DataIn(0)),
        Err(ShaderPullSpawnReject::InvalidPortType)
    );
    // SampleTex2D slot 1 expects Vec2 -> valid Const(Vec2).
    let uv_plan = plan_shader_pull_input_const(&graph, 101, ShaderInputPort::DataIn(1));
    assert_eq!(
        uv_plan,
        Ok(ShaderPullSpawnPlan {
            root_entity_id: 1,
            target_entity_id: 2,
            target_component_id: 101,
            field_id: edit_field_id::SHADER_NODE_IN_B,
            value_type: ShaderValueType::Vec2,
            default_const: [0.0, 0.0, 0.0, 0.0],
        })
    );
    // ToonRamp slot 0 expects Color -> valid Const(Color) with white default.
    let color_plan = plan_shader_pull_input_const(&graph, 102, ShaderInputPort::DataIn(0));
    assert_eq!(
        color_plan,
        Ok(ShaderPullSpawnPlan {
            root_entity_id: 1,
            target_entity_id: 3,
            target_component_id: 102,
            field_id: edit_field_id::SHADER_NODE_IN_A,
            value_type: ShaderValueType::Color,
            default_const: [1.0, 1.0, 1.0, 1.0],
        })
    );
    // Out-of-range slot fails closed.
    assert_eq!(
        plan_shader_pull_input_const(&graph, 101, ShaderInputPort::DataIn(2)),
        Err(ShaderPullSpawnReject::UnsupportedPort)
    );
}

#[test]
fn texture_ref_spawn_accepts_live_texture2d_and_rejects_wrong_roles() {
    let store = build_shader_scene();
    assert_eq!(
        plan_shader_texture_ref_spawn(
            &store,
            ShaderExternalRef::Component {
                owner_entity_id: 4,
                component_id: 200,
                kind: ComponentKind::Texture2D,
            }
        ),
        Ok(ShaderTextureRefSpawnSpec {
            texture_component_id: 200,
        })
    );
    // Non-Texture component fails closed.
    assert_eq!(
        plan_shader_texture_ref_spawn(
            &store,
            ShaderExternalRef::Component {
                owner_entity_id: 5,
                component_id: 201,
                kind: ComponentKind::Material,
            }
        ),
        Err(ShaderExternalRefReject::TypeMismatch)
    );
    // Entity ref fails closed.
    assert_eq!(
        plan_shader_texture_ref_spawn(&store, ShaderExternalRef::Entity(4)),
        Err(ShaderExternalRefReject::TypeMismatch)
    );
}
