//! Dev Tool tooltip MVP — yellow cone prefab (`ConeMesh` + `ConeCollider`), equip state machine,
//! tip-hit selection, and Open Inspector targeting (s-701).
//!
//! Guarantees:
//! - Builds an atomic `EditSpawnPrefab` for a grabbable yellow cone Dev Tool using s-926
//!   `ConeMesh` + `ConeCollider` + `Material` + `MeshRenderer` + `ObjectRoot` + `Grabbable`
//!   (no custom shader, no new protocol wire types, fail-closed on non-finite pose).
//! - Maintains a device-agnostic equip / tip-selection state machine (`DevToolState`) that
//!   excludes the Dev Tool entity itself from tip selection, falls back to Root (`None`) when
//!   nothing is selected or when the selected entity despawns, and targets existing Spatial Lens
//!   Open Inspector.
//!
//! Non-guarantees:
//! - Full Resonite Dev Tool command set (Create New wizard / Destroy Selected / Gizmo
//!   Options / Origin Sniping / ProtoFlux are out of scope; root Empty create handoff is s-720).
//! - Full Desktop/XR parity in the same slice (Desktop path is wired end-to-end; shared state
//!   machine and prefab builder are device-agnostic for future XR wiring).

#![forbid(unsafe_code)]

mod prefab;
mod state;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use prefab::{
    build_dev_tool_prefab, find_live_dev_tool_entity, DEV_TOOL_COLOR_YELLOW,
    DEV_TOOL_CONE_HEIGHT_M, DEV_TOOL_CONE_RADIUS_M, DEV_TOOL_SLOT_NAME,
};
pub use prefab::{compute_dev_tool_spawn_pose, publish_spawn_dev_tool};
#[cfg(test)]
pub use state::DEV_TOOL_SPAWN_PENDING_TIMEOUT;
pub use state::{DevToolState, DevToolTipSelectResult, DevToolToggleOutcome};
