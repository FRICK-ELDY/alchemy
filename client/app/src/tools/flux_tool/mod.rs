//! Flux Tool — ProtoFlux-style Node Tool implementation (cyan cone prefab, FormulaRoot resolution, Zenoh spawn · s-1058).
//!
//! Guarantees:
//! - Re-exports Flux Tool prefab construction, FormulaRoot resolution helpers, and Zenoh spawn
//!   publishing from `prefab`.
//!
//! Non-guarantees:
//! - Equip state transitions (owned by `crate::tools::state`).

mod prefab;

#[cfg(test)]
pub use prefab::{build_flux_tool_prefab, resolve_formula_root_for_entity};
pub use prefab::{
    compute_flux_tool_spawn_pose, is_live_deletable_flux_node, publish_spawn_flux_tool,
    resolve_flux_pack_target, resolve_flux_root_for_entity, FLUX_TOOL_COLOR_CYAN,
    FLUX_TOOL_EMISSIVE_CYAN, FLUX_TOOL_SLOT_NAME,
};
