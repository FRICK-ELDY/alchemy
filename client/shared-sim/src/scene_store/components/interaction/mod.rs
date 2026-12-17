//! Interaction component specifications (`Interaction`, s-769).
//!
//! Guarantees: wiring-only category module for interaction component specs.
//! Non-guarantees: input raycasting or grab kinematics.

mod grabbable;

pub use grabbable::GRABBABLE_COMPONENT_SPEC;
