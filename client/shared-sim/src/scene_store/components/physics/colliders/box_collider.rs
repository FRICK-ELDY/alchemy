//! `BoxCollider` component specification (`Physics / Colliders`, s-714 / s-715 / s-769 / s-883).
//!
//! Guarantees:
//! - Defines finite positive local half-extent `Size` (`F32x3`) and finite local center `Offset` (`F32x3`).
//! - Projects Ring 2 `COMP_COLLIDER` summary bit and OBB collider bounds (`half_extents`, `offset`).
//!
//! Non-guarantees:
//! - Full rigidbody solver configuration or compound collider merging.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32x3_prop, encode_f32x3_prop, validate_finite_f32x3, validate_positive_f32x3,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default local half-extents for [`ComponentKind::BoxCollider`] (`[0.5, 0.5, 0.5]` m).
pub const BOX_COLLIDER_DEFAULT_SIZE: [f32; 3] = [0.5, 0.5, 0.5];

/// Default local center offset for [`ComponentKind::BoxCollider`] (`[0.0, 0.0, 0.0]` m · s-883).
pub const BOX_COLLIDER_DEFAULT_OFFSET: [f32; 3] = [0.0, 0.0, 0.0];

/// Sparse field specifications for [`ComponentKind::BoxCollider`].
static BOX_COLLIDER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::BOX_COLLIDER_SIZE,
        label: "Size",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3(BOX_COLLIDER_DEFAULT_SIZE),
        validate: validate_positive_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
    FieldSpec {
        field_id: edit_field_id::BOX_COLLIDER_OFFSET,
        label: "Offset",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3(BOX_COLLIDER_DEFAULT_OFFSET),
        validate: validate_finite_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
];

/// Static component specification for [`ComponentKind::BoxCollider`].
pub static BOX_COLLIDER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::BoxCollider,
    title: "BoxCollider",
    role: ComponentRole::Collider,
    category: ComponentCategory::Physics,
    category_path: &["Physics", "Colliders"],
    arena_summary_bit: Some(crate::sim_arena::COMP_COLLIDER),
    fields: BOX_COLLIDER_FIELD_SPECS,
};
