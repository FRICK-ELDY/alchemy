//! `ShaderNode` typed multi-port Shader AST node component specification (`Assets / Shaders`, s-1047).
//!
//! Guarantees:
//! - Declares [`SHADER_NODE_COMPONENT_SPEC`] (`ComponentKind::ShaderNode = 37`,
//!   `ComponentRole::Shader = 11`, band `3700..=3799`: `3700..=3709`).
//! - `arena_summary_bit = None` so Packed `ShaderNode` Slots incur zero physics, draw,
//!   or 30Hz Frame summary overhead.
//! - Enforces fail-closed domain validation for `ShaderOp`, `ShaderValueType`, finite bounded
//!   `F32x4` constants and parameter ranges (`min <= max`, `step >= 0`).
//!
//! Non-guarantees:
//! - Shader text DSL parsing/formatting (see s-1048), WGSL codegen (see s-1049),
//!   or 3D spatial node card rendering (see s-1052).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_f32x4_prop, decode_u32_prop, encode_component_ref_prop,
    encode_f32x4_prop, encode_u32_prop, validate_any_u32, validate_component_ref,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;
use crate::shader_ast::{ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};

fn validate_shader_op(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if ShaderOp::from_u32(*k).is_some())
}

fn validate_shader_value_type(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if ShaderValueType::from_u32(*k).is_some())
}

fn validate_shader_const_f32x4(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(arr)
            if arr
                .iter()
                .all(|x| x.is_finite() && (SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(x))
    )
}

fn validate_shader_param_range(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(arr)
            if arr
                .iter()
                .all(|x| x.is_finite() && (SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(x))
                && arr[0] <= arr[1]
                && arr[2] >= 0.0
    )
}

/// Sparse field specifications for [`ComponentKind::ShaderNode`] (`3700..=3709`).
pub static SHADER_NODE_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_OP,
        label: "Op",
        kind: FieldValueKind::U32Enum {
            labels: ShaderOp::LABELS,
        },
        default_value: || PropValue::U32(ShaderOp::Const as u32),
        validate: validate_shader_op,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_VALUE_TYPE,
        label: "Value Type",
        kind: FieldValueKind::U32Enum {
            labels: ShaderValueType::LABELS,
        },
        default_value: || PropValue::U32(ShaderValueType::Float as u32),
        validate: validate_shader_value_type,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_IN_A,
        label: "In A",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_IN_B,
        label: "In B",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_IN_C,
        label: "In C",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_IN_D,
        label: "In D",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_CONST_F32X4,
        label: "Const F32x4",
        kind: FieldValueKind::F32x4 {
            labels: ["X", "Y", "Z", "W"],
            min: SHADER_NODE_CONST_MIN,
            max: SHADER_NODE_CONST_MAX,
        },
        default_value: || PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        validate: validate_shader_const_f32x4,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_PARAM_RANGE,
        label: "Param Range",
        kind: FieldValueKind::F32x4 {
            labels: ["Min", "Max", "Step", "Flags"],
            min: SHADER_NODE_CONST_MIN,
            max: SHADER_NODE_CONST_MAX,
        },
        default_value: || PropValue::F32x4([0.0, 1.0, 0.0, 0.0]),
        validate: validate_shader_param_range,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_PARAM_U32,
        label: "Param U32",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: u32::MAX,
        },
        default_value: || PropValue::U32(0),
        validate: validate_any_u32,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_NODE_TEXTURE_REF,
        label: "Texture Ref",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
];

/// Static component specification for [`ComponentKind::ShaderNode`].
pub static SHADER_NODE_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ShaderNode,
    title: "ShaderNode",
    role: ComponentRole::Shader,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Shaders"],
    arena_summary_bit: None,
    fields: SHADER_NODE_FIELD_SPECS,
};
