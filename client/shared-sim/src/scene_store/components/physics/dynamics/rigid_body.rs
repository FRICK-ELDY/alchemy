//! `RigidBody` component specification (`Physics / Dynamics`, s-787 / s-789).
//!
//! Guarantees:
//! - Defines `MotionType` (`U32Enum`, field `1700`: `0 = Dynamic`, `1 = Kinematic`, `2 = Static`),
//!   finite positive `Mass` (`F32Positive`, field `1701`, default `1.0` kg),
//!   `GravityScale` (`F32Range { min: -10.0, max: 10.0 }`, field `1702`, default `1.0`),
//!   and `LinearDamping` (`F32Range { min: 0.0, max: 1.0 }`, field `1703`, default `0.0`)
//!   in the `ComponentKind::RigidBody = 17` band (`1700..=1799`).
//! - Projects Ring 2 [`crate::sim_arena::COMP_RIGID_BODY`] (`1 << 3`) summary bit.
//! - Rejects unknown `MotionType` discriminants and non-finite / out-of-range values fail-closed.
//!
//! Non-guarantees:
//! - Angular damping, inertia tensors, friction/restitution, or Rapier / AVBD solver execution (s-790).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_u32_prop, encode_f32_prop, encode_u32_prop, validate_positive_f32,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `RigidBody` motion type wire discriminant (`0 = Dynamic`).
pub const RIGID_BODY_DEFAULT_MOTION_TYPE: u32 = 0;

/// Default `RigidBody` mass in kilograms when unset.
pub const RIGID_BODY_DEFAULT_MASS: f32 = 1.0;

/// Default `RigidBody` gravity multiplier when unset (`1.0` = normal world gravity · s-789).
pub const RIGID_BODY_DEFAULT_GRAVITY_SCALE: f32 = 1.0;

/// Minimum allowed `RigidBody` gravity multiplier (`-10.0`, upward reverse gravity · s-789).
pub const RIGID_BODY_GRAVITY_SCALE_MIN: f32 = -10.0;

/// Maximum allowed `RigidBody` gravity multiplier (`10.0` · s-789).
pub const RIGID_BODY_GRAVITY_SCALE_MAX: f32 = 10.0;

/// Default `RigidBody` linear velocity damping in `[1/s]` when unset (`0.0` = undamped · s-789).
pub const RIGID_BODY_DEFAULT_LINEAR_DAMPING: f32 = 0.0;

/// Minimum allowed `RigidBody` linear damping (`0.0` · s-789).
pub const RIGID_BODY_LINEAR_DAMPING_MIN: f32 = 0.0;

/// Maximum allowed `RigidBody` linear damping (`1.0` · s-789).
pub const RIGID_BODY_LINEAR_DAMPING_MAX: f32 = 1.0;

/// UI labels for `RigidBody` `MotionType` enum values (`0..=2`).
pub const RIGID_BODY_MOTION_TYPE_LABELS: &[&str] = &["Dynamic", "Kinematic", "Static"];

/// Motion mode of a [`ComponentKind::RigidBody`] component (s-787).
///
/// Discriminants are wire-stable (`RIGID_BODY_MOTION_TYPE` = `1700`):
/// `0 = Dynamic`, `1 = Kinematic`, `2 = Static`.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RigidBodyMotionType {
    /// Simulated by the physics solver with finite inverse mass (`1.0 / mass`).
    #[default]
    Dynamic = 0,
    /// Driven by external transforms / animation (`inv_mass = 0.0`, movable).
    Kinematic = 1,
    /// Immovable world body (`inv_mass = 0.0`).
    Static = 2,
}

impl RigidBodyMotionType {
    /// Convert a wire `u32` discriminant to [`RigidBodyMotionType`] (fail-closed on unknown values).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Dynamic),
            1 => Some(Self::Kinematic),
            2 => Some(Self::Static),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

fn validate_rigid_body_motion_type(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(m) if RigidBodyMotionType::from_u32(*m).is_some())
}

fn validate_rigid_body_gravity_scale(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(g)
            if g.is_finite()
                && (RIGID_BODY_GRAVITY_SCALE_MIN..=RIGID_BODY_GRAVITY_SCALE_MAX).contains(g)
    )
}

fn validate_rigid_body_linear_damping(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(d)
            if d.is_finite()
                && (RIGID_BODY_LINEAR_DAMPING_MIN..=RIGID_BODY_LINEAR_DAMPING_MAX).contains(d)
    )
}

/// Sparse field specifications for [`ComponentKind::RigidBody`].
pub static RIGID_BODY_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::RIGID_BODY_MOTION_TYPE,
        label: "MotionType",
        kind: FieldValueKind::U32Enum {
            labels: RIGID_BODY_MOTION_TYPE_LABELS,
        },
        default_value: || PropValue::U32(RIGID_BODY_DEFAULT_MOTION_TYPE),
        validate: validate_rigid_body_motion_type,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::RIGID_BODY_MASS,
        label: "Mass",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(RIGID_BODY_DEFAULT_MASS),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
        label: "GravityScale",
        kind: FieldValueKind::F32Range {
            min: RIGID_BODY_GRAVITY_SCALE_MIN,
            max: RIGID_BODY_GRAVITY_SCALE_MAX,
        },
        default_value: || PropValue::F32(RIGID_BODY_DEFAULT_GRAVITY_SCALE),
        validate: validate_rigid_body_gravity_scale,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::RIGID_BODY_LINEAR_DAMPING,
        label: "LinearDamping",
        kind: FieldValueKind::F32Range {
            min: RIGID_BODY_LINEAR_DAMPING_MIN,
            max: RIGID_BODY_LINEAR_DAMPING_MAX,
        },
        default_value: || PropValue::F32(RIGID_BODY_DEFAULT_LINEAR_DAMPING),
        validate: validate_rigid_body_linear_damping,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::RigidBody`].
pub static RIGID_BODY_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::RigidBody,
    title: "RigidBody",
    role: ComponentRole::PhysicsBody,
    category: ComponentCategory::Physics,
    category_path: &["Physics", "Dynamics"],
    arena_summary_bit: Some(crate::sim_arena::COMP_RIGID_BODY),
    fields: RIGID_BODY_FIELD_SPECS,
};
