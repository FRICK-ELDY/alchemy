//! `UiText` component specification (`UI / Graphics` category, band `1500..=1599`).
//!
//! Guarantees:
//! - Defines UTF-8 text content (`<= MAX_UI_TEXT_BYTES`, no ASCII control characters),
//!   foreground RGBA, font size (`8..=160` px), and horizontal alignment (`Left/Center/Right`).
//!
//! Non-guarantees:
//! - Multi-line rich-text markup or arbitrary font asset loading.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_f32x4_prop, decode_u32_prop, decode_ui_text_prop, encode_bytes_prop,
    encode_f32_prop, encode_f32x4_prop, encode_u32_prop, validate_color_rgba, validate_ui_text,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default foreground RGBA for [`ComponentKind::UiText`].
pub const UI_TEXT_DEFAULT_COLOR: [f32; 4] = [0.95, 0.96, 0.98, 1.0];
/// Default font size in virtual pixels.
pub const UI_TEXT_DEFAULT_SIZE: f32 = 20.0;

static UI_TEXT_ALIGN_LABELS: &[&str] = &["Left", "Center", "Right"];

fn validate_text_size(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(s) if s.is_finite() && (8.0..=160.0).contains(s))
}

fn validate_text_align(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(a) if *a <= 2)
}

/// Sparse field specifications for [`ComponentKind::UiText`].
pub static UI_TEXT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::UI_TEXT_CONTENT,
        label: "Text",
        kind: FieldValueKind::Utf8Text,
        default_value: || PropValue::Bytes(b"Label".to_vec()),
        validate: validate_ui_text,
        wire_encode: encode_bytes_prop,
        wire_decode: decode_ui_text_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_TEXT_COLOR,
        label: "Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_TEXT_DEFAULT_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_TEXT_SIZE,
        label: "Font Size",
        kind: FieldValueKind::F32Range {
            min: 8.0,
            max: 160.0,
        },
        default_value: || PropValue::F32(UI_TEXT_DEFAULT_SIZE),
        validate: validate_text_size,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_TEXT_ALIGN,
        label: "Align",
        kind: FieldValueKind::U32Enum {
            labels: UI_TEXT_ALIGN_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_text_align,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::UiText`].
pub static UI_TEXT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::UiText,
    title: "UI Text",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Graphics"],
    arena_summary_bit: None,
    fields: UI_TEXT_FIELD_SPECS,
};
