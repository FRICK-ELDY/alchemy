//! World / reactive component specifications (`World` and `Uncategorized`, s-769).
//!
//! Guarantees: wiring-only category module for world lighting and logic specs.
//! Non-guarantees: light uniform packing or Dual-AST execution.

mod formula_node;
mod formula_root;
mod light;
mod logic;

pub use formula_node::{
    FORMULA_NODE_COMPONENT_SPEC, FORMULA_NODE_CONST_MAX, FORMULA_NODE_CONST_MIN,
    FORMULA_NODE_FIELD_ID_MAX, FORMULA_NODE_FIELD_SPECS, FORMULA_NODE_IMPULSE_IN_SLOT_MAX,
};
pub use formula_root::{FORMULA_ROOT_COMPONENT_SPEC, FORMULA_ROOT_FIELD_SPECS};
pub use light::{LIGHT_COMPONENT_SPEC, LIGHT_FIELD_SPECS};
pub use logic::{
    LOGIC_COMPONENT_SPEC, LOGIC_FIELD_SPECS, LOGIC_SCALAR_MAX, LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX,
};
