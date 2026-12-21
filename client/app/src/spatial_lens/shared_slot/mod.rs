//! Shared room `SceneStore` Slot integration for `SpatialLens` (`SceneInspector` · s-886 / s-887).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Exports initial spawn pose computation, atomic `EditSpawnPrefab` construction/publishing
//!   (`ObjectRoot` + `Canvas` + driven `BoxCollider` + `Grabbable` + `SceneInspector`), multi-Slot
//!   lookup/pose/ref resolution, client permission gate (`can_operate_shared_inspector`), and
//!   Grab × SpatialLens hit arbitration helpers.
//!
//! Non-guarantees:
//! - Room permission system body (role management UI / dynamic role change protocol).
//! - Offline / disconnected shared synchronization (falls back to local `SpatialLensState`).

mod permission;
mod prefab;
mod sync;

pub use permission::{can_edit_scene_in_room, can_operate_shared_inspector};
#[cfg(test)]
pub use prefab::{build_shared_scene_inspector_prefab, SCENE_INSPECTOR_SLOT_NAME};
pub use prefab::{compute_spawn_pose_in_front_of_ray, spawn_shared_scene_inspector};
pub use sync::{
    can_spawn_shared_inspector, inspector_allows_grab_hit_multi, inspector_suppresses_grab,
    list_live_scene_inspector_slots, read_scene_inspector_refs, resolve_scene_inspector_cid,
    resolve_scene_inspector_slot_pose, ResolvedInspectorSlotPose, MAX_SHARED_INSPECTOR_SLOTS,
};
#[cfg(test)]
pub use sync::{find_live_scene_inspector_slot, inspector_allows_grab_hit};

#[cfg(test)]
mod tests;
