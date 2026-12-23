//! `FormulaNode` typed multi-port AST node component specification (`Uncategorized / Formula`, s-909).
//!
//! Guarantees:
//! - Defines all 14 `FormulaNode` sparse fields in band `3200..=3299` (`3200..=3213`).
//! - Enforces fail-closed domain validation for `FormulaOp`, `FormulaValueType`,
//!   `FormulaFieldChannel`, `U32Range` field IDs, and finite `F32x4` constant payloads.
//! - Projects Ring 2 `COMP_LOGIC` summary bit only (never Mesh/Collider/Grab/RigidBody).
//!
//! Non-guarantees:
//! - Runtime Dataflow/Impulse evaluation (see s-910) or 3D node card rendering (see s-913).

use alchemy_protocol::edit_field_id;

use crate::dual_ast::{FormulaFieldChannel, FormulaOp, FormulaValueType};
use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_entity_ref_prop, decode_f32x4_prop, decode_u32_prop,
    encode_component_ref_prop, encode_entity_ref_prop, encode_f32x4_prop, encode_u32_prop,
    validate_any_u32, validate_component_ref, validate_entity_ref, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Maximum `edit_field_id` accepted in `FORMULA_NODE_SOURCE_FIELD_ID` / `FORMULA_NODE_TARGET_FIELD_ID`.
pub const FORMULA_NODE_FIELD_ID_MAX: u32 = 100_000;

/// Maximum upstream Impulse output slot accepted in `FORMULA_NODE_IMPULSE_IN_SLOT` (`0=Primary/True`, `1=Alt/False` · s-1057).
pub const FORMULA_NODE_IMPULSE_IN_SLOT_MAX: u32 = 1;

/// Lower bound for each component of `FORMULA_NODE_CONST_F32X4`.
pub const FORMULA_NODE_CONST_MIN: f32 = -1_000_000.0;

/// Upper bound for each component of `FORMULA_NODE_CONST_F32X4`.
pub const FORMULA_NODE_CONST_MAX: f32 = 1_000_000.0;

fn validate_formula_op(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if FormulaOp::from_u32(*k).is_some())
}

fn validate_formula_value_type(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if FormulaValueType::from_u32(*k).is_some())
}

fn validate_formula_field_id(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(id) if *id <= FORMULA_NODE_FIELD_ID_MAX)
}

fn validate_formula_impulse_in_slot(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(slot) if *slot <= FORMULA_NODE_IMPULSE_IN_SLOT_MAX)
}

fn validate_formula_field_channel(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(ch) if FormulaFieldChannel::from_u32(*ch).is_some())
}

fn validate_formula_const_f32x4(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(arr)
            if arr
                .iter()
                .all(|x| x.is_finite() && (FORMULA_NODE_CONST_MIN..=FORMULA_NODE_CONST_MAX).contains(x))
    )
}

/// Sparse field specifications for [`ComponentKind::FormulaNode`] (`3200..=3213`).
pub static FORMULA_NODE_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_OP,
        label: "Op",
        kind: FieldValueKind::U32Enum {
            labels: FormulaOp::LABELS,
        },
        default_value: || PropValue::U32(FormulaOp::Const as u32),
        validate: validate_formula_op,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_VALUE_TYPE,
        label: "Value Type",
        kind: FieldValueKind::U32Enum {
            labels: FormulaValueType::LABELS,
        },
        default_value: || PropValue::U32(FormulaValueType::F32 as u32),
        validate: validate_formula_value_type,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_IN_A,
        label: "In A",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_IN_B,
        label: "In B",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_IN_C,
        label: "In C",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
        label: "Impulse In",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
        label: "Src Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        label: "Src Field",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: FORMULA_NODE_FIELD_ID_MAX,
        },
        default_value: || PropValue::U32(0),
        validate: validate_formula_field_id,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        label: "Dst Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        label: "Dst Comp",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        label: "Dst Field",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: FORMULA_NODE_FIELD_ID_MAX,
        },
        default_value: || PropValue::U32(0),
        validate: validate_formula_field_id,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        label: "Channel",
        kind: FieldValueKind::U32Enum {
            labels: FormulaFieldChannel::LABELS,
        },
        default_value: || PropValue::U32(FormulaFieldChannel::Whole as u32),
        validate: validate_formula_field_channel,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_CONST_F32X4,
        label: "Const F32x4",
        kind: FieldValueKind::F32x4 {
            labels: ["X", "Y", "Z", "W"],
            min: FORMULA_NODE_CONST_MIN,
            max: FORMULA_NODE_CONST_MAX,
        },
        default_value: || PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        validate: validate_formula_const_f32x4,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_NODE_CONST_U32,
        label: "Const U32",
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
        field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
        label: "Impulse Slot",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: FORMULA_NODE_IMPULSE_IN_SLOT_MAX,
        },
        default_value: || PropValue::U32(0),
        validate: validate_formula_impulse_in_slot,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::FormulaNode`].
pub static FORMULA_NODE_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::FormulaNode,
    title: "FormulaNode",
    role: ComponentRole::Logic,
    category: ComponentCategory::Uncategorized,
    category_path: &["Uncategorized", "Formula"],
    arena_summary_bit: Some(crate::sim_arena::COMP_LOGIC),
    fields: FORMULA_NODE_FIELD_SPECS,
};
