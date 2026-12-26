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
//! [`SceneGpu::apply_world_mesh_state`] + [`SharedState::pending_world_mesh`] for Manifest remount
//! (s-1094 ArcSwap readers);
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

pub mod avatar_expression;
pub mod avatar_rig;
mod gpu;
mod mesh_gpu;
mod pose_uniforms;
mod shared_state;

pub use gpu::{create_depth_view, create_wgpu_for_window, SceneGpu};
use mesh_gpu::{create_srgb_texture_bind_group, upload_gpu_world_mesh, GpuWorldMesh};
use pose_uniforms::scale_mul_draw_safe;
#[cfg(test)]
pub use pose_uniforms::GrabHitObb;
pub(crate) use pose_uniforms::MeshRemountJob;
pub(crate) use pose_uniforms::MeshVertex;
pub use pose_uniforms::{
    desktop_camera_position, desktop_display_eye, is_user_root_entity, AssetStatusUpdate, BoxDefs,
    CameraLook, DesktopPov, EntityPose, InventorySpawnBatch, MoveIntent, PendingWorldMeshState,
    ProceduralDrawShape, RemountedBlake3Update, Uniforms, VisualOverrideEntry, WorldView,
    ACKED_INTENT_SEQ_UNSET, DEFAULT_EYE_Y, INITIAL_DRAW_UNIFORM_CAPACITY, LOCAL_USER_ROOT_UNSET,
    MAX_DRAW_UNIFORM_CAPACITY, MESH_DRAW_SLOTS, REMOTE_ROOT_HALF_EXTENT, ROOM_KEY_EPOCH_PROBE,
};
pub use shared_state::{
    PendingTextureState, PreConnectProbeOutcome, PublishedArc, SharedState, TextureFetchJob,
    VolatileOverrideTable, WorldTable,
};

#[cfg(test)]
use gpu::{
    align_uniform_stride, presence_outline_mode, unit_cube_mesh, unit_sphere_mesh,
    DrawUniformStaging,
};
#[cfg(all(test, feature = "headless-gpu-tests"))]
pub(crate) use gpu::{create_toon_pipelines, skinned, toon_pipeline_variant_index, ToonPipelines};
#[cfg(test)]
use pose_uniforms::inherit_grab_prediction_under_parent;
#[cfg(test)]
pub use pose_uniforms::BOX_HALF_EXTENT;
#[cfg(test)]
mod cone_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod toon_alpha_outline_tests;
#[cfg(test)]
mod toon_texture_tests;
