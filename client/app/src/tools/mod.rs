//! Common Tools core foundation and Dev Tool implementation (s-933 / s-936 · migrates s-701 / s-720).
//!
//! Guarantees:
//! - Defines device-agnostic Common Tools catalog types ([`CommonToolKind`], `CommonToolSpec`)
//!   and unified entity identification APIs (`identify_common_tool_entity`,
//!   `resolve_grabbed_common_tool`, `find_live_common_tool_entity`) shared by Desktop and XR.
//! - Identifies live tool entities marker-first via [`alchemy_shared_sim::ComponentKind::DevTool`]
//!   while preserving fail-closed backward compatibility with legacy markerless `DevTool` prefabs.
//! - Maintains a device-agnostic equip state machine ([`ToolEquipState`]) and XR per-hand
//!   container ([`PerHandToolEquipState`]) with explicit idempotent `equip` / `equip_grabbed` /
//!   `unequip` / `reset`, automatic tool-specific state cleanup, `spawn_pending` timeout recovery,
//!   `SceneStore` synchronization, and Dev Tool self-hit exclusion (`IgnoredSelf`).
//! - Houses the Dev Tool yellow-cone prefab (`ConeMesh` + `ConeCollider` + `Material` +
//!   `MeshRenderer` + `ObjectRoot` + `Grabbable` + `DevTool` marker) and Zenoh `EditSpawnPrefab`
//!   publisher without adding protocol wire types.
//!
//! Non-guarantees:
//! - Additional Common Tools beyond `DevTool` (Shape / Material / Color / ProtoFlux).
//! - Tool Shelf, MultiTool, `ToolSimulator`, or laser pull-to-equip gestures.

#![forbid(unsafe_code)]

mod dev_tool;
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
pub use hands::PerHandToolEquipState;
#[cfg(test)]
pub use spec::{find_live_common_tool_entity, identify_common_tool_entity, CommonToolSpec};
pub use spec::{resolve_grabbed_common_tool, CommonToolContextAction, CommonToolKind};
#[cfg(test)]
pub use state::TOOL_SPAWN_PENDING_TIMEOUT;
pub use state::{DevToolTipSelectResult, ToolEquipOutcome, ToolEquipState};
