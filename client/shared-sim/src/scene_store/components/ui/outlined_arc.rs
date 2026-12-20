//! `OutlinedArc` component specification (`UI / Graphics` category, band `2700..=2799` · s-869).
//!
//! Guarantees:
//! - Defines an annular sector rendered as a single 64B `GpuUiPrim` (`UiPrimKind::OutlinedArc`)
//!   with SDF anti-aliasing, fill color, border color, and border width (zero CPU mesh rebuild).
//! - Rejects non-finite values, out-of-range angles, negative/out-of-range radii, and inverted
//!   or degenerate radii (`inner_radius >= outer_radius`) fail-closed.
//!
//! Non-guarantees:
//! - Arbitrary Bezier paths or multi-stop radial gradients.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_f32x4_prop, encode_f32_prop, encode_f32x4_prop, validate_color_rgba,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default start angle in degrees for [`ComponentKind::OutlinedArc`] (visual Y-up, `0° = +X`).
pub const OUTLINED_ARC_DEFAULT_START_ANGLE: f32 = 0.0;
/// Default sweep angle in degrees for [`ComponentKind::OutlinedArc`].
pub const OUTLINED_ARC_DEFAULT_SWEEP_ANGLE: f32 = 90.0;
/// Default normalized inner radius ratio (`0.0..=1.0`) for [`ComponentKind::OutlinedArc`].
pub const OUTLINED_ARC_DEFAULT_INNER_RADIUS: f32 = 0.4;
/// Default normalized outer radius ratio (`0.0..=1.0`) for [`ComponentKind::OutlinedArc`].
pub const OUTLINED_ARC_DEFAULT_OUTER_RADIUS: f32 = 0.95;
/// Default fill RGBA for [`ComponentKind::OutlinedArc`].
pub const OUTLINED_ARC_DEFAULT_FILL_COLOR: [f32; 4] = [0.18, 0.22, 0.30, 0.92];
/// Default border RGBA for [`ComponentKind::OutlinedArc`].
pub const OUTLINED_ARC_DEFAULT_BORDER_COLOR: [f32; 4] = [0.42, 0.56, 0.78, 1.0];
/// Default border width in virtual pixels for [`ComponentKind::OutlinedArc`].
pub const OUTLINED_ARC_DEFAULT_BORDER_WIDTH: f32 = 1.5;

/// Validate combined `OutlinedArc` geometric parameters fail-closed.
///
/// Rejects non-finite values, out-of-range angles (`start` outside `-360..=360`,
/// `sweep` outside `(0, 360]`), radii outside `0..=1`, and inverted/degenerate radii
/// (`inner_radius >= outer_radius`).
#[inline]
pub fn validate_outlined_arc_geometry(
    start_angle_deg: f32,
    sweep_angle_deg: f32,
    inner_radius: f32,
    outer_radius: f32,
) -> bool {
    start_angle_deg.is_finite()
        && (-360.0..=360.0).contains(&start_angle_deg)
        && sweep_angle_deg.is_finite()
        && sweep_angle_deg > 0.0
        && sweep_angle_deg <= 360.0
        && inner_radius.is_finite()
        && outer_radius.is_finite()
        && (0.0..=1.0).contains(&inner_radius)
        && (0.0..=1.0).contains(&outer_radius)
        && inner_radius < outer_radius
}

fn validate_start_angle(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(a) if a.is_finite() && (-360.0..=360.0).contains(a))
}

fn validate_sweep_angle(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(a) if a.is_finite() && *a > 0.0 && *a <= 360.0)
}

fn validate_radius_ratio(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(r) if r.is_finite() && (0.0..=1.0).contains(r))
}

fn validate_border_width(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(w) if w.is_finite() && (0.0..=64.0).contains(w))
}

/// Sparse field specifications for [`ComponentKind::OutlinedArc`].
pub static OUTLINED_ARC_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_START_ANGLE,
        label: "Start Angle",
        kind: FieldValueKind::F32Range {
            min: -360.0,
            max: 360.0,
        },
        default_value: || PropValue::F32(OUTLINED_ARC_DEFAULT_START_ANGLE),
        validate: validate_start_angle,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_SWEEP_ANGLE,
        label: "Sweep Angle",
        kind: FieldValueKind::F32Range {
            min: 0.1,
            max: 360.0,
        },
        default_value: || PropValue::F32(OUTLINED_ARC_DEFAULT_SWEEP_ANGLE),
        validate: validate_sweep_angle,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_INNER_RADIUS,
        label: "Inner Radius",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(OUTLINED_ARC_DEFAULT_INNER_RADIUS),
        validate: validate_radius_ratio,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
        label: "Outer Radius",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(OUTLINED_ARC_DEFAULT_OUTER_RADIUS),
        validate: validate_radius_ratio,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_FILL_COLOR,
        label: "Fill Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(OUTLINED_ARC_DEFAULT_FILL_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_BORDER_COLOR,
        label: "Border Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(OUTLINED_ARC_DEFAULT_BORDER_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::OUTLINED_ARC_BORDER_WIDTH,
        label: "Border Width",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: 64.0,
        },
        default_value: || PropValue::F32(OUTLINED_ARC_DEFAULT_BORDER_WIDTH),
        validate: validate_border_width,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::OutlinedArc`].
pub static OUTLINED_ARC_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::OutlinedArc,
    title: "OutlinedArc",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Graphics"],
    arena_summary_bit: None,
    fields: OUTLINED_ARC_FIELD_SPECS,
};
