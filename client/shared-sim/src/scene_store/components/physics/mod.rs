//! Physics component specifications (`Physics/*`, s-769).
//!
//! Guarantees: wiring-only category module for physics component specs.
//! Non-guarantees: collision solver execution or Ring 2 physics integration.

mod colliders;

pub use colliders::{
    BOX_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_DEFAULT_RADIUS,
};
