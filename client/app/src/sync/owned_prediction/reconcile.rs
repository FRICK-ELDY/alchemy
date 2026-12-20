//! Host-authority Grab acceptance and Keep / Blend / Snap reconciliation.

use super::hold::{OwnedPrediction, PredictionPose, DEFAULT_STALE_ACK_MAX_FRAMES};
use super::ReconcileMode;

/// Reconcile local prediction with host authority.
///
/// `authority_accepted == false` (Grab reject / authority NACK) maps to
/// [`crate::sync::pending_local_ops::ErrorSmoothing::reconcile`] with `teleport=true`
/// (forced Snap). Grab hold path uses [`OwnedPrediction::reconcile_held_with_holder`]
/// (Keep on large lag while accepted — separate semantics).
#[cfg_attr(not(test), allow(dead_code))]
pub fn reconcile_owned(
    predicted: PredictionPose,
    authority: PredictionPose,
    authority_accepted: bool,
    keep_threshold_m: f32,
    blend_threshold_m: f32,
    blend_alpha: f32,
) -> (PredictionPose, ReconcileMode) {
    crate::sync::pending_local_ops::ErrorSmoothing {
        keep_threshold_m,
        blend_threshold_m,
        blend_alpha,
    }
    .reconcile(predicted, authority, !authority_accepted)
}

/// Whether host appears to have accepted the Grab (distance heuristic fallback).
///
/// Used only when wire `Entity.holder` or local slot holder is unavailable; normal
/// authority reconcile uses [`grab_accepted_by_holder`] (#558).
/// `auth_frames_since_grab <= grace_frames` → optimistic accept (no distance check).
pub fn grab_accepted_heuristic(
    auth_frames_since_grab: u32,
    grace_frames: u32,
    predicted: PredictionPose,
    authority: PredictionPose,
    blend_threshold_m: f32,
) -> bool {
    if auth_frames_since_grab <= grace_frames {
        return true;
    }
    predicted.distance_xyz(authority) <= blend_threshold_m
}

/// Returns true when `holder` encodes a valid player slot (`1..=USER_ROOT_SLOTS_MAX`).
fn is_valid_slot_holder(holder: u32) -> bool {
    holder != alchemy_protocol::ENTITY_HOLDER_NONE
        && alchemy_protocol::entity_holder_slot(holder)
            .is_some_and(|slot| usize::from(slot) < alchemy_protocol::USER_ROOT_SLOTS_MAX)
}

/// Authority Grab accept/reject from wire `Entity.holder` and local slot holder (#558).
///
/// - Invalid `local_holder` (`ENTITY_HOLDER_NONE` or out of slot range) → **always rejected**
///   (never fail-open against `wire_holder == ENTITY_HOLDER_NONE`).
/// - `wire_holder == local_holder` → host owns our Grab; **always accepted** regardless of
///   predicted↔authority distance (fast mouse swings stay `Keep`).
/// - `wire_holder != ENTITY_HOLDER_NONE` (another slot) → **rejected immediately** (held by other).
/// - `wire_holder == ENTITY_HOLDER_NONE` → rejected immediately once host had already confirmed
///   this hold (`host_confirmed`), else optimistic accept only during `auth_frames_since_grab <= grace_frames`.
pub fn grab_accepted_by_holder(
    wire_holder: u32,
    local_holder: u32,
    host_confirmed: bool,
    auth_frames_since_grab: u32,
    grace_frames: u32,
) -> bool {
    if !is_valid_slot_holder(local_holder) {
        return false;
    }
    if wire_holder == local_holder {
        return true;
    }
    if wire_holder != alchemy_protocol::ENTITY_HOLDER_NONE {
        return false;
    }
    !host_confirmed && auth_frames_since_grab <= grace_frames
}

impl OwnedPrediction {
    /// Authority reconcile on Applied Frame without wire holder metadata (fallback heuristic).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reconcile_held(
        &mut self,
        authority: PredictionPose,
    ) -> Option<(PredictionPose, ReconcileMode)> {
        self.reconcile_held_with_holder(authority, None, None, None)
    }

    /// Authority reconcile on Applied Frame with optional wire `Entity.holder`, local holder,
    /// and wire `frame_tick` (#558).
    ///
    /// When `frame_tick` matches the previous call for the same hold (multi-cell merge within
    /// one net tick), `held_auth_frames` is not incremented again.
    ///
    /// While host confirms or allows the Grab, large auth error **Keeps** the hand
    /// prediction (do not Snap the held object back to a distant rest pose). Snap +
    /// clear hold only when `!accepted`.
    pub fn reconcile_held_with_holder(
        &mut self,
        authority: PredictionPose,
        wire_holder: Option<u32>,
        local_holder: Option<u32>,
        frame_tick: Option<u64>,
    ) -> Option<(PredictionPose, ReconcileMode)> {
        self.reconcile_held_with_holder_and_ack(
            authority,
            wire_holder,
            local_holder,
            frame_tick,
            None,
        )
    }

    /// Authority reconcile on Applied Frame with optional wire `Entity.holder`, local holder,
    /// wire `frame_tick`, and local slot `acked_intent_seq` (#558 / #565).
    ///
    /// When `held_grab_min_seq` is set and `acked_intent_seq` is present, frames are treated as
    /// stale until `note_grab_intent_seq` confirms the published Grab Intent **and**
    /// `acked_intent_seq >= held_grab_min_seq` (bounded by `DEFAULT_STALE_ACK_MAX_FRAMES`):
    /// stale `wire_holder == local_holder` will not set `held_host_confirmed` and stale
    /// `ENTITY_HOLDER_NONE` will not consume grace or Snap (another slot holding the entity or
    /// an invalid `local_holder` still Snaps immediately).
    pub fn reconcile_held_with_holder_and_ack(
        &mut self,
        authority: PredictionPose,
        wire_holder: Option<u32>,
        local_holder: Option<u32>,
        frame_tick: Option<u64>,
        acked_intent_seq: Option<u64>,
    ) -> Option<(PredictionPose, ReconcileMode)> {
        let predicted = self.held_pose?;
        let stale_ack = match (self.held_grab_min_seq, acked_intent_seq) {
            (Some(min_seq), Some(acked)) => !self.held_grab_seq_confirmed || acked < min_seq,
            _ => false,
        };
        if stale_ack && self.stale_ack_frames < DEFAULT_STALE_ACK_MAX_FRAMES {
            // Frame predates our current hold's first Grab Intent.
            // Still Snap immediately if local_holder is invalid or another slot holds the entity.
            if let Some(mine) = local_holder {
                let other_holder = wire_holder
                    .is_some_and(|w| w != mine && w != alchemy_protocol::ENTITY_HOLDER_NONE);
                if !is_valid_slot_holder(mine) || other_holder {
                    self.reject_hold();
                    return Some((authority, ReconcileMode::Snap));
                }
            }
            let tick_advanced = match frame_tick {
                Some(t) => self.last_stale_ack_tick != Some(t),
                None => true,
            };
            if tick_advanced {
                self.stale_ack_frames = self.stale_ack_frames.saturating_add(1);
                self.last_stale_ack_tick = frame_tick;
            }
            return Some((predicted, ReconcileMode::Keep));
        }
        let tick_advanced = match frame_tick {
            Some(t) => self.last_reconciled_tick != Some(t),
            None => true,
        };
        if tick_advanced {
            self.held_auth_frames = self.held_auth_frames.saturating_add(1);
            self.last_reconciled_tick = frame_tick;
        }
        let accepted = match (local_holder, wire_holder) {
            (Some(mine), Some(wire)) => {
                let ok = grab_accepted_by_holder(
                    wire,
                    mine,
                    self.held_host_confirmed,
                    self.held_auth_frames,
                    self.reject_grace_frames,
                );
                if ok && wire == mine {
                    self.held_host_confirmed = true;
                }
                ok
            }
            _ => grab_accepted_heuristic(
                self.held_auth_frames,
                self.reject_grace_frames,
                predicted,
                authority,
                self.blend_threshold_m,
            ),
        };
        if !accepted {
            self.reject_hold();
            return Some((authority, ReconcileMode::Snap));
        }
        let err = predicted.distance_xyz(authority);
        let (out, mode) = if !tick_advanced {
            // Same net tick merged across multiple cells: do not re-apply Blend more than once per tick.
            (predicted, ReconcileMode::Keep)
        } else if err <= self.keep_threshold_m {
            (predicted, ReconcileMode::Keep)
        } else if err <= self.blend_threshold_m {
            (
                predicted.lerp_toward(authority, self.blend_alpha),
                ReconcileMode::Blend,
            )
        } else {
            // Accepted but auth still catching up — keep hand attachment.
            (predicted, ReconcileMode::Keep)
        };
        self.held_pose.replace(out);
        Some((out, mode))
    }
}
