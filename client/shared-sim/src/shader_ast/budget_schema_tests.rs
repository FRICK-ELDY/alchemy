//! Budget ceiling and deterministic `ShaderParamSchema` unit tests (s-1047).

use alchemy_protocol::edit_field_id;

use super::tests::GraphBuilder;
use super::*;
use crate::scene_store::{CrdtOp, PropValue};

#[test]
fn node_param_tex_and_sample_budget_ceilings_fail_closed() {
    // 1) Node budget exceeded (MAX_SHADER_NODES + 1)
    {
        let mut b = GraphBuilder::new();
        b.spawn_shader_root(10, 1000);
        for i in 0..=(MAX_SHADER_NODES as u32) {
            b.add_node(
                100 + i,
                1000 + u64::from(i) + 1,
                "",
                ShaderOp::Const,
                ShaderValueType::Float,
                [0; 4],
            );
        }
        let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
            panic!("expected ShaderGraph");
        };
        assert!(!graph.is_valid());
        assert!(graph
            .errors
            .contains(&ShaderValidationError::NodeBudgetExceeded {
                count: MAX_SHADER_NODES + 1,
                max: MAX_SHADER_NODES,
            }));
    }

    // 2) Value param budget exceeded (MAX_SHADER_PARAMS + 1)
    {
        let mut b = GraphBuilder::new();
        b.spawn_shader_root(10, 1000);
        for i in 0..=(MAX_SHADER_PARAMS as u32) {
            b.add_node(
                100 + i,
                2000 + u64::from(i),
                &format!("p_{i:02}"),
                ShaderOp::ParamFloat,
                ShaderValueType::Float,
                [0; 4],
            );
        }
        let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
            panic!("expected ShaderGraph");
        };
        assert!(!graph.is_valid());
        assert!(graph
            .errors
            .contains(&ShaderValidationError::ParamBudgetExceeded {
                count: MAX_SHADER_PARAMS + 1,
                max: MAX_SHADER_PARAMS,
            }));
    }

    // 3) Texture slot budget exceeded (MAX_SHADER_TEX_SLOTS + 1)
    {
        let mut b = GraphBuilder::new();
        b.spawn_shader_root(10, 1000);
        for i in 0..=(MAX_SHADER_TEX_SLOTS as u32) {
            b.add_node(
                100 + i,
                3000 + u64::from(i),
                &format!("tex_{i:02}"),
                ShaderOp::ParamTexture,
                ShaderValueType::Texture2D,
                [0; 4],
            );
        }
        let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
            panic!("expected ShaderGraph");
        };
        assert!(!graph.is_valid());
        assert!(graph
            .errors
            .contains(&ShaderValidationError::TexSlotBudgetExceeded {
                count: MAX_SHADER_TEX_SLOTS + 1,
                max: MAX_SHADER_TEX_SLOTS,
            }));
    }

    // 4) Texture sample budget exceeded (MAX_SHADER_SAMPLES + 1)
    {
        let mut b = GraphBuilder::new();
        b.spawn_shader_root(10, 1000);
        b.add_node(
            50,
            4000,
            "tex_0",
            ShaderOp::ParamTexture,
            ShaderValueType::Texture2D,
            [0; 4],
        );
        for i in 0..=(MAX_SHADER_SAMPLES as u32) {
            b.add_node(
                100 + i,
                4001 + u64::from(i),
                "",
                ShaderOp::SampleTex2D,
                ShaderValueType::Color,
                [4000, 0, 0, 0],
            );
        }
        let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
            panic!("expected ShaderGraph");
        };
        assert!(!graph.is_valid());
        assert_eq!(graph.sample_count, MAX_SHADER_SAMPLES + 1);
        assert!(graph
            .errors
            .contains(&ShaderValidationError::SampleBudgetExceeded {
                count: MAX_SHADER_SAMPLES + 1,
                max: MAX_SHADER_SAMPLES,
            }));
    }
}

#[test]
fn param_schema_is_deterministic_independent_of_slot_and_component_order() {
    let mut b1 = GraphBuilder::new();
    b1.spawn_shader_root(10, 1000);
    b1.add_node(
        11,
        101,
        "z_roughness",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
    );
    b1.set_const(101, [0.4, 0.0, 0.0, 0.0]);
    b1.add_node(
        12,
        102,
        "a_albedo",
        ShaderOp::ParamColor,
        ShaderValueType::Color,
        [0; 4],
    );
    b1.set_const(102, [1.0, 0.8, 0.7, 1.0]);
    b1.add_node(
        13,
        103,
        "m_st",
        ShaderOp::ParamVec4,
        ShaderValueType::Vec4,
        [0; 4],
    );
    b1.add_node(
        14,
        104,
        "t_normal",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
    );
    b1.add_node(
        15,
        105,
        "t_base",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
    );

    // Reverse insertion order and shifted EntityId / ComponentId
    let mut b2 = GraphBuilder::new();
    b2.spawn_shader_root(90, 9000);
    b2.add_node(
        95,
        905,
        "t_base",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
    );
    b2.add_node(
        94,
        904,
        "t_normal",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
    );
    b2.add_node(
        93,
        903,
        "m_st",
        ShaderOp::ParamVec4,
        ShaderValueType::Vec4,
        [0; 4],
    );
    b2.add_node(
        92,
        902,
        "a_albedo",
        ShaderOp::ParamColor,
        ShaderValueType::Color,
        [0; 4],
    );
    b2.set_const(902, [1.0, 0.8, 0.7, 1.0]);
    b2.add_node(
        91,
        901,
        "z_roughness",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
    );
    b2.set_const(901, [0.4, 0.0, 0.0, 0.0]);

    let Some(g1) = ShaderGraph::from_scene_store(&b1.store, 1000) else {
        panic!("expected g1");
    };
    let Some(g2) = ShaderGraph::from_scene_store(&b2.store, 9000) else {
        panic!("expected g2");
    };
    assert!(g1.is_valid());
    assert!(g2.is_valid());

    let p1: Vec<_> = g1
        .param_schema
        .params
        .iter()
        .map(|p| (&p.name, p.value_type, p.default_value, p.range))
        .collect();
    let p2: Vec<_> = g2
        .param_schema
        .params
        .iter()
        .map(|p| (&p.name, p.value_type, p.default_value, p.range))
        .collect();
    assert_eq!(p1, p2);
    assert_eq!(p1[0].0, "a_albedo");
    assert_eq!(p1[1].0, "m_st");
    assert_eq!(p1[2].0, "z_roughness");

    let t1: Vec<_> = g1
        .param_schema
        .textures
        .iter()
        .map(|t| (&t.name, t.tex_slot, t.default_texture_ref))
        .collect();
    let t2: Vec<_> = g2
        .param_schema
        .textures
        .iter()
        .map(|t| (&t.name, t.tex_slot, t.default_texture_ref))
        .collect();
    assert_eq!(t1, t2);
    assert_eq!(t1[0].0, "t_base");
    assert_eq!(t1[0].1, 0);
    assert_eq!(t1[1].0, "t_normal");
    assert_eq!(t1[1].1, 1);
}

#[test]
fn duplicate_and_invalid_param_names_fail_closed() {
    let mut b = GraphBuilder::new();
    b.spawn_shader_root(10, 1000);
    b.add_node(
        11,
        101,
        "123bad",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
    );
    b.add_node(
        12,
        102,
        "dup",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
    );
    b.add_node(
        13,
        103,
        "dup",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
    );

    let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(!graph.is_valid());
    assert!(graph
        .errors
        .contains(&ShaderValidationError::InvalidParamName {
            node_id: 101,
            name: "123bad".to_owned(),
        }));
    assert!(graph
        .errors
        .contains(&ShaderValidationError::DuplicateParamName {
            node_id: 103,
            name: "dup".to_owned(),
        }));
}

#[test]
fn malformed_root_properties_emit_malformed_root_property_error() {
    let mut b = GraphBuilder::new();
    b.spawn_shader_root(10, 1000);
    // Inject an invalid ShaderMode discriminant and wrong PropValue types on root fields.
    for (prop_key, value) in [
        (edit_field_id::SHADER_ROOT_MODE, PropValue::U32(99)),
        (edit_field_id::SHADER_ROOT_UNPACKED, PropValue::U32(1)),
        (
            edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            PropValue::Bool(true),
        ),
    ] {
        let ts = b.ts();
        assert!(b
            .store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 1000,
                prop_key,
                value,
                ts,
            })
            .is_success());
    }

    let Some(graph) = ShaderGraph::from_scene_store(&b.store, 1000) else {
        panic!("expected ShaderGraph");
    };
    assert!(!graph.is_valid());
    for field_id in [
        edit_field_id::SHADER_ROOT_MODE,
        edit_field_id::SHADER_ROOT_UNPACKED,
        edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
    ] {
        assert!(
            graph
                .errors
                .contains(&ShaderValidationError::MalformedRootProperty {
                    root_component_id: 1000,
                    field_id,
                }),
            "expected MalformedRootProperty for field {field_id}, got {:?}",
            graph.errors
        );
    }
}

#[test]
fn shader_value_type_and_op_discriminants_match_labels_one_to_one() {
    for (idx, expected_label) in ShaderValueType::LABELS.iter().enumerate() {
        let raw = idx as u32;
        let Some(ty) = ShaderValueType::from_u32(raw) else {
            panic!("missing ShaderValueType discriminant {raw}");
        };
        assert_eq!(ty as u32, raw);
        assert_eq!(ty.as_str(), *expected_label);
    }
    assert_eq!(
        ShaderValueType::from_u32(ShaderValueType::LABELS.len() as u32),
        None
    );
    assert_eq!(ShaderValueType::from_u32(u32::MAX), None);

    for (idx, expected_label) in ShaderOp::LABELS.iter().enumerate() {
        let raw = idx as u32;
        let Some(op) = ShaderOp::from_u32(raw) else {
            panic!("missing ShaderOp discriminant {raw}");
        };
        assert_eq!(op as u32, raw);
        assert_eq!(op.as_str(), *expected_label);
    }
    assert_eq!(ShaderOp::from_u32(ShaderOp::LABELS.len() as u32), None);
    assert_eq!(ShaderOp::from_u32(u32::MAX), None);
}
