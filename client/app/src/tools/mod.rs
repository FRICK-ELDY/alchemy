//! Common Tools core foundation, Dev Tool, and Flux Tool implementations (s-933 / s-936 / s-1058).
//!
//! Guarantees:
//! - Defines device-agnostic Common Tools catalog types ([`CommonToolKind`], `CommonToolSpec`)
//!   and unified entity identification APIs (`identify_common_tool_entity`,
//!   `resolve_grabbed_common_tool`, `find_live_common_tool_entity`) shared by Desktop and XR.
//! - Identifies live tool entities marker-first via [`alchemy_shared_sim::ComponentKind::DevTool`]
//!   and [`alchemy_shared_sim::ComponentKind::FluxTool`] while preserving fail-closed backward
//!   compatibility with legacy markerless `DevTool` prefabs.
//! - Maintains a device-agnostic equip state machine ([`ToolEquipState`]) and XR per-hand
//!   container ([`PerHandToolEquipState`]) with explicit idempotent `equip` / `equip_grabbed` /
//!   `unequip` / `reset`, automatic tool-specific state cleanup, `spawn_pending` timeout recovery,
//!   `SceneStore` synchronization, and self-hit exclusion (`IgnoredSelf`).
//! - Houses the Dev Tool yellow-cone prefab and Flux Tool cyan-cone prefab (`ConeMesh` +
//!   `ConeCollider` + `Material` + `MeshRenderer` + `ObjectRoot` + `Grabbable` + marker) and
//!   Zenoh `EditSpawnPrefab` publishers without adding protocol wire types.
//!
//! Non-guarantees:
//! - Additional Common Tools beyond `DevTool` and `FluxTool` (Shape / Material / Color).
//! - Tool Shelf, MultiTool, `ToolSimulator`, or laser pull-to-equip gestures.

#![forbid(unsafe_code)]

mod dev_tool;
mod flux_tool;
mod hands;
mod spec;
mod state;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use dev_tool::{
    build_dev_tool_prefab, DEV_TOOL_COLOR_YELLOW, DEV_TOOL_CONE_HEIGHT_M, DEV_TOOL_CONE_RADIUS_M,
    DEV_TOOL_EMISSIVE_YELLOW, DEV_TOOL_SLOT_NAME,
};
pub use dev_tool::{compute_dev_tool_spawn_pose, publish_spawn_dev_tool};
#[cfg(test)]
pub use flux_tool::resolve_formula_root_for_entity;
#[cfg(test)]
pub use flux_tool::{build_flux_tool_prefab, FLUX_TOOL_SLOT_NAME};
pub use flux_tool::{
    compute_flux_tool_spawn_pose, is_live_deletable_flux_node, publish_spawn_flux_tool,
    resolve_flux_pack_target, resolve_flux_root_for_entity,
};
pub use hands::PerHandToolEquipState;
#[cfg(test)]
pub use spec::{find_live_common_tool_entity, identify_common_tool_entity, CommonToolSpec};
pub use spec::{resolve_grabbed_common_tool, CommonToolContextAction, CommonToolKind};
#[cfg(test)]
pub use state::TOOL_SPAWN_PENDING_TIMEOUT;
pub use state::{DevToolTipSelectResult, FluxToolSelectResult, ToolEquipOutcome, ToolEquipState};
