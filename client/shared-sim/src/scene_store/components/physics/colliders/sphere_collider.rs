//! `SphereCollider` component specification (`Physics / Colliders`, s-772).
//!
//! Guarantees:
//! - Defines finite positive `Radius` (`F32Positive`, field `1000` in the `k = 10` band `1000..=1099`).
//! - Projects Ring 2 `COMP_COLLIDER` summary bit and converts to `ColliderShape::SPHERE`.
//!
//! Non-guarantees:
//! - Full rigidbody solver configuration or non-uniform ellipsoid colliders.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, encode_f32_prop, validate_positive_f32, ComponentCategory, ComponentSpec,
    FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `SphereCollider` radius in meters when unset.
pub const SPHERE_COLLIDER_DEFAULT_RADIUS: f32 = 0.5;

/// Sparse field specifications for [`ComponentKind::SphereCollider`].
static SPHERE_COLLIDER_FIELD_SPECS: &[FieldSpec] = &[FieldSpec {
    field_id: edit_field_id::SPHERE_COLLIDER_RADIUS,
    label: "Radius",
    kind: FieldValueKind::F32Positive,
    default_value: || PropValue::F32(SPHERE_COLLIDER_DEFAULT_RADIUS),
    validate: validate_positive_f32,
    wire_encode: encode_f32_prop,
    wire_decode: decode_f32_prop,
}];

/// Static component specification for [`ComponentKind::SphereCollider`].
pub static SPHERE_COLLIDER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::SphereCollider,
    title: "SphereCollider",
    role: ComponentRole::Collider,
    category: ComponentCategory::Physics,
    category_path: &["Physics", "Colliders"],
    arena_summary_bit: Some(crate::sim_arena::COMP_COLLIDER),
    fields: SPHERE_COLLIDER_FIELD_SPECS,
};
