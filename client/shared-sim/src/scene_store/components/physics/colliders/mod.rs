//! Collider component specifications (`Physics / Colliders`, s-769).
//!
//! Guarantees: wiring-only subcategory module for collider specs.
//! Non-guarantees: broadphase/narrowphase collision detection.

mod box_collider;
mod cone_collider;
mod sphere_collider;

pub use box_collider::BOX_COLLIDER_COMPONENT_SPEC;
pub use cone_collider::{
    CONE_COLLIDER_COMPONENT_SPEC, CONE_COLLIDER_DEFAULT_HEIGHT, CONE_COLLIDER_DEFAULT_OFFSET,
    CONE_COLLIDER_DEFAULT_RADIUS,
};
pub use sphere_collider::{SPHERE_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_DEFAULT_RADIUS};
