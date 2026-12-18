//! World / reactive component specifications (`World` and `Uncategorized`, s-769).
//!
//! Guarantees: wiring-only category module for world lighting and logic specs.
//! Non-guarantees: light uniform packing or Dual-AST execution.

mod light;
mod logic;

pub use light::{LIGHT_COMPONENT_SPEC, LIGHT_FIELD_SPECS};
pub use logic::{
    LOGIC_COMPONENT_SPEC, LOGIC_FIELD_SPECS, LOGIC_SCALAR_MAX, LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX,
};
