//! Shared room `SceneStore` Slot integration for `SpatialLens` (`SceneInspector` · s-886).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Exports initial spawn pose computation, atomic `EditSpawnPrefab` construction/publishing
//!   (`ObjectRoot` + `Canvas` + driven `BoxCollider` + `Grabbable` + `SceneInspector`), live Slot
//!   lookup/pose resolution, and Grab × SpatialLens hit arbitration helpers.
//!
//! Non-guarantees:
//! - Multi-inspector concurrent editing arbitration or room permission gates (see s-887).
//! - Offline / disconnected shared synchronization (falls back to local `SpatialLensState`).

mod prefab;
mod sync;

#[cfg(test)]
pub use prefab::{build_shared_scene_inspector_prefab, SCENE_INSPECTOR_SLOT_NAME};
pub use prefab::{compute_spawn_pose_in_front_of_ray, spawn_shared_scene_inspector};
pub use sync::{
    can_spawn_shared_inspector, find_live_scene_inspector_slot, inspector_allows_grab_hit,
    inspector_suppresses_grab, resolve_scene_inspector_slot_pose, ResolvedInspectorSlotPose,
};

#[cfg(test)]
mod tests;
