//! Local prediction for owned Grab entities (x00ab / #558 / #565).
//!
//! Guarantees: Keep / Blend / Snap reconcile against host authority; `Entity.holder`
//! authority determines accept/reject when local slot holder and wire holder are known
//! (fast swings with large predicted↔authority lag stay `Keep` while host reports our slot);
//! `acked_intent_seq` gating prevents pre-regrab frames from confirming or prematurely Snapping
//! a fresh hold (bounded by `DEFAULT_STALE_ACK_MAX_FRAMES`); Grab reject forces Snap;
//! under Keep the display pose stays within `keep_threshold_m` of the predicted pose;
//! [`OwnedPrediction::display_override`] is consumed by Grab **move-target** display
//! ([`crate::scene::SharedState::grab_move_display_pose`] / `display_pose_for` on ObjectRoot)
//! and draw (`model_override` when pack would otherwise ignore CPU TRS). s-736: MeshRenderer
//! descendants inherit ObjectRoot prediction via relative TRS in `display_pose_for_draw`;
//! hit AABBs from [`crate::scene::SharedState::grabbable_display_poses`] therefore follow too.
//! Non-guarantees: user_root loco prediction (Epoch eye path); rewriting Epoch GPU storage rows
//! (when holder metadata is unavailable, falls back to authority-distance heuristic after grace).
//!
//! Pose / nlerp / [`ReconcileMode`] / Keep–Blend thresholds are owned by
//! [`crate::sync::pending_local_ops`] (x00e6); this module re-exports them for Grab callers.

mod hold;
mod reconcile;
#[cfg(test)]
mod tests;

pub use crate::sync::pending_local_ops::ReconcileMode;
pub use hold::{OwnedPrediction, PredictionPose};
