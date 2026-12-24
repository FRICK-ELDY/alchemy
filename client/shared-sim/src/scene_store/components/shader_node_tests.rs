//! Unit tests for `ComponentKind::ShaderNode = 37`, zero arena summary overhead when Packed,
//! field validation, and `SceneStore::shader_mutation_rev` tracking (s-1047).

use alchemy_protocol::edit_field_id;

use super::{
    lookup_field_spec, ComponentCategory, ComponentKind, ComponentRole, ComponentSpec,
    FieldValueKind,
};
use crate::scene_store::{shader_asset_view, CrdtOp, OpTimestamp, PropValue, SceneStore};
use crate::shader_ast::{ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};

#[test]
fn shader_node_spec_discriminant_role_and_zero_arena_summary_overhead() {
    assert_eq!(ComponentKind::ShaderNode.as_u16(), 37);
    assert_eq!(ComponentKind::from_u16(37), Some(ComponentKind::ShaderNode));
    assert_eq!(ComponentKind::ShaderNode.role(), ComponentRole::Shader);
    assert_eq!(ComponentKind::ShaderNode.arena_summary_bit(), None);

    let spec = ComponentSpec::lookup(ComponentKind::ShaderNode);
    assert_eq!(spec.title, "ShaderNode");
    assert_eq!(spec.category, ComponentCategory::Assets);
    assert_eq!(spec.category_path, &["Assets", "Shaders"]);
    assert_eq!(spec.arena_summary_bit, None);
    assert_eq!(spec.fields.len(), 10);

    // Attaching ShaderNode produces zero Ring 2 summary bits (no physics / draw / 30Hz Frame cost).
    let mut store = SceneStore::new();
    let ts1 = OpTimestamp::new(1, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts: ts1,
        })
        .is_success());
    let _ = store.drain_patches();

    let ts2 = OpTimestamp::new(2, 1);
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 3701,
            kind: ComponentKind::ShaderNode,
            ts: ts2,
        })
        .is_success());
    assert_eq!(store.summary_attached_bits(10), 0);
    assert_eq!(store.summary_enabled_bits(10), 0);
    assert!(
        store.pending_patches().is_empty(),
        "Packed ShaderNode must emit zero SimPatch entries"
    );
    // ShaderNode is never misresolved as a ShaderRoot asset view.
    assert_eq!(shader_asset_view(&store, 3701), None);
}

#[test]
fn shader_node_field_specs_validate_domains_fail_closed() {
    let Some(op_spec) = lookup_field_spec(edit_field_id::SHADER_NODE_OP) else {
        panic!("SHADER_NODE_OP spec missing");
    };
    assert!((op_spec.validate)(&PropValue::U32(
        ShaderOp::ToonRamp as u32
    )));
    assert!((op_spec.validate)(&PropValue::U32(
        ShaderOp::SurfaceOut as u32
    )));
    assert!(!(op_spec.validate)(&PropValue::U32(
        ShaderOp::LABELS.len() as u32
    )));
    assert!(!(op_spec.validate)(&PropValue::Bool(true)));

    let Some(vt_spec) = lookup_field_spec(edit_field_id::SHADER_NODE_VALUE_TYPE) else {
        panic!("SHADER_NODE_VALUE_TYPE spec missing");
    };
    assert!((vt_spec.validate)(&PropValue::U32(
        ShaderValueType::Color as u32
    )));
    assert!((vt_spec.validate)(&PropValue::U32(
        ShaderValueType::SurfaceOutput as u32
    )));
    assert!(!(vt_spec.validate)(&PropValue::U32(
        ShaderValueType::LABELS.len() as u32
    )));

    let Some(const_spec) = lookup_field_spec(edit_field_id::SHADER_NODE_CONST_F32X4) else {
        panic!("SHADER_NODE_CONST_F32X4 spec missing");
    };
    assert!((const_spec.validate)(&PropValue::F32x4([
        1.0, 0.5, 0.25, 1.0
    ])));
    assert!(!(const_spec.validate)(&PropValue::F32x4([
        f32::NAN,
        0.0,
        0.0,
        0.0
    ])));
    assert!(!(const_spec.validate)(&PropValue::F32x4([
        SHADER_NODE_CONST_MAX + 1.0,
        0.0,
        0.0,
        0.0
    ])));
    assert!(!(const_spec.validate)(&PropValue::F32x4([
        SHADER_NODE_CONST_MIN - 1.0,
        0.0,
        0.0,
        0.0
    ])));

    let Some(range_spec) = lookup_field_spec(edit_field_id::SHADER_NODE_PARAM_RANGE) else {
        panic!("SHADER_NODE_PARAM_RANGE spec missing");
    };
    assert!((range_spec.validate)(&PropValue::F32x4([
        0.0, 1.0, 0.01, 0.0
    ])));
    assert!(!(range_spec.validate)(&PropValue::F32x4([
        2.0, 1.0, 0.0, 0.0
    ])));
    assert!(!(range_spec.validate)(&PropValue::F32x4([
        0.0, 1.0, -0.1, 0.0
    ])));

    let Some(tex_spec) = lookup_field_spec(edit_field_id::SHADER_NODE_TEXTURE_REF) else {
        panic!("SHADER_NODE_TEXTURE_REF spec missing");
    };
    assert_eq!(
        tex_spec.kind,
        FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        }
    );
}

#[test]
fn shader_mutation_rev_advances_only_on_shader_relevant_changes() {
    let mut store = SceneStore::new();
    let mut lamport = 0u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };

    assert_eq!(store.shader_mutation_rev(), 0);

    // Unrelated entity spawn & Material attach must NOT bump shader_mutation_rev.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 1,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 100,
            kind: ComponentKind::Material,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetProperty {
            node: 1,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"Unrelated".to_vec()),
            ts: next_ts(),
        })
        .is_success());
    assert_eq!(store.shader_mutation_rev(), 0);

    // Attaching ShaderRoot bumps shader_mutation_rev.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 3601,
            kind: ComponentKind::ShaderRoot,
            ts: next_ts(),
        })
        .is_success());
    let r1 = store.shader_mutation_rev();
    assert!(r1 > 0);

    // Spawning child Slot under ShaderRoot bumps shader_mutation_rev.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 11,
            parent: Some(10),
            ts: next_ts(),
        })
        .is_success());
    let r2 = store.shader_mutation_rev();
    assert!(r2 > r1);

    // Attaching ShaderNode + setting NODE_NAME + setting SHADER_NODE_OP each bump rev.
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 11,
            component_id: 3701,
            kind: ComponentKind::ShaderNode,
            ts: next_ts(),
        })
        .is_success());
    let r3 = store.shader_mutation_rev();
    assert!(r3 > r2);

    assert!(store
        .apply(CrdtOp::SetProperty {
            node: 11,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"base_color".to_vec()),
            ts: next_ts(),
        })
        .is_success());
    let r4 = store.shader_mutation_rev();
    assert!(r4 > r3);

    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3701,
            prop_key: edit_field_id::SHADER_NODE_OP,
            value: PropValue::U32(ShaderOp::ParamColor as u32),
            ts: next_ts(),
        })
        .is_success());
    let r5 = store.shader_mutation_rev();
    assert!(r5 > r4);

    // Another unrelated edit still leaves shader_mutation_rev untouched.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_ROUGHNESS,
            value: PropValue::F32(0.5),
            ts: next_ts(),
        })
        .is_success());
    assert_eq!(store.shader_mutation_rev(), r5);

    // Removing NODE_NAME on a ShaderNode owner via compensating rollback bumps shader_mutation_rev,
    // while removing NODE_NAME on an unrelated node does not.
    assert!(store.remove_property(1, edit_field_id::NODE_NAME));
    assert_eq!(store.shader_mutation_rev(), r5);
    assert!(store.remove_property(11, edit_field_id::NODE_NAME));
    assert!(store.shader_mutation_rev() > r5);
}
