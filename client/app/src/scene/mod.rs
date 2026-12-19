//! Shared scene GPU (Coin + floor + grabbable boxes + remote user_roots).
//!
//! MoveIntent carries Grab hold fields for x0011 (host kinematic follow).
//! `CameraLook` is Desktop-local (x0012); not published on Zenoh.
//!
//! Guarantees: draw with caller-supplied view/proj; grabbable boxes from Manifest (x0027);
//! remote roots in the protocol user_root band (x0015 / x009b);
//! remounted world GLBs keyed by blake3, drawn at each Manifest mesh entry pose with the matching
//! GPU asset (multi-GLB; dynamic draw uniform pool);
//! [`SharedState::asset_status`] sticky Home overlay for auth asset failure (x0048);
//! empty shell skips floor+world mesh (MainHub; x007d);
//! [`SceneGpu::apply_world_mesh_state`] + [`SharedState::pending_world_mesh`] for Manifest remount;
//! Epoch Prev/Curr GPU interpolate before the world pass (x0090); mesh/box **display TRS** from
//! `epoch_out` (x0091; full active pack; no readback);
//! [`SharedState::begin_display_frame`] freezes α/PrevCurr/pose cache once per frame; Grab /
//! coin Y / GPU upload / FPS eye / XR floor anchor all read that snap (x002b / x0091 / x0092);
//! mesh/box/remote draws skip non-finite or runaway display TRS / scale_mul (#314).
//! Non-guarantees: draw slots beyond [`MAX_DRAW_UNIFORM_CAPACITY`]; GET failure auto-retry for the same blake3
//! within a session (sticky until Leave / re-Join); color on tape (height gradient uses display Y
//! when mirrored); healing the underlying sticky pose (skip only); Live/cinematic camera modes;
//! XR POV redefinition (Desktop F5 third-person is s-700);
//! XR swapchain ownership, system_ui layout, avatar GLB.
//! Abolished: Curr-only `EntityPose` as authority for on-screen draw/Grab/eye TRS.
//! Leave / liveliness token ownership lives here; put/undeclare is `room::leave_room` (re-exported as `crate::leave_room`).

mod gpu;
mod mesh_gpu;
mod pose_uniforms;
mod shared_state;

pub use gpu::{create_depth_view, create_wgpu_for_window, SceneGpu};
use mesh_gpu::{create_srgb_texture_bind_group, world_mesh_buffers, GpuWorldMesh};
pub(crate) use pose_uniforms::MeshRemountJob;
pub use pose_uniforms::{
    desktop_camera_position, desktop_display_eye, is_user_root_entity, AssetStatusUpdate, BoxDefs,
    CameraLook, DesktopPov, EntityPose, InventorySpawnBatch, MoveIntent, PendingWorldMeshState,
    ProceduralDrawShape, RemountedBlake3Update, Uniforms, WorldView, ACKED_INTENT_SEQ_UNSET,
    DEFAULT_EYE_Y, INITIAL_DRAW_UNIFORM_CAPACITY, LOCAL_USER_ROOT_UNSET, MAX_DRAW_UNIFORM_CAPACITY,
    MESH_DRAW_SLOTS, REMOTE_ROOT_HALF_EXTENT, ROOM_KEY_EPOCH_PROBE,
};
use pose_uniforms::{scale_mul_draw_safe, MeshVertex};
pub(crate) use shared_state::PendingPresenceSlot;
pub use shared_state::SharedState;

#[cfg(test)]
use gpu::{
    align_uniform_stride, apply_pending_local_reconcile_action, default_eye_pose,
    drain_grab_release_commits_except_in, entity_holder_for_user_root, eye_cache_hit,
    presence_outline_mode, queue_grab_release_commit_into, reconcile_held_step,
    resolve_local_acked_intent_seq, resolve_user_root_display_pose, unit_cube_mesh,
    unit_sphere_mesh, DrawUniformStaging, PendingLocalReconcileAction,
};
#[cfg(test)]
use pose_uniforms::inherit_grab_prediction_under_parent;
#[cfg(test)]
pub use pose_uniforms::BOX_HALF_EXTENT;

#[cfg(test)]
mod tests;
