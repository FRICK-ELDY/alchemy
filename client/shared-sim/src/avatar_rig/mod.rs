//! AvatarRigBuffer — local secondary-bone XPBD outside Scene Store slots (x00e8 / s-1111).
//!
//! Guarantees: continuous SoA [`AvatarRigBuffer`] for tip / sway bones; soft
//! distance XPBD via [`step`] with `dt` clamping ([`MAX_STEP_DT`]), substep
//! capping ([`MAX_STEP_SUBSTEPS`]), non-finite quarantine, and teleport/init
//! recovery via [`snap_to_anchors`]; spatial sync anchors limited to
//! Root / Head / Hands (+ few full-body extras) as [`crate::ids::LocalSlotId`] refs only;
//! secondary bones never call Scene Store `AllocateSlot` / SparseSet insert
//! ([`AvatarRigBuffer`] has no Scene Store / Arena API surface) and maintain
//! `#![forbid(unsafe_code)]`.
//! Non-guarantees: `host-server` 60Hz tick wiring or Zenoh 30Hz wire delivery;
//! GPU skinning palette generation; full-body IK UX; inter-avatar bone collision.
//!
//! # Slot vs Rig boundary (§4.3)
//!
//! | Kind | Where |
//! |:---|:---|
//! | Root / Head / LeftHand / RightHand (+ few FB) | Scene Store + Sim Arena slots |
//! | Tip / sway secondary bones (100–150 / avatar) | [`AvatarRigBuffer`] only |

#![forbid(unsafe_code)]

mod buffer;
mod xpbd_step;

#[cfg(test)]
mod tests;

pub use buffer::{
    AvatarAnchorKind, AvatarAnchorWorld, AvatarRigBuffer, AvatarSpatialAnchors, BONE_PINNED,
    MAX_EXTRA_FULLBODY_ANCHORS,
};
pub use xpbd_step::{snap_to_anchors, step, MAX_STEP_DT, MAX_STEP_SUBSTEPS};
