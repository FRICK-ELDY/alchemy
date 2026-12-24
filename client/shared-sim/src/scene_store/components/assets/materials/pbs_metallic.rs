//! `Material` (`PBS Metallic`) component specification (`Assets / Materials`, R1-4 / s-714 / s-769).
//!
//! Guarantees:
//! - Preserves wire `ComponentKind::Material` (= 1) discriminant while displaying as `"PBS Metallic"`.
//! - No Ring 2 `COMP_MESH_RENDER` ownership (`arena_summary_bit = None`; owned by `MeshRenderer`).
//!
//! Non-guarantees:
//! - Multiple shader material kinds or texture slot references.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_f32_prop, decode_f32x4_prop,
    decode_material_dynamic_params_prop, decode_u32_prop, encode_component_ref_prop,
    encode_f32_prop, encode_f32x4_prop, encode_material_dynamic_params_prop, encode_u32_prop,
    validate_component_ref, validate_material_dynamic_params, validate_non_neg_rgba,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

static MATERIAL_SHADER_LABELS: &[&str] = &["PBS", "Toon"];

fn validate_material_shader(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 1)
}

fn validate_metallic(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (0.0..=1.0).contains(f))
}

fn validate_roughness(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (0.04..=1.0).contains(f))
}

/// Sparse field specifications for [`ComponentKind::Material`].
pub static MATERIAL_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::MATERIAL_SHADER,
        label: "Shader",
        kind: FieldValueKind::U32Enum {
            labels: MATERIAL_SHADER_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_material_shader,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_METALLIC,
        label: "Metallic",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(0.0),
        validate: validate_metallic,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_ROUGHNESS,
        label: "Roughness",
        kind: FieldValueKind::F32Range {
            min: 0.04,
            max: 1.0,
        },
        default_value: || PropValue::F32(0.5),
        validate: validate_roughness,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_EMISSIVE_RGBA,
        label: "Emissive",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        validate: validate_non_neg_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_SHADER_REF,
        label: "Shader Ref",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Shader),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
        label: "Shader Params",
        kind: FieldValueKind::MaterialDynamicParams,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_material_dynamic_params,
        wire_encode: encode_material_dynamic_params_prop,
        wire_decode: decode_material_dynamic_params_prop,
    },
];

/// Static component specification for [`ComponentKind::Material`].
pub static MATERIAL_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Material,
    // Wire discriminant stays `Material`; browser display name is PBS Metallic (s-714).
    title: "PBS Metallic",
    role: ComponentRole::Material,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Materials"],
    // s-715: Material no longer owns COMP_MESH_RENDER (MeshRenderer does).
    arena_summary_bit: None,
    fields: MATERIAL_FIELD_SPECS,
};
