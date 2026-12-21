//! `ConeCollider` component specification (`Physics / Colliders`, s-926).
//!
//! Guarantees:
//! - Defines finite positive `Radius` (`F32Positive`, field `3400`), finite positive `Height`
//!   (`F32Positive`, field `3401`), and finite local center `Offset` (`F32x3`, field `3402`)
//!   in the `ComponentKind::ConeCollider = 34` band (`3400..=3499`).
//! - Projects Ring 2 `COMP_COLLIDER` summary bit and converts to `ColliderShape::CONE`.
//!
//! Non-guarantees:
//! - Full rigidbody solver configuration, frustum colliders, or compound collider merging.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_f32x3_prop, encode_f32_prop, encode_f32x3_prop, validate_finite_f32x3,
    validate_positive_f32, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `ConeCollider` base radius in meters when unset.
pub const CONE_COLLIDER_DEFAULT_RADIUS: f32 = 0.5;

/// Default `ConeCollider` full height in meters when unset.
pub const CONE_COLLIDER_DEFAULT_HEIGHT: f32 = 1.0;

/// Default local center offset for [`ComponentKind::ConeCollider`] (`[0.0, 0.0, 0.0]` m).
pub const CONE_COLLIDER_DEFAULT_OFFSET: [f32; 3] = [0.0, 0.0, 0.0];

/// Sparse field specifications for [`ComponentKind::ConeCollider`].
static CONE_COLLIDER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::CONE_COLLIDER_RADIUS,
        label: "Radius",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(CONE_COLLIDER_DEFAULT_RADIUS),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CONE_COLLIDER_HEIGHT,
        label: "Height",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(CONE_COLLIDER_DEFAULT_HEIGHT),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CONE_COLLIDER_OFFSET,
        label: "Offset",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3(CONE_COLLIDER_DEFAULT_OFFSET),
        validate: validate_finite_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
];

/// Static component specification for [`ComponentKind::ConeCollider`].
pub static CONE_COLLIDER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ConeCollider,
    title: "ConeCollider",
    role: ComponentRole::Collider,
    category: ComponentCategory::Physics,
    category_path: &["Physics", "Colliders"],
    arena_summary_bit: Some(crate::sim_arena::COMP_COLLIDER),
    fields: CONE_COLLIDER_FIELD_SPECS,
};
