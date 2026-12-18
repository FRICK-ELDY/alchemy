//! Physics dynamics component specifications (`Physics / Dynamics`, s-787).
//!
//! Guarantees: wiring-only category module for dynamics component specs.
//! Non-guarantees: host physics projection or rigid solver stepping.

mod rigid_body;

pub use rigid_body::{
    RigidBodyMotionType, RIGID_BODY_COMPONENT_SPEC, RIGID_BODY_DEFAULT_MASS,
    RIGID_BODY_DEFAULT_MOTION_TYPE, RIGID_BODY_FIELD_SPECS, RIGID_BODY_MOTION_TYPE_LABELS,
};
