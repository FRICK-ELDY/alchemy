//! `Logic` sandboxed Dual-AST reactive node component specification (`Uncategorized`, S15 / s-769).
//!
//! Guarantees:
//! - Defines bounded Dual-AST Logic sparse fields (`Kind`, `Pulse`, `Src/Dst` refs, ops, scalars).
//! - Projects Ring 2 `COMP_LOGIC` summary bit.
//!
//! Non-guarantees:
//! - Arbitrary untrusted scripting or unbounded node evaluation (see `crate::dual_ast`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_entity_ref_prop, decode_f32_prop, decode_u32_prop,
    encode_component_ref_prop, encode_entity_ref_prop, encode_f32_prop, encode_u32_prop,
    validate_any_u32, validate_component_ref, validate_entity_ref, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

static LOGIC_KIND_LABELS: &[&str] = &[
    "Switch", "Timer", "Variable", "Branch", "Driver", "MathLerp", "MathAdd", "MathMul",
];
static LOGIC_TARGET_OP_LABELS: &[&str] = &[
    "ToggleLight",
    "LightIntensity",
    "SetEmissive",
    "MoveDoorY",
    "RotateDoorYaw",
    "SetNodeActive",
    "ToggleVar",
    "SetFieldF32",
];
static LOGIC_COMPARE_OP_LABELS: &[&str] = &["Truthy", "Equal", "Greater", "Less", "Not"];

fn validate_logic_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 7)
}

fn validate_logic_target_op(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 7)
}

fn validate_logic_compare_op(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 4)
}

/// Lower bound of `LOGIC_VALUE_A` / `LOGIC_VALUE_B` scalars.
pub const LOGIC_SCALAR_MIN: f32 = -1000.0;

/// Upper bound of `LOGIC_VALUE_A` scalar.
pub const LOGIC_SCALAR_MAX: f32 = 1000.0;

/// Upper bound of `LOGIC_VALUE_B` scalar (`0..=100_000` covers component `k * 100` field bands
/// such as `1700..=1799` for `SetComponentFieldF32` while remaining exact in `f32` · s-789).
pub const LOGIC_VALUE_B_MAX: f32 = 100_000.0;

fn validate_logic_scalar(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (LOGIC_SCALAR_MIN..=LOGIC_SCALAR_MAX).contains(f))
}

fn validate_logic_value_b(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (LOGIC_SCALAR_MIN..=LOGIC_VALUE_B_MAX).contains(f))
}

/// Sparse field specifications for [`ComponentKind::Logic`].
pub static LOGIC_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::LOGIC_KIND,
        label: "Logic Kind",
        kind: FieldValueKind::U32Enum {
            labels: LOGIC_KIND_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_logic_kind,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_PULSE,
        label: "Trigger",
        kind: FieldValueKind::TriggerPulse,
        default_value: || PropValue::U32(0),
        validate: validate_any_u32,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_SOURCE_ENTITY,
        label: "Src Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_SOURCE_COMPONENT,
        label: "Src Comp",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_TARGET_ENTITY,
        label: "Dst Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_TARGET_COMPONENT,
        label: "Dst Comp",
        kind: FieldValueKind::ComponentRef { accepts: None },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_TARGET_OP,
        label: "Target Op",
        kind: FieldValueKind::U32Enum {
            labels: LOGIC_TARGET_OP_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_logic_target_op,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_COMPARE_OP,
        label: "Compare",
        kind: FieldValueKind::U32Enum {
            labels: LOGIC_COMPARE_OP_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_logic_compare_op,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_VALUE_A,
        label: "Value A",
        kind: FieldValueKind::F32Range {
            min: LOGIC_SCALAR_MIN,
            max: LOGIC_SCALAR_MAX,
        },
        default_value: || PropValue::F32(0.0),
        validate: validate_logic_scalar,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_VALUE_B,
        label: "Value B",
        kind: FieldValueKind::F32Range {
            min: LOGIC_SCALAR_MIN,
            max: LOGIC_VALUE_B_MAX,
        },
        default_value: || PropValue::F32(1.0),
        validate: validate_logic_value_b,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::Logic`].
pub static LOGIC_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Logic,
    title: "Logic",
    role: ComponentRole::Logic,
    category: ComponentCategory::Uncategorized,
    category_path: &["Uncategorized"],
    arena_summary_bit: Some(crate::sim_arena::COMP_LOGIC),
    fields: LOGIC_FIELD_SPECS,
};
