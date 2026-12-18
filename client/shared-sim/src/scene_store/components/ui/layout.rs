//! `UiLayout` component specification (`UI / Layout` category, band `1300..=1399`).
//!
//! Guarantees:
//! - Defines 1-pass Vertical / Horizontal child stack layout parameters (`Direction`, `Spacing`,
//!   `Padding`, `Align`) with bounded non-negative virtual-pixel ranges.
//!
//! Non-guarantees:
//! - Full CSS Flexbox wrapping or multi-pass intrinsic sizing.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_f32x4_prop, decode_u32_prop, encode_f32_prop, encode_f32x4_prop,
    encode_u32_prop, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default child spacing in virtual pixels.
pub const UI_LAYOUT_DEFAULT_SPACING: f32 = 8.0;
/// Default inner padding `[top, right, bottom, left]` in virtual pixels.
pub const UI_LAYOUT_DEFAULT_PADDING: [f32; 4] = [12.0, 12.0, 12.0, 12.0];

static UI_LAYOUT_DIRECTION_LABELS: &[&str] = &["Vertical", "Horizontal"];
static UI_LAYOUT_ALIGN_LABELS: &[&str] = &["Start", "Center", "End", "Stretch"];

fn validate_direction(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(d) if *d <= 1)
}

fn validate_align(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(a) if *a <= 3)
}

fn validate_spacing(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(s) if s.is_finite() && (0.0..=512.0).contains(s))
}

fn validate_padding(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(p) if p.iter().all(|x| x.is_finite() && (0.0..=512.0).contains(x))
    )
}

/// Sparse field specifications for [`ComponentKind::UiLayout`].
pub static UI_LAYOUT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::UI_LAYOUT_DIRECTION,
        label: "Direction",
        kind: FieldValueKind::U32Enum {
            labels: UI_LAYOUT_DIRECTION_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_direction,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_LAYOUT_SPACING,
        label: "Spacing",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: 512.0,
        },
        default_value: || PropValue::F32(UI_LAYOUT_DEFAULT_SPACING),
        validate: validate_spacing,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_LAYOUT_PADDING,
        label: "Padding",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_LAYOUT_DEFAULT_PADDING),
        validate: validate_padding,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_LAYOUT_ALIGN,
        label: "Align",
        kind: FieldValueKind::U32Enum {
            labels: UI_LAYOUT_ALIGN_LABELS,
        },
        default_value: || PropValue::U32(3),
        validate: validate_align,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::UiLayout`].
pub static UI_LAYOUT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::UiLayout,
    title: "UI Layout",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Layout"],
    arena_summary_bit: None,
    fields: UI_LAYOUT_FIELD_SPECS,
};
