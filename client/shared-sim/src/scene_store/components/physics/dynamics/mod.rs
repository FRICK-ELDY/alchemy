//! Physics dynamics component specifications (`Physics / Dynamics`, s-787).
//!
//! Guarantees: wiring-only category module for dynamics component specs.
//! Non-guarantees: host physics projection or rigid solver stepping.

mod rigid_body;

pub use rigid_body::{
    RigidBodyMotionType, RIGID_BODY_COMPONENT_SPEC, RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS, RIGID_BODY_DEFAULT_MOTION_TYPE,
    RIGID_BODY_FIELD_SPECS, RIGID_BODY_GRAVITY_SCALE_MAX, RIGID_BODY_GRAVITY_SCALE_MIN,
    RIGID_BODY_LINEAR_DAMPING_MAX, RIGID_BODY_LINEAR_DAMPING_MIN, RIGID_BODY_MOTION_TYPE_LABELS,
};
