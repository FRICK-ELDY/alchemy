//! `FormulaRoot` graph-boundary component specification (`Uncategorized / Formula`, s-909).
//!
//! Guarantees:
//! - Defines `FormulaRoot` sparse fields in band `3100..=3199` (`Unpacked`, `Enabled`, `SchemaVersion`).
//! - Projects Ring 2 `COMP_LOGIC` summary bit only (never Mesh/Collider/Grab/RigidBody).
//! - Rejects unknown `FORMULA_ROOT_SCHEMA_VERSION` fail-closed at wire validation.
//!
//! Non-guarantees:
//! - Runtime evaluation (see `crate::dual_ast`) or 3D spatial Pack/Unpack rendering (s-913/s-914).

use alchemy_protocol::edit_field_id;

use crate::dual_ast::FORMULA_ROOT_SCHEMA_VERSION_V1;
use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_u32_prop, encode_bool_prop, encode_u32_prop, validate_any_bool,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

fn validate_formula_schema_version(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(ver) if *ver == FORMULA_ROOT_SCHEMA_VERSION_V1)
}

/// Sparse field specifications for [`ComponentKind::FormulaRoot`] (`3100..=3102`).
pub static FORMULA_ROOT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::FORMULA_ROOT_UNPACKED,
        label: "Unpacked",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_ROOT_ENABLED,
        label: "Enabled",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
        label: "Schema Ver",
        kind: FieldValueKind::U32Range {
            min: FORMULA_ROOT_SCHEMA_VERSION_V1,
            max: FORMULA_ROOT_SCHEMA_VERSION_V1,
        },
        default_value: || PropValue::U32(FORMULA_ROOT_SCHEMA_VERSION_V1),
        validate: validate_formula_schema_version,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::FormulaRoot`].
pub static FORMULA_ROOT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::FormulaRoot,
    title: "FormulaRoot",
    role: ComponentRole::Logic,
    category: ComponentCategory::Uncategorized,
    category_path: &["Uncategorized", "Formula"],
    arena_summary_bit: Some(crate::sim_arena::COMP_LOGIC),
    fields: FORMULA_ROOT_FIELD_SPECS,
};
