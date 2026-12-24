//! World-authored room scene: JSON DTOs, fetch, append, delete, and Save (x0027 / x006d / x007b / x0082 / x0098).
//!
//! Guarantees: host Room Token Bearer + `cnf.spk` PoP on every request (x0081); scene entries
//! TRS-normalized on parse; shared-scene install is **revision-monotonic** (strictly newer only;
//! x007b spawn/despawn race) and is owned by the **physics apply** path; append/delete send
//! `expected_revision` (seeded from shared) and retry on `scene_revision_conflict` only (x0082)
//! **without** writing shared on success or conflict refetch (so apply's strictly-newer gate
//! still runs XPBD/sim insert + `force_reseal`). GET scene carries `owner_sub` (x0098); install
//! **preserves** a prior `owner_sub` when an append/delete response omits it.
//! Non-guarantees: scene persistence, Manifest sealing; infinite CAS retries.
//!
//! ## Submodules
//!
//! - `fetch`: `RoomScene` / component records, GET scene fetch, monotonic shared install, and CAS helpers
//! - `overlay`: session overlay append (`POST …/overlay/entries`) and delete (`DELETE …/overlay/entries/:id`)
//! - `save`: packed-CAS Save (`POST …/scene/save`) and typed Save error / patch payloads

mod fetch;
mod overlay;
mod save;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use fetch::{append_local_scene_entry, remove_local_scene_entry};
pub use fetch::{
    fetch_room_scene, install_shared_scene_if_newer, RoomScene, SceneComponentPropRecord,
    SceneComponentRecord, SceneEntryMeta,
};
pub use overlay::{append_room_scene_entry, delete_room_scene_entry};
pub use save::{
    save_overlay_to_canonical, SceneAssetTicketPatch, SceneCreatedNodePatch, SceneDuplicatePatch,
    SceneFieldPatch, SceneParentPatch, SceneSaveError, SceneSavePatches, SceneSpawnPatch,
};
