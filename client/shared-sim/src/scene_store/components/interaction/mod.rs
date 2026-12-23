//! Interaction component specifications (`Interaction`, s-769).
//!
//! Guarantees: wiring-only category module for interaction component specs.
//! Non-guarantees: input raycasting or grab kinematics.

mod dev_tool;
mod flux_tool;
mod grabbable;

pub use dev_tool::DEV_TOOL_COMPONENT_SPEC;
pub use flux_tool::FLUX_TOOL_COMPONENT_SPEC;
pub use grabbable::GRABBABLE_COMPONENT_SPEC;
