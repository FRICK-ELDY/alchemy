//! `ScrollRect` component specification (`UI / Interaction` category, band `2500..=2599` · s-868).
//!
//! Guarantees:
//! - Defines 2D scroll axis toggles, optional explicit virtual content bounds (`0.0` = auto),
//!   and scroll sensitivity with fail-closed validation.
//! - Scroll offset itself is client-local volatile state (0-Byte network traffic by default).
//!
//! Non-guarantees:
//! - Room-wide synchronized scroll position across peers.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32_prop, encode_bool_prop, encode_f32_prop, validate_any_bool,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Maximum allowed explicit virtual content size in px for [`ComponentKind::ScrollRect`].
pub const SCROLL_RECT_MAX_CONTENT_PX: f32 = 16_384.0;
/// Minimum scroll sensitivity multiplier for [`ComponentKind::ScrollRect`].
pub const SCROLL_RECT_MIN_SENSITIVITY: f32 = 0.01;
/// Maximum scroll sensitivity multiplier for [`ComponentKind::ScrollRect`].
pub const SCROLL_RECT_MAX_SENSITIVITY: f32 = 100.0;
/// Default scroll sensitivity multiplier for [`ComponentKind::ScrollRect`].
pub const SCROLL_RECT_DEFAULT_SENSITIVITY: f32 = 1.0;

fn validate_content_size(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(x) if x.is_finite() && *x >= 0.0 && *x <= SCROLL_RECT_MAX_CONTENT_PX
    )
}

fn validate_sensitivity(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(x)
            if x.is_finite()
                && *x >= SCROLL_RECT_MIN_SENSITIVITY
                && *x <= SCROLL_RECT_MAX_SENSITIVITY
    )
}

/// Sparse field specifications for [`ComponentKind::ScrollRect`].
pub static SCROLL_RECT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::SCROLL_RECT_HORIZONTAL,
        label: "Horizontal",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SCROLL_RECT_VERTICAL,
        label: "Vertical",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SCROLL_RECT_CONTENT_WIDTH,
        label: "Content Width",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: SCROLL_RECT_MAX_CONTENT_PX,
        },
        default_value: || PropValue::F32(0.0),
        validate: validate_content_size,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SCROLL_RECT_CONTENT_HEIGHT,
        label: "Content Height",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: SCROLL_RECT_MAX_CONTENT_PX,
        },
        default_value: || PropValue::F32(0.0),
        validate: validate_content_size,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SCROLL_RECT_SENSITIVITY,
        label: "Sensitivity",
        kind: FieldValueKind::F32Range {
            min: SCROLL_RECT_MIN_SENSITIVITY,
            max: SCROLL_RECT_MAX_SENSITIVITY,
        },
        default_value: || PropValue::F32(SCROLL_RECT_DEFAULT_SENSITIVITY),
        validate: validate_sensitivity,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::ScrollRect`].
pub static SCROLL_RECT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ScrollRect,
    title: "ScrollRect",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: SCROLL_RECT_FIELD_SPECS,
};
