//! Unit tests for typed Shader IR, deterministic DAG extraction, Kahn topo sort,
//! cycle quarantine, and static type checking (s-1047).

use alchemy_protocol::{edit_field_id, shader_mode};

use super::*;
use crate::scene_store::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};

pub(super) struct GraphBuilder {
    pub(super) store: SceneStore,
    lamport: u64,
    root_eid: EntityId,
}

impl GraphBuilder {
    pub(super) fn new() -> Self {
        Self {
            store: SceneStore::new(),
            lamport: 0,
            root_eid: 0,
        }
    }

    pub(super) fn ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp::new(self.lamport, 1)
    }

    pub(super) fn spawn_shader_root(&mut self, eid: EntityId, cid: ComponentId) {
        self.root_eid = eid;
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: None,
                ts,
            })
            .is_success());
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::ShaderRoot,
                ts,
            })
            .is_success());
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_ROOT_MODE,
                value: PropValue::U32(shader_mode::DUAL_AST),
                ts,
            })
            .is_success());
    }

    pub(super) fn add_node(
        &mut self,
        slot_eid: EntityId,
        cid: ComponentId,
        name: &str,
        op: ShaderOp,
        value_type: ShaderValueType,
        inputs: [ComponentId; 4],
    ) {
        let root_eid = self.root_eid;
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SpawnNode {
                node: slot_eid,
                parent: Some(root_eid),
                ts,
            })
            .is_success());
        if !name.is_empty() {
            let ts = self.ts();
            assert!(self
                .store
                .apply(CrdtOp::SetProperty {
                    node: slot_eid,
                    prop_key: edit_field_id::NODE_NAME,
                    value: PropValue::Bytes(name.as_bytes().to_vec()),
                    ts,
                })
                .is_success());
        }
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::AttachComponent {
                owner: slot_eid,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts,
            })
            .is_success());
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_OP,
                value: PropValue::U32(op as u32),
                ts,
            })
            .is_success());
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
                value: PropValue::U32(value_type as u32),
                ts,
            })
            .is_success());
        let input_keys = [
            edit_field_id::SHADER_NODE_IN_A,
            edit_field_id::SHADER_NODE_IN_B,
            edit_field_id::SHADER_NODE_IN_C,
            edit_field_id::SHADER_NODE_IN_D,
        ];
        for (key, target) in input_keys.into_iter().zip(inputs) {
            if target != 0 {
                let ts = self.ts();
                assert!(self
                    .store
                    .apply(CrdtOp::SetComponentProperty {
                        component_id: cid,
                        prop_key: key,
                        value: PropValue::ComponentRef(target),
                        ts,
                    })
                    .is_success());
            }
        }
    }

    pub(super) fn set_const(&mut self, cid: ComponentId, val: [f32; 4]) {
        let ts = self.ts();
        assert!(self
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
                value: PropValue::F32x4(val),
                ts,
            })
            .is_success());
    }
}

#[test]
fn valid_liltoon_and_pbr_dag_extracts_deterministically_in_topo_order() {
    let mut b = GraphBuilder::new();
    b.spawn_shader_root(10, 1000);

    b.add_node(
        11,
        101,
        "main_tex",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
    );
    b.add_node(12, 102, "uv", ShaderOp::Uv0, ShaderValueType::Vec2, [0; 4]);
    b.add_node(
        13,
        103,
        "albedo_tex",
        ShaderOp::SampleTex2D,
        ShaderValueType::Color,
        [101, 102, 0, 0],
    );
    b.add_node(
        14,
        104,
        "shadow_color",
        ShaderOp::ParamColor,
        ShaderValueType::Color,
        [0; 4],
    );
    b.set_const(104, [0.5, 0.5, 0.6, 1.0]);
    b.add_node(
        15,
        105,
        "shadow_border",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
    );
    b.set_const(105, [0.5, 0.0, 0.0, 0.0]);
    b.add_node(
        16,
        106,
        "toon",
        ShaderOp::ToonRamp,
        ShaderValueType::Color,
        [103, 104, 105, 0],
    );
    b.add_node(
        17,
        107,
        "rim",
        ShaderOp::RimLight,
        ShaderValueType::Color,
        [104, 105, 0, 0],
    );
    b.add_node(
        18,
        108,
        "matcap",
        ShaderOp::MatCap,
        ShaderValueType::Color,
        [101, 104, 105, 0],
    );
    b.add_node(
        19,
        109,
        "lit",
        ShaderOp::Add,
        ShaderValueType::Color,
        [106, 107, 0, 0],
    );
    b.add_node(
        20,
        110,
        "final_col",
        ShaderOp::Add,
        ShaderValueType::Color,
        [109, 108, 0, 0],
    );
    b.add_node(
        21,
        111,
        "out",
        ShaderOp::SurfaceOut,
        ShaderValueType::SurfaceOutput,
        [110, 0, 0, 0],
    );

    let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(graph.is_valid(), "unexpected errors: {:?}", graph.errors);
    assert_eq!(graph.nodes.len(), 11);
    assert_eq!(graph.topo_order.len(), 11);
    assert_eq!(graph.sample_count, 2);
    assert!(graph.surface_output_idx.is_some());

    let mut pos = std::collections::HashMap::new();
    for (order_pos, &node_idx) in graph.topo_order.iter().enumerate() {
        pos.insert(graph.nodes[node_idx].component_id, order_pos);
    }
    for node in &graph.nodes {
        let dst_pos = pos[&node.component_id];
        for &src_cid in node.inputs.iter().take(node.op.input_arity()) {
            if src_cid != 0 {
                assert!(
                    pos[&src_cid] < dst_pos,
                    "producer {src_cid} must precede consumer {}",
                    node.component_id
                );
            }
        }
    }

    assert_eq!(graph.param_schema.params.len(), 2);
    assert_eq!(graph.param_schema.params[0].name, "shadow_border");
    assert_eq!(graph.param_schema.params[1].name, "shadow_color");
    assert_eq!(graph.param_schema.textures.len(), 1);
    assert_eq!(graph.param_schema.textures[0].name, "main_tex");
    assert_eq!(graph.param_schema.textures[0].tex_slot, 0);
}

#[test]
fn cycle_quarantine_isolates_cycle_and_fails_closed() {
    let mut b = GraphBuilder::new();
    b.spawn_shader_root(10, 1000);

    b.add_node(
        11,
        201,
        "c",
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
    );
    b.add_node(
        12,
        202,
        "a",
        ShaderOp::Add,
        ShaderValueType::Float,
        [201, 203, 0, 0],
    );
    b.add_node(
        13,
        203,
        "b",
        ShaderOp::Add,
        ShaderValueType::Float,
        [202, 201, 0, 0],
    );

    let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(!graph.is_valid());
    assert_eq!(graph.cycle_nodes, vec![202, 203]);
    assert_eq!(graph.topo_order.len(), 1);
    assert_eq!(graph.nodes[graph.topo_order[0]].component_id, 201);
    assert!(graph
        .errors
        .contains(&ShaderValidationError::CycleDetected { component_id: 202 }));
    assert!(graph
        .errors
        .contains(&ShaderValidationError::CycleDetected { component_id: 203 }));
}

#[test]
fn type_mismatch_and_invalid_output_type_fail_closed() {
    let mut b = GraphBuilder::new();
    b.spawn_shader_root(10, 1000);

    b.add_node(
        11,
        301,
        "f",
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
    );
    b.add_node(
        12,
        302,
        "bad_sample",
        ShaderOp::SampleTex2D,
        ShaderValueType::Color,
        [301, 0, 0, 0],
    );
    b.add_node(
        13,
        303,
        "bad_pbr",
        ShaderOp::PbrLighting,
        ShaderValueType::Float,
        [302, 0, 0, 0],
    );

    let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(!graph.is_valid());
    assert!(graph.errors.contains(&ShaderValidationError::TypeMismatch {
        node_id: 302,
        port: 0,
        expected: "Texture2D",
        actual: ShaderValueType::Float,
    }));
    assert!(graph
        .errors
        .contains(&ShaderValidationError::InvalidOutputType {
            node_id: 303,
            op: ShaderOp::PbrLighting,
            actual: ShaderValueType::Float,
        }));
}

#[test]
fn clamp_and_smoothstep_port_order_and_scalar_broadcast() {
    let mut b = GraphBuilder::new();
    b.spawn_shader_root(10, 1000);

    // Const color and scalar bounds.
    b.add_node(
        11,
        401,
        "col",
        ShaderOp::Const,
        ShaderValueType::Color,
        [0; 4],
    );
    b.add_node(
        12,
        402,
        "lo",
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
    );
    b.add_node(
        13,
        403,
        "hi",
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
    );

    // Valid: clamp(x: Color, min: Float, max: Float) -> Color
    b.add_node(
        14,
        404,
        "clamp_ok",
        ShaderOp::Clamp,
        ShaderValueType::Color,
        [401, 402, 403, 0],
    );
    // Valid: smoothstep(edge0: Float, edge1: Float, x: Color) -> Color
    b.add_node(
        15,
        405,
        "smooth_ok",
        ShaderOp::Smoothstep,
        ShaderValueType::Color,
        [402, 403, 401, 0],
    );

    let Some(ok_graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(
        ok_graph.is_valid(),
        "unexpected errors: {:?}",
        ok_graph.errors
    );

    // Reversed clamp(Float, Float, Color) must fail closed on port 0,
    // and reversed smoothstep(Color, Float, Float) must fail closed on port 2.
    b.add_node(
        16,
        406,
        "clamp_bad",
        ShaderOp::Clamp,
        ShaderValueType::Color,
        [402, 403, 401, 0],
    );
    b.add_node(
        17,
        407,
        "smooth_bad",
        ShaderOp::Smoothstep,
        ShaderValueType::Color,
        [401, 402, 403, 0],
    );
    let Some(bad_graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(!bad_graph.is_valid());
    assert!(bad_graph
        .errors
        .contains(&ShaderValidationError::TypeMismatch {
            node_id: 406,
            port: 0,
            expected: "Color",
            actual: ShaderValueType::Float,
        }));
    assert!(bad_graph
        .errors
        .contains(&ShaderValidationError::TypeMismatch {
            node_id: 407,
            port: 2,
            expected: "Color",
            actual: ShaderValueType::Float,
        }));
}
