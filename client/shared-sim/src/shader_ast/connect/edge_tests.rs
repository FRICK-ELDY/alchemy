//! Edge-case unit tests for `shader_ast::connect`:
//! `ExtractChannel` index/type rules, `Mul` scalar broadcast vs `(Float, Float)` rejection,
//! `Dot` mismatched vector dims, cross-root/quarantined/disabled rejections, and
//! `can_bind_shader_external_ref` disabled/quarantined/non-live rejections (s-1052).

use super::*;
use crate::scene_store::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, SceneStore, ShaderMode,
    SHADER_ROOT_SCHEMA_VERSION_V1,
};
use crate::shader_ast::{
    ShaderGraph, ShaderGraphNode, ShaderGraphRoot, ShaderOp, ShaderParamSchema, ShaderValueType,
};

fn ts(n: u64) -> OpTimestamp {
    OpTimestamp {
        lamport: n,
        actor_id: 1,
    }
}

fn mk_node(
    cid: ComponentId,
    owner: EntityId,
    root: EntityId,
    op: ShaderOp,
    vt: ShaderValueType,
    inputs: [ComponentId; 4],
    param_u32: u32,
) -> ShaderGraphNode {
    ShaderGraphNode {
        component_id: cid,
        owner_entity_id: owner,
        root_entity_id: root,
        enabled: true,
        name: String::new(),
        op,
        value_type: vt,
        inputs,
        const_f32x4: [0.0; 4],
        param_range: [0.0; 4],
        param_u32,
        texture_ref: 0,
    }
}

fn graph_with_nodes(root_eid: EntityId, nodes: Vec<ShaderGraphNode>) -> ShaderGraph {
    ShaderGraph {
        root: ShaderGraphRoot {
            root_component_id: 100,
            root_entity_id: root_eid,
            mode: ShaderMode::DualAst,
            unpacked: true,
            enabled: true,
            schema_version: SHADER_ROOT_SCHEMA_VERSION_V1,
        },
        nodes,
        topo_order: Vec::new(),
        surface_output_idx: None,
        param_schema: ShaderParamSchema::default(),
        cycle_nodes: Vec::new(),
        quarantined_nodes: Vec::new(),
        errors: Vec::new(),
        sample_count: 0,
    }
}

#[test]
fn extract_channel_mul_and_dot_type_rules() {
    let graph = graph_with_nodes(
        10,
        vec![
            mk_node(
                1,
                11,
                10,
                ShaderOp::Const,
                ShaderValueType::Float,
                [0; 4],
                0,
            ),
            mk_node(
                2,
                12,
                10,
                ShaderOp::Const,
                ShaderValueType::Float,
                [0; 4],
                0,
            ),
            mk_node(3, 13, 10, ShaderOp::Const, ShaderValueType::Vec2, [0; 4], 0),
            mk_node(4, 14, 10, ShaderOp::Const, ShaderValueType::Vec3, [0; 4], 0),
            mk_node(
                10,
                20,
                10,
                ShaderOp::ExtractChannel,
                ShaderValueType::Float,
                [0; 4],
                2,
            ),
            mk_node(
                11,
                21,
                10,
                ShaderOp::Mul,
                ShaderValueType::Vec3,
                [1, 0, 0, 0],
                0,
            ),
            mk_node(
                12,
                22,
                10,
                ShaderOp::Dot,
                ShaderValueType::Float,
                [3, 0, 0, 0],
                0,
            ),
        ],
    );

    // ExtractChannel: Vec3 with idx=2 succeeds.
    assert!(can_connect_shader_port(
        &graph,
        4,
        ShaderOutputPort::DataOut,
        10,
        ShaderInputPort::DataIn(0),
    )
    .is_ok());
    // ExtractChannel: Vec2 with idx=2 -> InvalidChannelIndex.
    assert_eq!(
        can_connect_shader_port(
            &graph,
            3,
            ShaderOutputPort::DataOut,
            10,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::InvalidChannelIndex)
    );
    // ExtractChannel: Float (non-vector) -> TypeMismatch.
    assert!(matches!(
        can_connect_shader_port(
            &graph,
            1,
            ShaderOutputPort::DataOut,
            10,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::TypeMismatch { .. })
    ));

    // Mul(Vec3) with in_a=Float: in_b=Float -> rejected (both Float cannot produce Vec3).
    assert!(matches!(
        can_connect_shader_port(
            &graph,
            2,
            ShaderOutputPort::DataOut,
            11,
            ShaderInputPort::DataIn(1),
        ),
        Err(ShaderConnectReject::TypeMismatch { .. })
    ));
    // Mul(Vec3) with in_a=Float: in_b=Vec3 -> scalar broadcast accepted.
    assert!(can_connect_shader_port(
        &graph,
        4,
        ShaderOutputPort::DataOut,
        11,
        ShaderInputPort::DataIn(1),
    )
    .is_ok());

    // Dot(Float) with in_a=Vec2: in_b=Vec3 -> mismatched vector dimension rejected.
    assert!(matches!(
        can_connect_shader_port(
            &graph,
            4,
            ShaderOutputPort::DataOut,
            12,
            ShaderInputPort::DataIn(1),
        ),
        Err(ShaderConnectReject::TypeMismatch { .. })
    ));
    // Dot(Float) with in_a=Vec2: in_b=Vec2 -> accepted.
    assert!(can_connect_shader_port(
        &graph,
        3,
        ShaderOutputPort::DataOut,
        12,
        ShaderInputPort::DataIn(1),
    )
    .is_ok());
}

#[test]
fn rejects_different_root_quarantined_and_disabled_nodes() {
    let mut n_src_other = mk_node(
        1,
        11,
        99,
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
        0,
    );
    let mut n_src = mk_node(
        2,
        12,
        10,
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
        0,
    );
    let mut n_dst = mk_node(3, 13, 10, ShaderOp::Add, ShaderValueType::Float, [0; 4], 0);

    // DifferentRoot
    let g_diff = graph_with_nodes(10, vec![n_src_other.clone(), n_dst.clone()]);
    assert_eq!(
        can_connect_shader_port(
            &g_diff,
            1,
            ShaderOutputPort::DataOut,
            3,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::DifferentRoot)
    );
    n_src_other.root_entity_id = 10;

    // SourceQuarantined / TargetQuarantined
    let mut g_q = graph_with_nodes(10, vec![n_src.clone(), n_dst.clone()]);
    g_q.quarantined_nodes.push(2);
    assert_eq!(
        can_connect_shader_port(
            &g_q,
            2,
            ShaderOutputPort::DataOut,
            3,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::SourceQuarantined)
    );
    g_q.quarantined_nodes = vec![3];
    assert_eq!(
        can_connect_shader_port(
            &g_q,
            2,
            ShaderOutputPort::DataOut,
            3,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::TargetQuarantined)
    );

    // SourceDisabled / TargetDisabled
    n_src.enabled = false;
    let g_sd = graph_with_nodes(10, vec![n_src.clone(), n_dst.clone()]);
    assert_eq!(
        can_connect_shader_port(
            &g_sd,
            2,
            ShaderOutputPort::DataOut,
            3,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::SourceDisabled)
    );
    n_src.enabled = true;
    n_dst.enabled = false;
    let g_td = graph_with_nodes(10, vec![n_src_other, n_src, n_dst]);
    assert_eq!(
        can_connect_shader_port(
            &g_td,
            2,
            ShaderOutputPort::DataOut,
            3,
            ShaderInputPort::DataIn(0),
        ),
        Err(ShaderConnectReject::TargetDisabled)
    );
}

#[test]
fn external_ref_rejects_disabled_quarantined_and_non_live() {
    let mut store = SceneStore::new();
    let mut t = 0;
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

    let mut param_tex = mk_node(
        104,
        14,
        10,
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
        0,
    );
    let tex_ref = ShaderExternalRef::Component {
        owner_entity_id: 20,
        component_id: 200,
        kind: ComponentKind::Texture2D,
    };

    // NodeDisabled
    param_tex.enabled = false;
    let g_nd = graph_with_nodes(10, vec![param_tex.clone()]);
    assert_eq!(
        can_bind_shader_external_ref(&store, &g_nd, 104, tex_ref),
        Err(ShaderExternalRefReject::NodeDisabled)
    );

    // NodeQuarantined
    param_tex.enabled = true;
    let mut g_nq = graph_with_nodes(10, vec![param_tex.clone()]);
    g_nq.quarantined_nodes.push(104);
    assert_eq!(
        can_bind_shader_external_ref(&store, &g_nq, 104, tex_ref),
        Err(ShaderExternalRefReject::NodeQuarantined)
    );

    // ComponentDisabled
    t += 1;
    let _ = store.apply(CrdtOp::SetComponentEnabled {
        component_id: 200,
        enabled: false,
        ts: ts(t),
    });
    let g_ok = graph_with_nodes(10, vec![param_tex]);
    assert_eq!(
        can_bind_shader_external_ref(&store, &g_ok, 104, tex_ref),
        Err(ShaderExternalRefReject::ComponentDisabled)
    );

    // ReferenceNotLive
    let dead_ref = ShaderExternalRef::Component {
        owner_entity_id: 999,
        component_id: 200,
        kind: ComponentKind::Texture2D,
    };
    assert_eq!(
        can_bind_shader_external_ref(&store, &g_ok, 104, dead_ref),
        Err(ShaderExternalRefReject::ReferenceNotLive)
    );
}
