//! Scene pose, camera look, GPU uniform layout, AEAD refresh state, and world-view contracts.
//!
//! Guarantees: deterministic `EntityPose` / `CameraLook` / `Uniforms` transforms, draw-safety
//! clamps (`DRAW_SAFE_MAX_ABS_*`), and pure RoomKey AEAD grace/commit transitions.
//! Non-guarantees: wgpu device/pipeline ownership (see `gpu` / `mesh_gpu`) or Zenoh session I/O.

mod aead;
mod pose;
mod uniforms;
mod world_state;

pub(crate) use aead::{
    clear_pending_unless_newer, commit_pending_into_live, refresh_aead_action,
    take_pending_if_grace_expired, RefreshAeadAction,
};
pub use aead::{PendingRoomAead, RoomAeadOpenView, PENDING_ROOM_AEAD_GRACE, ROOM_KEY_EPOCH_PROBE};
pub(crate) use pose::reset_camera_look;
pub use pose::{
    desktop_camera_position, desktop_display_eye, is_user_root_entity, CameraLook, DesktopPov,
    EntityPose, MoveIntent, ACKED_INTENT_SEQ_UNSET, DEFAULT_EYE_Y, INITIAL_DRAW_UNIFORM_CAPACITY,
    LOCAL_USER_ROOT_UNSET, MAX_DRAW_UNIFORM_CAPACITY, MESH_DRAW_SLOTS, REMOTE_ROOT_HALF_EXTENT,
};
pub(super) use pose::{
    inherit_grab_prediction_under_parent, scale_mul_draw_safe, DRAW_SAFE_MAX_ABS_POS,
};
#[cfg(test)]
pub use pose::{BOX_HALF_EXTENT, DESKTOP_THIRD_PERSON_BACK, DESKTOP_THIRD_PERSON_UP};
#[cfg(test)]
pub(super) use uniforms::srgb_rgba_to_linear;
pub(crate) use uniforms::MeshVertex;
pub use uniforms::Uniforms;
pub(crate) use world_state::MeshRemountJob;
pub use world_state::{
    AssetStatusUpdate, BoxDefs, GrabHitObb, InventorySpawnBatch, PendingWorldMeshState,
    ProceduralDrawShape, RemountedBlake3Update, VisualOverrideEntry, VolatileVisualOverrides,
    WorldView,
};
