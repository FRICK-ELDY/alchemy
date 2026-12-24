//! Unit tests for `shader_ast::connect` port wiring, cycle detection, and `s-905` Texture2D binding (s-1052).

use alchemy_protocol::edit_field_id;

use super::*;
use crate::scene_store::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};
use crate::shader_ast::{ShaderGraph, ShaderOp, ShaderValueType};

fn ts(n: u64) -> OpTimestamp {
    OpTimestamp {
        lamport: n,
        actor_id: 1,
    }
}

fn spawn_shader_root(
    store: &mut SceneStore,
    root_eid: EntityId,
    root_cid: ComponentId,
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: root_eid,
        parent: None,
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: root_eid,
        component_id: root_cid,
        kind: ComponentKind::ShaderRoot,
        ts: ts(*t),
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_shader_node(
    store: &mut SceneStore,
    root_eid: EntityId,
    eid: EntityId,
    cid: ComponentId,
    name: &str,
    op: ShaderOp,
    vt: ShaderValueType,
    inputs: [ComponentId; 4],
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: eid,
        parent: Some(root_eid),
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::SetProperty {
        node: eid,
        prop_key: edit_field_id::NODE_NAME,
        value: PropValue::Bytes(name.as_bytes().to_vec()),
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: eid,
        component_id: cid,
        kind: ComponentKind::ShaderNode,
        ts: ts(*t),
    });
    for (k, v) in [
        (edit_field_id::SHADER_NODE_OP, PropValue::U32(op as u32)),
        (
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            PropValue::U32(vt as u32),
        ),
        (
            edit_field_id::SHADER_NODE_IN_A,
            PropValue::ComponentRef(inputs[0]),
        ),
        (
            edit_field_id::SHADER_NODE_IN_B,
            PropValue::ComponentRef(inputs[1]),
        ),
        (
            edit_field_id::SHADER_NODE_IN_C,
            PropValue::ComponentRef(inputs[2]),
        ),
        (
            edit_field_id::SHADER_NODE_IN_D,
            PropValue::ComponentRef(inputs[3]),
        ),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetComponentProperty {
            component_id: cid,
            prop_key: k,
            value: v,
            ts: ts(*t),
        });
    }
}

#[test]
fn connect_and_disconnect_valid_shader_ports() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "tex_main",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        "uv",
        ShaderOp::Uv0,
        ShaderValueType::Vec2,
        [0; 4],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        13,
        103,
        "sample",
        ShaderOp::SampleTex2D,
        ShaderValueType::Color,
        [101, 0, 0, 0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        14,
        104,
        "surface",
        ShaderOp::SurfaceOut,
        ShaderValueType::SurfaceOutput,
        [0; 4],
        &mut t,
    );

    let Some(graph) = ShaderGraph::from_scene_store(&store, 100) else {
        panic!("expected ShaderGraph");
    };

    // Connect uv (Vec2) -> sample.in_b (Vec2)
    let plan = can_connect_shader_port(
        &graph,
        102,
        ShaderOutputPort::DataOut,
        103,
        ShaderInputPort::DataIn(1),
    );
    assert_eq!(
        plan,
        Ok(ShaderConnectPlan {
            target_entity_id: 13,
            target_component_id: 103,
            field_id: edit_field_id::SHADER_NODE_IN_B,
            value_component_id: 102,
        })
    );

    // Connect sample (Color) -> surface.in_a (Color)
    let surf_plan = can_connect_shader_port(
        &graph,
        103,
        ShaderOutputPort::DataOut,
        104,
        ShaderInputPort::DataIn(0),
    );
    assert!(surf_plan.is_ok());

    // SurfaceOut has no output port.
    assert_eq!(
        can_connect_shader_port(
            &graph,
            104,
            ShaderOutputPort::DataOut,
            103,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::UnsupportedSourcePort)
    );

    // Disconnect sample.in_a (currently 101) succeeds; unset sample.in_b returns None.
    assert_eq!(
        can_disconnect_shader_port(&graph, 103, ShaderInputPort::DataIn(0)),
        Some(ShaderConnectPlan {
            target_entity_id: 13,
            target_component_id: 103,
            field_id: edit_field_id::SHADER_NODE_IN_A,
            value_component_id: 0,
        })
    );
    assert_eq!(
        can_disconnect_shader_port(&graph, 103, ShaderInputPort::DataIn(1)),
        None
    );
}

#[test]
fn rejects_type_mismatch_self_connection_and_cycle_fail_closed() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "a",
        ShaderOp::Add,
        ShaderValueType::Color,
        [0; 4],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        "b",
        ShaderOp::Add,
        ShaderValueType::Color,
        [101, 0, 0, 0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        13,
        103,
        "f",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
        &mut t,
    );

    let Some(graph) = ShaderGraph::from_scene_store(&store, 100) else {
        panic!("expected ShaderGraph");
    };

    // Self-connection rejected.
    assert_eq!(
        can_connect_shader_port(
            &graph,
            101,
            ShaderOutputPort::DataOut,
            101,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::SelfConnection)
    );

    // Cycle b -> a (when a -> b exists) rejected.
    assert!(would_create_shader_cycle(&graph, 102, 101));
    assert_eq!(
        can_connect_shader_port(
            &graph,
            102,
            ShaderOutputPort::DataOut,
            101,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::CycleDetected)
    );

    // Type mismatch: Float -> Add(Color) rejected.
    assert_eq!(
        can_connect_shader_port(
            &graph,
            103,
            ShaderOutputPort::DataOut,
            101,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::TypeMismatch {
            expected: "Color",
            actual: ShaderValueType::Float,
        })
    );
}

#[test]
fn external_ref_binds_texture2d_to_param_texture_only() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "main_tex",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        "base_col",
        ShaderOp::ParamColor,
        ShaderValueType::Color,
        [0; 4],
        &mut t,
    );

    // Create a Texture2D component on entity 20 and a Material component on entity 21.
    t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: 20,
        parent: None,
        ts: ts(t),
    });
    t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: 20,
        component_id: 200,
        kind: ComponentKind::Texture2D,
        ts: ts(t),
    });
    t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: 21,
        parent: None,
        ts: ts(t),
    });
    t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: 21,
        component_id: 201,
        kind: ComponentKind::Material,
        ts: ts(t),
    });

    let Some(graph) = ShaderGraph::from_scene_store(&store, 100) else {
        panic!("expected ShaderGraph");
    };

    // Valid: Texture2D -> ParamTexture.
    assert_eq!(
        can_bind_shader_external_ref(
            &store,
            &graph,
            101,
            ShaderExternalRef::Component {
                owner_entity_id: 20,
                component_id: 200,
                kind: ComponentKind::Texture2D,
            },
        ),
        Ok(ShaderExternalRefPlan {
            target_entity_id: 11,
            target_component_id: 101,
            field_id: edit_field_id::SHADER_NODE_TEXTURE_REF,
            value: PropValue::ComponentRef(200),
        })
    );

    // Wrong role (Material) -> ParamTexture rejected.
    assert_eq!(
        can_bind_shader_external_ref(
            &store,
            &graph,
            101,
            ShaderExternalRef::Component {
                owner_entity_id: 21,
                component_id: 201,
                kind: ComponentKind::Material,
            },
        ),
        Err(ShaderExternalRefReject::TypeMismatch)
    );

    // Texture2D -> ParamColor rejected.
    assert_eq!(
        can_bind_shader_external_ref(
            &store,
            &graph,
            102,
            ShaderExternalRef::Component {
                owner_entity_id: 20,
                component_id: 200,
                kind: ComponentKind::Texture2D,
            },
        ),
        Err(ShaderExternalRefReject::UnsupportedNodeOp)
    );

    // Entity ref -> ParamTexture rejected.
    assert_eq!(
        can_bind_shader_external_ref(&store, &graph, 101, ShaderExternalRef::Entity(20)),
        Err(ShaderExternalRefReject::TypeMismatch)
    );
}
