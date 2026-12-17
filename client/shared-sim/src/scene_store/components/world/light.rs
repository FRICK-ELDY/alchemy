//! `Light` component specification (`World`, R1-4 / s-714 / s-769).
//!
//! Guarantees:
//! - Defines `Kind`, `Color`, `Range`, and `Spot Angles` sparse fields with fail-closed validation.
//! - Projects Ring 2 `COMP_LIGHT` summary bit.
//!
//! Non-guarantees:
//! - Shadow map cascade configuration or volumetric fog parameters.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_f32x4_prop, decode_u32_prop, encode_f32_prop, encode_f32x4_prop,
    encode_u32_prop, validate_non_neg_rgba, validate_positive_f32, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

static LIGHT_KIND_LABELS: &[&str] = &["None", "Directional", "Point", "Spot"];

fn validate_light_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 3)
}

fn validate_spot_angles(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(a)
            if a.iter().all(|x| x.is_finite())
                && (-1.0..=1.0).contains(&a[0])
                && (-1.0..=1.0).contains(&a[1])
                && a[0] >= a[1]
    )
}

/// Sparse field specifications for [`ComponentKind::Light`].
pub static LIGHT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::LIGHT_KIND,
        label: "Kind",
        kind: FieldValueKind::U32Enum {
            labels: LIGHT_KIND_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_light_kind,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LIGHT_COLOR_RGBA,
        label: "Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4([1.0, 1.0, 1.0, 1.0]),
        validate: validate_non_neg_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LIGHT_RANGE,
        label: "Range",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(10.0),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LIGHT_SPOT_ANGLES,
        label: "Spot Angles",
        kind: FieldValueKind::SpotAngles,
        default_value: || PropValue::F32x4([0.95, 0.85, 0.0, 0.0]),
        validate: validate_spot_angles,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

/// Static component specification for [`ComponentKind::Light`].
pub static LIGHT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Light,
    title: "Light",
    role: ComponentRole::Light,
    category: ComponentCategory::World,
    category_path: &["World"],
    arena_summary_bit: Some(crate::sim_arena::COMP_LIGHT),
    fields: LIGHT_FIELD_SPECS,
};
