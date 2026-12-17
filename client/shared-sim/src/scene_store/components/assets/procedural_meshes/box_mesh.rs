//! `BoxMesh` procedural mesh component specification (`Assets / Procedural Meshes`, s-714 / s-769).
//!
//! Guarantees:
//! - Defines finite positive `Size` and `UV Scale` fields (`F32x3`).
//! - Pure asset provider (`arena_summary_bit = None`).
//!
//! Non-guarantees:
//! - Mesh baking or runtime vertex generation (handled by client scene projection).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32x3_prop, encode_f32x3_prop, validate_positive_f32x3, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Sparse field specifications for [`ComponentKind::BoxMesh`].
static BOX_MESH_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::BOX_MESH_SIZE,
        label: "Size",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3([0.5, 0.5, 0.5]),
        validate: validate_positive_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
    FieldSpec {
        field_id: edit_field_id::BOX_MESH_UV_SCALE,
        label: "UV Scale",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3([1.0, 1.0, 1.0]),
        validate: validate_positive_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
];

/// Static component specification for [`ComponentKind::BoxMesh`].
pub static BOX_MESH_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::BoxMesh,
    title: "BoxMesh",
    role: ComponentRole::Mesh,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Procedural Meshes"],
    arena_summary_bit: None,
    fields: BOX_MESH_FIELD_SPECS,
};
