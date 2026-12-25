//! AvatarRigBuffer — local secondary-bone XPBD outside Scene Store slots (x00e8 / s-1111).
//!
//! Guarantees: continuous SoA [`AvatarRigBuffer`] for tip / sway bones; soft
//! distance XPBD via [`step`] with `dt` clamping ([`MAX_STEP_DT`]), substep
//! capping ([`MAX_STEP_SUBSTEPS`]), non-finite quarantine, and teleport/init
//! recovery via [`snap_to_anchors`]; per-bone [`SecondaryBoneDynamics`] (rest-pose pull
//! `stiffness`, drag, gravity power, gravity direction) with fail-closed validation, pin-motion
//! compensation ([`PIN_MOTION_COMPENSATION`]) and a hard stretch cap
//! ([`MAX_SECONDARY_STRETCH_RATIO`] × rest length); spatial sync anchors limited to
//! Root / Head / Hands (+ few full-body extras) as [`crate::ids::LocalSlotId`] refs only;
//! secondary bones never call Scene Store `AllocateSlot` / SparseSet insert
//! ([`AvatarRigBuffer`] has no Scene Store / Arena API surface) and maintain
//! `#![forbid(unsafe_code)]`.
//! Non-guarantees: `host-server` 60Hz tick wiring or Zenoh 30Hz wire delivery;
//! GPU skinning palette generation; full-body IK UX; inter-avatar or self bone collision;
//! rest-pose pull that follows the anchor's rotation (the rest direction is fixed in world space).
//!
//! # Slot vs Rig boundary (§4.3)
//!
//! | Kind | Where |
//! |:---|:---|
//! | Root / Head / LeftHand / RightHand (+ few FB) | Scene Store + Sim Arena slots |
//! | Tip / sway secondary bones (100–150 / avatar) | [`AvatarRigBuffer`] only |

#![forbid(unsafe_code)]

mod buffer;
mod dynamics;
mod xpbd_step;

#[cfg(test)]
mod dynamics_tests;
#[cfg(test)]
mod tests;

pub use buffer::{
    AvatarAnchorKind, AvatarAnchorWorld, AvatarRigBuffer, AvatarSpatialAnchors, BONE_PINNED,
    MAX_EXTRA_FULLBODY_ANCHORS,
};
pub use dynamics::{SecondaryBoneDynamics, DRAG_REFERENCE_HZ, REST_POSE_STIFFNESS_N_PER_M};
pub use xpbd_step::{
    snap_to_anchors, step, MAX_SECONDARY_STRETCH_RATIO, MAX_STEP_DT, MAX_STEP_SUBSTEPS,
    PIN_MOTION_COMPENSATION,
};
