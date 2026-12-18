//! `UiImage` component specification (`UI / Graphics` category, band `1400..=1499`).
//!
//! Guarantees:
//! - Defines rounded-box fill RGBA, border RGBA, corner radius (px), and border width (px)
//!   mapped onto `GpuUiPrim::rounded_box`.
//!
//! Non-guarantees:
//! - Arbitrary sprite/texture sampling (Phase 1 covers solid/rounded SDF boxes).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_f32x4_prop, encode_f32_prop, encode_f32x4_prop, validate_color_rgba,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default fill RGBA for [`ComponentKind::UiImage`].
pub const UI_IMAGE_DEFAULT_COLOR: [f32; 4] = [0.18, 0.22, 0.30, 1.0];
/// Default border RGBA for [`ComponentKind::UiImage`].
pub const UI_IMAGE_DEFAULT_BORDER_COLOR: [f32; 4] = [0.35, 0.42, 0.56, 1.0];
/// Default corner radius in virtual pixels.
pub const UI_IMAGE_DEFAULT_CORNER_RADIUS: f32 = 8.0;
/// Default border width in virtual pixels.
pub const UI_IMAGE_DEFAULT_BORDER_WIDTH: f32 = 1.0;

fn validate_corner_radius(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(r) if r.is_finite() && (0.0..=256.0).contains(r))
}

fn validate_border_width(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(w) if w.is_finite() && (0.0..=64.0).contains(w))
}

/// Sparse field specifications for [`ComponentKind::UiImage`].
pub static UI_IMAGE_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::UI_IMAGE_COLOR,
        label: "Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_IMAGE_DEFAULT_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_IMAGE_BORDER_COLOR,
        label: "Border Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_IMAGE_DEFAULT_BORDER_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_IMAGE_CORNER_RADIUS,
        label: "Radius",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: 256.0,
        },
        default_value: || PropValue::F32(UI_IMAGE_DEFAULT_CORNER_RADIUS),
        validate: validate_corner_radius,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_IMAGE_BORDER_WIDTH,
        label: "Border",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: 64.0,
        },
        default_value: || PropValue::F32(UI_IMAGE_DEFAULT_BORDER_WIDTH),
        validate: validate_border_width,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::UiImage`].
pub static UI_IMAGE_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::UiImage,
    title: "UI Image",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Graphics"],
    arena_summary_bit: None,
    fields: UI_IMAGE_FIELD_SPECS,
};
