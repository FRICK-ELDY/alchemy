//! `ArcLayout` component specification (`UI / Layout` category, band `2800..=2899` · s-869).
//!
//! Guarantees:
//! - Defines polar annular sector layout parameters (`StartAngle`, `TotalArc`, `Separation`,
//!   `InnerRadius`, `OuterRadius`, `Clockwise`, `LabelRadius`) with fail-closed validation.
//! - Rejects non-finite values, invalid angles (`TotalArc <= 0` or `> 360`), negative or
//!   out-of-range separation/radii, and inverted/degenerate radii (`InnerRadius >= OuterRadius`).
//!
//! Non-guarantees:
//! - Runtime polar sector solving (lives in `client/app/src/world_ui/layout/arc.rs`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32_prop, encode_bool_prop, encode_f32_prop, validate_any_bool,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default start angle in degrees for [`ComponentKind::ArcLayout`] (`90°` = 12 o'clock).
pub const ARC_LAYOUT_DEFAULT_START_ANGLE: f32 = 90.0;
/// Default total arc span in degrees for [`ComponentKind::ArcLayout`].
pub const ARC_LAYOUT_DEFAULT_TOTAL_ARC: f32 = 360.0;
/// Default angular separation between adjacent sectors in degrees.
pub const ARC_LAYOUT_DEFAULT_SEPARATION: f32 = 4.0;
/// Default normalized inner radius ratio (`0.0..=1.0`) for [`ComponentKind::ArcLayout`].
pub const ARC_LAYOUT_DEFAULT_INNER_RADIUS: f32 = 0.38;
/// Default normalized outer radius ratio (`0.0..=1.0`) for [`ComponentKind::ArcLayout`].
pub const ARC_LAYOUT_DEFAULT_OUTER_RADIUS: f32 = 0.94;
/// Default label center radius ratio (`0.0` = auto midpoint of `inner_radius` and `outer_radius`).
pub const ARC_LAYOUT_DEFAULT_LABEL_RADIUS: f32 = 0.0;

/// Validate combined `ArcLayout` geometric parameters fail-closed.
///
/// Rejects non-finite values, out-of-range angles, separation outside `0..=90`,
/// radii outside `0..=1`, inverted/degenerate radii (`inner_radius >= outer_radius`),
/// and `label_radius` outside `0..=1`.
#[inline]
pub fn validate_arc_layout_geometry(
    start_angle_deg: f32,
    total_arc_deg: f32,
    separation_deg: f32,
    inner_radius: f32,
    outer_radius: f32,
    label_radius: f32,
) -> bool {
    start_angle_deg.is_finite()
        && (-360.0..=360.0).contains(&start_angle_deg)
        && total_arc_deg.is_finite()
        && total_arc_deg > 0.0
        && total_arc_deg <= 360.0
        && separation_deg.is_finite()
        && (0.0..=90.0).contains(&separation_deg)
        && inner_radius.is_finite()
        && outer_radius.is_finite()
        && (0.0..=1.0).contains(&inner_radius)
        && (0.0..=1.0).contains(&outer_radius)
        && inner_radius < outer_radius
        && label_radius.is_finite()
        && (0.0..=1.0).contains(&label_radius)
}

fn validate_start_angle(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(a) if a.is_finite() && (-360.0..=360.0).contains(a))
}

fn validate_total_arc(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(a) if a.is_finite() && *a > 0.0 && *a <= 360.0)
}

fn validate_separation(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(s) if s.is_finite() && (0.0..=90.0).contains(s))
}

fn validate_radius_ratio(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(r) if r.is_finite() && (0.0..=1.0).contains(r))
}

/// Sparse field specifications for [`ComponentKind::ArcLayout`].
pub static ARC_LAYOUT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_START_ANGLE,
        label: "Start Angle",
        kind: FieldValueKind::F32Range {
            min: -360.0,
            max: 360.0,
        },
        default_value: || PropValue::F32(ARC_LAYOUT_DEFAULT_START_ANGLE),
        validate: validate_start_angle,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_TOTAL_ARC,
        label: "Total Arc",
        kind: FieldValueKind::F32Range {
            min: 0.1,
            max: 360.0,
        },
        default_value: || PropValue::F32(ARC_LAYOUT_DEFAULT_TOTAL_ARC),
        validate: validate_total_arc,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_SEPARATION,
        label: "Separation",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: 90.0,
        },
        default_value: || PropValue::F32(ARC_LAYOUT_DEFAULT_SEPARATION),
        validate: validate_separation,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_INNER_RADIUS,
        label: "Inner Radius",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(ARC_LAYOUT_DEFAULT_INNER_RADIUS),
        validate: validate_radius_ratio,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_OUTER_RADIUS,
        label: "Outer Radius",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(ARC_LAYOUT_DEFAULT_OUTER_RADIUS),
        validate: validate_radius_ratio,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_CLOCKWISE,
        label: "Clockwise",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::ARC_LAYOUT_LABEL_RADIUS,
        label: "Label Radius",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(ARC_LAYOUT_DEFAULT_LABEL_RADIUS),
        validate: validate_radius_ratio,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::ArcLayout`].
pub static ARC_LAYOUT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ArcLayout,
    title: "ArcLayout",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Layout"],
    arena_summary_bit: None,
    fields: ARC_LAYOUT_FIELD_SPECS,
};
