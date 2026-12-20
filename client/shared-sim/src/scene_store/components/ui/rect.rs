//! `RectTransform` component specification (`UI` category, band `1200..=1299`).
//!
//! Guarantees:
//! - Defines normalized anchor bounds `[min_x, min_y, max_x, max_y]` in `0.0..=1.0` (`min <= max`)
//!   and finite virtual-pixel offsets `[min_x, min_y, max_x, max_y]` relative to the parent rect.
//! - Uses [`FieldValueKind::F32x4`] (not `ColorRgba`) for 4-element numeric editing.
//! - Rejects inverted anchors or non-finite values fail-closed.
//!
//! Non-guarantees:
//! - 2D rotation or pivot transforms (axis-aligned inside the parent `Canvas`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32x4_prop, encode_f32x4_prop, ComponentCategory, ComponentSpec, FieldSpec,
    FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default normalized anchors filling the parent rect (`[0, 0, 1, 1]`).
pub const UI_RECT_DEFAULT_ANCHORS: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Default pixel offsets (`[0, 0, 0, 0]`).
pub const UI_RECT_DEFAULT_OFFSETS: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
/// Maximum absolute virtual-pixel offset per edge (`-10_000..=10_000`).
pub const UI_RECT_MAX_OFFSET_PX: f32 = 10_000.0;

fn validate_anchors(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4([min_x, min_y, max_x, max_y])
            if min_x.is_finite()
                && min_y.is_finite()
                && max_x.is_finite()
                && max_y.is_finite()
                && (0.0..=1.0).contains(min_x)
                && (0.0..=1.0).contains(min_y)
                && (0.0..=1.0).contains(max_x)
                && (0.0..=1.0).contains(max_y)
                && min_x <= max_x
                && min_y <= max_y
    )
}

fn validate_offsets(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(arr)
            if arr
                .iter()
                .all(|x| x.is_finite() && (-UI_RECT_MAX_OFFSET_PX..=UI_RECT_MAX_OFFSET_PX).contains(x))
    )
}

/// Sparse field specifications for [`ComponentKind::RectTransform`].
pub static UI_RECT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::UI_RECT_ANCHORS,
        label: "Anchors",
        kind: FieldValueKind::F32x4 {
            labels: ["X0", "Y0", "X1", "Y1"],
            min: 0.0,
            max: 1.0,
        },
        default_value: || PropValue::F32x4(UI_RECT_DEFAULT_ANCHORS),
        validate: validate_anchors,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_RECT_OFFSETS,
        label: "Offsets",
        kind: FieldValueKind::F32x4 {
            labels: ["X0", "Y0", "X1", "Y1"],
            min: -UI_RECT_MAX_OFFSET_PX,
            max: UI_RECT_MAX_OFFSET_PX,
        },
        default_value: || PropValue::F32x4(UI_RECT_DEFAULT_OFFSETS),
        validate: validate_offsets,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

/// Static component specification for [`ComponentKind::RectTransform`].
pub static UI_RECT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::RectTransform,
    title: "RectTransform",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI"],
    arena_summary_bit: None,
    fields: UI_RECT_FIELD_SPECS,
};
