//! Client-local avatar secondary-bone XPBD pool and render export (s-1111).
//!
//! Guarantees:
//! - Manages per-avatar local [`alchemy_shared_sim::avatar_rig::AvatarRigBuffer`] instances
//!   outside `SceneStore` / `SimArena` slots and Zenoh 30Hz wire bandwidth.
//! - Enforces hard active-avatar ([`MAX_ACTIVE_AVATAR_RIGS`]) and total-bone
//!   ([`MAX_TOTAL_AVATAR_RIG_BONES`]) caps fail-closed without panics or OOM.
//! - Quarantines non-finite / out-of-range anchor coordinates by preserving the last valid pose.
//! - Resets secondary chains via [`alchemy_shared_sim::avatar_rig::snap_to_anchors`] on
//!   teleport distance spikes beyond [`DEFAULT_AVATAR_TELEPORT_THRESHOLD_M`].
//! - Releases buffers immediately when avatars leave or on room teardown / endpoint switches.
//! - Exports bone segments into caller-owned reusable scratch buffers with zero steady-frame
//!   allocation growth.
//!
//! Non-guarantees:
//! - `host-server` 60Hz tick execution or Zenoh 30Hz secondary-bone synchronization.
//! - Full VRM/glTF GPU skinning bone palette upload or full-body IK UX.
//! - Inter-avatar secondary-bone collision or cloth self-collision.

#![forbid(unsafe_code)]

mod anchors;
mod pool;
mod render_export;

#[cfg(test)]
mod tests;

pub use anchors::{
    derive_local_desktop_avatar_anchors, derive_local_xr_avatar_anchors,
    derive_remote_avatar_anchors, LocalXrAvatarAnchors,
};
#[cfg(test)]
pub use anchors::{AvatarAnchorInput, DEFAULT_AVATAR_RIG_BONE_COUNT};
pub use pool::AvatarRigPool;
#[cfg(test)]
pub use pool::AvatarRigStepOutcome;
pub use render_export::{
    bone_segment_model_matrix, collect_bone_segments, AvatarBoneSegment,
    LOCAL_AVATAR_NEAR_CLIP_DIST_M,
};
