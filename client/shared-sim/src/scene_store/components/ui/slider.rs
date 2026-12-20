//! `Slider` component specification (`UI / Interaction` category, band `2400..=2499` · s-868).
//!
//! Guarantees:
//! - Defines minimal `f32` slider (`Value`, `Min`, `Max`, `WholeNumbers`, `Direction`, fill/handle
//!   colors) with finite bounded fail-closed validation.
//! - `Value` can be referenced as a Dual-AST `Logic` `SOURCE_COMPONENT`.
//!
//! Non-guarantees:
//! - Polymorphic generic `Slider<T>` registration (Wave 3 ships `f32` only).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32_prop, decode_f32x4_prop, decode_u32_prop, encode_bool_prop,
    encode_f32_prop, encode_f32x4_prop, encode_u32_prop, validate_any_bool, validate_color_rgba,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Minimum allowed numeric bound for [`ComponentKind::Slider`] fields.
pub const SLIDER_SCALAR_MIN: f32 = -10_000.0;
/// Maximum allowed numeric bound for [`ComponentKind::Slider`] fields.
pub const SLIDER_SCALAR_MAX: f32 = 10_000.0;
/// Default active fill bar RGBA for [`ComponentKind::Slider`].
pub const SLIDER_DEFAULT_FILL_COLOR: [f32; 4] = [0.24, 0.72, 0.96, 1.0];
/// Default handle knob RGBA for [`ComponentKind::Slider`].
pub const SLIDER_DEFAULT_HANDLE_COLOR: [f32; 4] = [0.92, 0.96, 1.0, 1.0];

fn validate_slider_scalar(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(x) if x.is_finite() && *x >= SLIDER_SCALAR_MIN && *x <= SLIDER_SCALAR_MAX
    )
}

fn validate_slider_direction(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(0 | 1))
}

/// Sparse field specifications for [`ComponentKind::Slider`].
pub static SLIDER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::SLIDER_VALUE,
        label: "Value",
        kind: FieldValueKind::F32Range {
            min: SLIDER_SCALAR_MIN,
            max: SLIDER_SCALAR_MAX,
        },
        default_value: || PropValue::F32(0.0),
        validate: validate_slider_scalar,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SLIDER_MIN,
        label: "Min",
        kind: FieldValueKind::F32Range {
            min: SLIDER_SCALAR_MIN,
            max: SLIDER_SCALAR_MAX,
        },
        default_value: || PropValue::F32(0.0),
        validate: validate_slider_scalar,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SLIDER_MAX,
        label: "Max",
        kind: FieldValueKind::F32Range {
            min: SLIDER_SCALAR_MIN,
            max: SLIDER_SCALAR_MAX,
        },
        default_value: || PropValue::F32(1.0),
        validate: validate_slider_scalar,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SLIDER_WHOLE_NUMBERS,
        label: "Whole Numbers",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SLIDER_DIRECTION,
        label: "Direction",
        kind: FieldValueKind::U32Enum {
            labels: &["Horizontal", "Vertical"],
        },
        default_value: || PropValue::U32(0),
        validate: validate_slider_direction,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SLIDER_FILL_COLOR,
        label: "Fill Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(SLIDER_DEFAULT_FILL_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SLIDER_HANDLE_COLOR,
        label: "Handle Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(SLIDER_DEFAULT_HANDLE_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

/// Static component specification for [`ComponentKind::Slider`].
pub static SLIDER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Slider,
    title: "Slider",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: SLIDER_FIELD_SPECS,
};
