//! Dev Tool — first Common Tool implementation (yellow cone prefab, live lookup, Zenoh spawn · s-701 / s-933).
//!
//! Guarantees:
//! - Re-exports Dev Tool prefab construction, live entity identification/lookup, and Zenoh spawn
//!   publishing from `prefab`.
//!
//! Non-guarantees:
//! - Equip state transitions (owned by `crate::tools::state`).

mod prefab;

#[cfg(test)]
pub use prefab::{build_dev_tool_prefab, DEV_TOOL_CONE_HEIGHT_M, DEV_TOOL_CONE_RADIUS_M};
pub use prefab::{
    compute_dev_tool_spawn_pose, find_live_legacy_dev_tool_entity, is_legacy_dev_tool_entity,
    publish_spawn_dev_tool, DEV_TOOL_COLOR_YELLOW, DEV_TOOL_EMISSIVE_YELLOW, DEV_TOOL_SLOT_NAME,
};
