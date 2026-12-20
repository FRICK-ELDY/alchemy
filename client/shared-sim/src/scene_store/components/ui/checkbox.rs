//! `Checkbox` component specification (`UI / Interaction` category, band `2300..=2399` · s-868).
//!
//! Guarantees:
//! - Defines `Checked` (`bool`, default `false`) plus check-indicator and hover highlight colors.
//! - `Checked` can be referenced as a Dual-AST `Logic` `SOURCE_COMPONENT` (`0.0` / `1.0`).
//!
//! Non-guarantees:
//! - Arbitrary client-side callback scripting or multi-state indeterminate tri-state checkboxes.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32x4_prop, encode_bool_prop, encode_f32x4_prop, validate_any_bool,
    validate_color_rgba, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default check-mark indicator RGBA for [`ComponentKind::Checkbox`].
pub const CHECKBOX_DEFAULT_CHECK_COLOR: [f32; 4] = [0.24, 0.72, 0.96, 1.0];
/// Default hover highlight RGBA for [`ComponentKind::Checkbox`].
pub const CHECKBOX_DEFAULT_HOVER_COLOR: [f32; 4] = [0.28, 0.36, 0.52, 1.0];

/// Sparse field specifications for [`ComponentKind::Checkbox`].
pub static CHECKBOX_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::CHECKBOX_CHECKED,
        label: "Checked",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CHECKBOX_CHECK_COLOR,
        label: "Check Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(CHECKBOX_DEFAULT_CHECK_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CHECKBOX_HOVER_COLOR,
        label: "Hover Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(CHECKBOX_DEFAULT_HOVER_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

/// Static component specification for [`ComponentKind::Checkbox`].
pub static CHECKBOX_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Checkbox,
    title: "Checkbox",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: CHECKBOX_FIELD_SPECS,
};
