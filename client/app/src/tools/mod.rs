//! Common Tools core foundation and Dev Tool implementation (s-933 · migrates s-701 / s-720).
//!
//! Guarantees:
//! - Defines device-agnostic Common Tools catalog types ([`CommonToolKind`], `CommonToolSpec`)
//!   and entity identification APIs (`identify_common_tool_entity`,
//!   `find_live_common_tool_entity`).
//! - Maintains a device-agnostic equip state machine ([`ToolEquipState`]) with explicit idempotent
//!   `equip(kind)` / `unequip()`, automatic tool-specific state cleanup on unequip/switch,
//!   `spawn_pending` timeout recovery, `SceneStore` synchronization, and Dev Tool self-hit
//!   exclusion (`IgnoredSelf`).
//! - Houses the Dev Tool yellow-cone prefab (`ConeMesh` + `ConeCollider` + `Material` +
//!   `MeshRenderer` + `ObjectRoot` + `Grabbable`) and Zenoh `EditSpawnPrefab` publisher without
//!   adding protocol wire types.
//!
//! Non-guarantees:
//! - Additional Common Tools beyond `DevTool` (Shape / Material / Color / ProtoFlux).
//! - Surface-specific hotkeys (s-934), Context Radial Equip/Unequip & Gizmo switching (s-935),
//!   or XR per-hand wiring (s-936).

#![forbid(unsafe_code)]

mod dev_tool;
mod spec;
mod state;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use dev_tool::{
    build_dev_tool_prefab, find_live_dev_tool_entity, DEV_TOOL_COLOR_YELLOW,
    DEV_TOOL_CONE_HEIGHT_M, DEV_TOOL_CONE_RADIUS_M, DEV_TOOL_EMISSIVE_YELLOW, DEV_TOOL_SLOT_NAME,
};
pub use dev_tool::{compute_dev_tool_spawn_pose, publish_spawn_dev_tool};
pub use spec::CommonToolKind;
#[cfg(test)]
pub use spec::{find_live_common_tool_entity, identify_common_tool_entity, CommonToolSpec};
#[cfg(test)]
pub use state::TOOL_SPAWN_PENDING_TIMEOUT;
pub use state::{DevToolTipSelectResult, ToolEquipOutcome, ToolEquipState};
