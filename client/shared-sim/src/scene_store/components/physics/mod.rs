//! Physics component specifications (`Physics/*`, s-769).
//!
//! Guarantees: wiring-only category module for physics component specs.
//! Non-guarantees: collision solver execution or Ring 2 physics integration.

mod colliders;
mod dynamics;

pub use colliders::{
    BOX_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_DEFAULT_RADIUS,
};
pub use dynamics::{
    RigidBodyMotionType, RIGID_BODY_COMPONENT_SPEC, RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS, RIGID_BODY_DEFAULT_MOTION_TYPE,
    RIGID_BODY_FIELD_SPECS, RIGID_BODY_GRAVITY_SCALE_MAX, RIGID_BODY_GRAVITY_SCALE_MIN,
    RIGID_BODY_LINEAR_DAMPING_MAX, RIGID_BODY_LINEAR_DAMPING_MIN, RIGID_BODY_MOTION_TYPE_LABELS,
};
