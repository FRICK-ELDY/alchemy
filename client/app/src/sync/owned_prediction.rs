//! Local prediction for owned Grab entities (x00ab / #558 / #565).
//!
//! Guarantees: Keep / Blend / Snap reconcile against host authority; `Entity.holder`
//! authority determines accept/reject when local slot holder and wire holder are known
//! (fast swings with large predicted↔authority lag stay `Keep` while host reports our slot);
//! `acked_intent_seq` gating prevents pre-regrab frames from confirming or prematurely Snapping
//! a fresh hold (bounded by `DEFAULT_STALE_ACK_MAX_FRAMES`); Grab reject forces Snap;
//! under Keep the display pose stays within `keep_threshold_m` of the predicted pose;
//! [`display_override`] is consumed by Grab **move-target** display
//! ([`crate::scene::SharedState::grab_move_display_pose`] / `display_pose_for` on ObjectRoot)
//! and draw (`model_override` when pack would otherwise ignore CPU TRS). s-736: MeshRenderer
//! descendants inherit ObjectRoot prediction via relative TRS in `display_pose_for_draw`;
//! hit AABBs from [`crate::scene::SharedState::grabbable_display_poses`] therefore follow too.
//! Non-guarantees: user_root loco prediction (Epoch eye path); rewriting Epoch GPU storage rows
//! (when holder metadata is unavailable, falls back to authority-distance heuristic after grace).
//!
//! Pose / nlerp / [`ReconcileMode`] / Keep–Blend thresholds are owned by
//! [`crate::sync::pending_local_ops`] (x00e6); this module re-exports them for Grab callers.

pub use crate::sync::pending_local_ops::ReconcileMode;

/// Grab-facing pose type — same layout/API as [`crate::sync::pending_local_ops::PendingPose`].
pub type PredictionPose = crate::sync::pending_local_ops::PendingPose;

/// Default keep distance (meters) — held object stays with the hand.
pub const DEFAULT_KEEP_THRESHOLD_M: f32 = crate::sync::pending_local_ops::DEFAULT_KEEP_THRESHOLD_M;
/// Beyond this, snap instead of blend. Also the post-grace fallback accept radius.
pub const DEFAULT_BLEND_THRESHOLD_M: f32 =
    crate::sync::pending_local_ops::DEFAULT_BLEND_THRESHOLD_M;
/// Blend factor toward authority when in [`ReconcileMode::Blend`].
pub const DEFAULT_BLEND_ALPHA: f32 = crate::sync::pending_local_ops::DEFAULT_BLEND_ALPHA;
/// Optimistic Applied Frame count before unconfirmed Grab is rejected.
/// With `N`, frames `1..=N` stay accepted while waiting for host confirmation; reject is
/// eligible from frame `N+1` (`held_auth_frames <= N` → optimistic).
/// Default 6 (~200ms at 30Hz) covers local + WAN RTT for initial `Entity.holder` ack.
pub const DEFAULT_REJECT_GRACE_FRAMES: u32 = 6;
/// Maximum consecutive stale-ack frames tolerated before falling through to normal holder
/// reconciliation (~1s at 30Hz; prevents permanent `Keep` if an Intent is lost · #565).
pub const DEFAULT_STALE_ACK_MAX_FRAMES: u32 = 30;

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

/// Tracks predicted pose for the locally held Grab entity only.
///
/// `user_root` is intentionally **not** overridden here (loco stays Epoch eye path)
/// to avoid replacing interpolated display with authority-seeded poses.
#[derive(Debug)]
pub struct OwnedPrediction {
    pub held_entity: Option<u32>,
    pub held_pose: Option<PredictionPose>,
    /// Optional uniform/axis scale preview while held (Desktop Shift+scroll · s-696).
    /// When set, [`crate::scene::SharedState::display_pose_for_draw`] prefers these over wire scale.
    pub held_scale: Option<[f32; 3]>,
    /// Sticky scale after Grab release until wire catches up (avoids flash to old Scale · s-696).
    released_scale: Option<(u32, [f32; 3])>,
    /// Distinct Applied Frame tick count while the current hold has been active.
    pub held_auth_frames: u32,
    /// Last reconciled wire `RenderFrame.tick` for the current hold (dedups same-tick
    /// multi-cell merges so grace frames are consumed at most once per net tick; #558).
    last_reconciled_tick: Option<u64>,
    /// True once an Applied Frame reported `Entity.holder == local_holder` for this hold (#558).
    held_host_confirmed: bool,
    /// First `InputEvent.intent_seq` published for the current hold (#565).
    /// Frames with `acked_intent_seq[local_slot] < min_seq` predate this hold and must not
    /// confirm or prematurely Snap it.
    held_grab_min_seq: Option<u64>,
    /// True once `note_grab_intent_seq` has locked in the actual published Grab `intent_seq`
    /// (allowing the provisional `last_intent_seq + 1` floor from `begin_held_with_min_seq`
    /// to be raised if a non-grab Intent was sent in between · #565).
    held_grab_seq_confirmed: bool,
    /// Consecutive stale-ack frames observed for the current hold (bounded by
    /// `DEFAULT_STALE_ACK_MAX_FRAMES` so packet loss cannot freeze `Keep` forever · #565).
    stale_ack_frames: u32,
    /// Last `frame_tick` that incremented `stale_ack_frames` (kept separate from
    /// `last_reconciled_tick` so a same-tick Cell→Room arrival still advances Room reconcile · #565).
    last_stale_ack_tick: Option<u64>,
    pub reject_grace_frames: u32,
    /// Set when reconcile Snaps due to reject; Desktop clears local `held_grab`.
    grab_rejected: bool,
    pub keep_threshold_m: f32,
    pub blend_threshold_m: f32,
    pub blend_alpha: f32,
}

impl Default for OwnedPrediction {
    fn default() -> Self {
        Self::new()
    }
}

impl OwnedPrediction {
    pub fn new() -> Self {
        Self {
            held_entity: None,
            held_pose: None,
            held_scale: None,
            released_scale: None,
            held_auth_frames: 0,
            last_reconciled_tick: None,
            held_host_confirmed: false,
            held_grab_min_seq: None,
            held_grab_seq_confirmed: false,
            stale_ack_frames: 0,
            last_stale_ack_tick: None,
            reject_grace_frames: DEFAULT_REJECT_GRACE_FRAMES,
            grab_rejected: false,
            keep_threshold_m: DEFAULT_KEEP_THRESHOLD_M,
            blend_threshold_m: DEFAULT_BLEND_THRESHOLD_M,
            blend_alpha: DEFAULT_BLEND_ALPHA,
        }
    }

    /// Clear or replace the active hold. Does **not** clear [`Self::grab_rejected`] —
    /// only [`Self::take_grab_rejected`] does. Cannot begin a new hold while rejected.
    pub fn set_held(&mut self, id: Option<u32>) {
        if id.is_some() && self.grab_rejected {
            return;
        }
        if self.held_entity != id {
            // Never auto-promote held_scale → released_scale here. Callers that Commit
            // Scale must call [`Self::stash_released_scale`] before clearing the hold.
            self.held_pose = None;
            self.held_scale = None;
            if id.is_some() {
                self.released_scale = None;
            }
            self.held_auth_frames = 0;
            self.last_reconciled_tick = None;
            self.held_host_confirmed = false;
            self.held_grab_min_seq = None;
            self.held_grab_seq_confirmed = false;
            self.stale_ack_frames = 0;
            self.last_stale_ack_tick = None;
        }
        self.held_entity = id;
    }

    /// Keep Scale preview after a confirmed Grab-release Commit (s-696).
    pub fn stash_released_scale(&mut self, entity_id: u32, scale: [f32; 3]) {
        if entity_id != 0 && scale.iter().all(|v| v.is_finite() && *v > 0.0) {
            self.released_scale = Some((entity_id, scale));
        }
    }

    /// Drop sticky post-release Scale (cancel / pending overlay now owns preview).
    pub fn clear_released_scale(&mut self) {
        self.released_scale = None;
    }

    /// Whether the host has confirmed our ownership of `entity_id` (#565).
    pub fn is_host_confirmed_for(&self, entity_id: u32) -> bool {
        self.held_entity == Some(entity_id) && self.held_host_confirmed && !self.grab_rejected
    }

    /// Clear intent-seq gating state when a fresh `IntentSession` restarts `intent_seq` at 0 (#565).
    pub fn reset_intent_seq_gate(&mut self) {
        self.held_grab_min_seq = None;
        self.held_grab_seq_confirmed = false;
        self.stale_ack_frames = 0;
        self.last_stale_ack_tick = None;
    }

    /// Begin a new local hold (Desktop Grab start).
    /// Returns `false` while `grab_rejected` is set (caller must not set local held state).
    pub fn begin_held(&mut self, entity_id: u32, pose: PredictionPose) -> bool {
        self.begin_held_with_min_seq(entity_id, pose, None)
    }

    /// Begin a new local hold with an immediate minimum `intent_seq` floor (#565).
    ///
    /// Setting `min_seq` at grab begin closes the window before the 30Hz input publisher
    /// sends the first Grab `InputEvent`, preventing stale pre-regrab frames from confirming
    /// or prematurely Snapping the new hold.
    pub fn begin_held_with_min_seq(
        &mut self,
        entity_id: u32,
        pose: PredictionPose,
        min_seq: Option<u64>,
    ) -> bool {
        if self.grab_rejected {
            return false;
        }
        self.held_entity = Some(entity_id);
        self.held_pose = Some(pose);
        self.held_scale = None;
        self.released_scale = None;
        self.held_auth_frames = 0;
        self.last_reconciled_tick = None;
        self.held_host_confirmed = false;
        self.held_grab_min_seq = min_seq.filter(|&s| s > 0);
        self.held_grab_seq_confirmed = false;
        self.stale_ack_frames = 0;
        self.last_stale_ack_tick = None;
        true
    }

    /// Local scale preview for the active hold (s-696). Cleared on begin / release / reject.
    pub fn set_held_scale(&mut self, entity_id: u32, scale: [f32; 3]) -> bool {
        if self.grab_rejected || self.held_entity != Some(entity_id) {
            return false;
        }
        if !scale.iter().all(|v| v.is_finite() && *v > 0.0) {
            return false;
        }
        self.held_scale = Some(scale);
        self.released_scale = None;
        true
    }

    /// Scale override for `entity_id` while held, or sticky post-release preview (s-696).
    pub fn held_scale_for(&self, entity_id: u32) -> Option<[f32; 3]> {
        if self.held_entity == Some(entity_id) {
            self.held_scale
        } else if let Some((id, s)) = self.released_scale {
            (id == entity_id).then_some(s)
        } else {
            None
        }
    }

    /// Scale preview owned by an ObjectRoot move target that `descendant` should inherit (s-736).
    ///
    /// Returns `(object_root_id, scale)` when `descendant` is not itself the scale owner but a
    /// held / released-sticky scale is active on another entity (callers check enclosing root).
    pub fn object_root_scale_inherit_source(&self, descendant: u32) -> Option<(u32, [f32; 3])> {
        if let Some(held) = self.held_entity {
            if held != descendant {
                return self.held_scale.map(|s| (held, s));
            }
            return None;
        }
        match self.released_scale {
            Some((root, s)) if root != descendant => Some((root, s)),
            _ => None,
        }
    }

    /// Record the first published `InputEvent.intent_seq` for the currently held entity (#565).
    /// Raises the provisional `begin_held_with_min_seq` floor if a non-grab Intent was sent first,
    /// and never lowers the floor (ignores stale pre-regrab `intent_seq`).
    pub fn note_grab_intent_seq(&mut self, entity_id: u32, intent_seq: u64) {
        if !self.grab_rejected
            && self.held_entity == Some(entity_id)
            && !self.held_grab_seq_confirmed
            && intent_seq > 0
            && self
                .held_grab_min_seq
                .is_none_or(|floor| intent_seq >= floor)
        {
            self.held_grab_min_seq = Some(intent_seq);
            self.held_grab_seq_confirmed = true;
        }
    }

    /// Clear hold state and latch `grab_rejected`.
    fn reject_hold(&mut self) {
        self.grab_rejected = true;
        self.held_entity = None;
        self.held_pose = None;
        self.held_scale = None;
        self.released_scale = None;
        self.held_auth_frames = 0;
        self.last_reconciled_tick = None;
        self.held_host_confirmed = false;
        self.held_grab_min_seq = None;
        self.held_grab_seq_confirmed = false;
        self.stale_ack_frames = 0;
        self.last_stale_ack_tick = None;
    }

    /// Update pose for the **existing** hold only. Never starts a hold and never
    /// clears `grab_rejected` (avoids resurrecting after Applied-Frame reject).
    /// Returns `true` when the pose was stored (mirrors must only push then).
    pub fn predict_held(&mut self, entity_id: u32, pose: PredictionPose) -> bool {
        if self.grab_rejected || self.held_entity != Some(entity_id) {
            return false;
        }
        self.held_pose = Some(pose);
        true
    }

    /// Missing authority entity (despawn / gap) → same as host reject.
    pub fn force_reject(&mut self) {
        if self.held_entity.is_none() && self.held_pose.is_none() {
            return;
        }
        self.reject_hold();
    }

    pub fn has_pending_reject(&self) -> bool {
        self.grab_rejected
    }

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

    pub fn take_grab_rejected(&mut self) -> bool {
        let v = self.grab_rejected;
        self.grab_rejected = false;
        v
    }

    /// Display pose for the held entity, or [`None`] (→ Epoch/wire path).
    pub fn display_override(&self, entity_id: u32) -> Option<PredictionPose> {
        if Some(entity_id) == self.held_entity {
            self.held_pose
        } else {
            None
        }
    }

    pub fn has_override(&self, entity_id: u32) -> bool {
        self.display_override(entity_id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grab_reject_snaps_to_authority() {
        let pred = PredictionPose::xyz(1.0, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
        let (out, mode) = reconcile_owned(
            pred,
            auth,
            false,
            DEFAULT_KEEP_THRESHOLD_M,
            DEFAULT_BLEND_THRESHOLD_M,
            DEFAULT_BLEND_ALPHA,
        );
        assert_eq!(mode, ReconcileMode::Snap);
        assert!((out.x - 0.0).abs() < 1e-5);
    }

    #[test]
    fn keep_holds_within_threshold_under_jitter() {
        let pred = PredictionPose::xyz(0.02, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
        let (out, mode) = reconcile_owned(
            pred,
            auth,
            true,
            DEFAULT_KEEP_THRESHOLD_M,
            DEFAULT_BLEND_THRESHOLD_M,
            DEFAULT_BLEND_ALPHA,
        );
        assert_eq!(mode, ReconcileMode::Keep);
        assert!((out.x - 0.02).abs() < 1e-5);
        assert!(out.distance_xyz(pred) <= DEFAULT_KEEP_THRESHOLD_M);
    }

    #[test]
    fn large_error_snaps_when_accepted_flag_true() {
        let pred = PredictionPose::xyz(2.0, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
        let (_, mode) = reconcile_owned(
            pred,
            auth,
            true,
            DEFAULT_KEEP_THRESHOLD_M,
            DEFAULT_BLEND_THRESHOLD_M,
            DEFAULT_BLEND_ALPHA,
        );
        assert_eq!(mode, ReconcileMode::Snap);
    }

    #[test]
    fn blend_pulls_toward_authority() {
        let pred = PredictionPose::xyz(0.2, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
        let (out, mode) = reconcile_owned(
            pred,
            auth,
            true,
            DEFAULT_KEEP_THRESHOLD_M,
            DEFAULT_BLEND_THRESHOLD_M,
            DEFAULT_BLEND_ALPHA,
        );
        assert_eq!(mode, ReconcileMode::Blend);
        assert!(out.x < pred.x && out.x > auth.x);
    }

    #[test]
    fn predict_does_not_reconcile_away_from_hand() {
        let mut owned = OwnedPrediction::new();
        owned.begin_held(42, PredictionPose::xyz(1.0, 2.0, 3.0));
        owned.predict_held(42, PredictionPose::xyz(1.0, 2.0, 3.0));
        assert_eq!(owned.display_override(42).unwrap().x, 1.0);
    }

    #[test]
    fn held_scale_preview_sets_for_active_hold_and_optional_release_stash() {
        let mut owned = OwnedPrediction::new();
        assert!(!owned.set_held_scale(42, [2.0, 2.0, 2.0]));
        assert!(owned.begin_held(42, PredictionPose::xyz(1.0, 2.0, 3.0)));
        assert!(owned.set_held_scale(42, [2.0, 2.0, 2.0]));
        assert_eq!(owned.held_scale_for(42), Some([2.0, 2.0, 2.0]));
        assert_eq!(owned.held_scale_for(99), None);
        assert!(!owned.set_held_scale(99, [3.0, 3.0, 3.0]));
        assert!(!owned.set_held_scale(42, [f32::NAN, 1.0, 1.0]));
        // Cancel / unconfirmed release: no sticky.
        owned.set_held(None);
        assert_eq!(owned.held_scale_for(42), None);
        // Confirmed Scale Commit path stashes explicitly.
        assert!(owned.begin_held(42, PredictionPose::xyz(1.0, 2.0, 3.0)));
        assert!(owned.set_held_scale(42, [2.0, 2.0, 2.0]));
        owned.stash_released_scale(42, [2.0, 2.0, 2.0]);
        owned.set_held(None);
        assert_eq!(owned.held_scale_for(42), Some([2.0, 2.0, 2.0]));
        owned.clear_released_scale();
        assert_eq!(owned.held_scale_for(42), None);
    }

    #[test]
    fn predict_held_does_not_resurrect_after_reject() {
        let mut owned = OwnedPrediction::new();
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        owned.reject_grace_frames = 0;
        let _ = owned.reconcile_held(PredictionPose::xyz(0.0, 0.0, 0.0));
        assert!(owned.has_pending_reject());
        owned.predict_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        owned.set_held(Some(42));
        assert!(owned.held_entity.is_none());
        assert!(owned.has_pending_reject());
        assert!(owned.take_grab_rejected());
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        assert_eq!(owned.held_entity, Some(42));
    }

    #[test]
    fn set_held_none_does_not_clear_reject_flag() {
        let mut owned = OwnedPrediction::new();
        owned.begin_held(7, PredictionPose::xyz(0.0, 0.0, 0.0));
        owned.force_reject();
        owned.set_held(None);
        assert!(owned.has_pending_reject());
    }

    #[test]
    fn grace_keeps_hand_prediction_when_auth_still_far() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 2;
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        let far = PredictionPose::xyz(0.0, 0.0, 0.0);
        let (out, mode) = owned.reconcile_held(far).unwrap();
        assert_eq!(mode, ReconcileMode::Keep);
        assert!((out.x - 1.0).abs() < 1e-5);
        assert!(!owned.take_grab_rejected());
        assert_eq!(owned.held_entity, Some(42));
    }

    #[test]
    fn after_grace_far_authority_is_reject() {
        let mut owned = OwnedPrediction::new();
        // grace=1 → frame 1 optimistic; frame 2 (held_auth_frames=2 > 1) may reject.
        owned.reject_grace_frames = 1;
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        let _ = owned.reconcile_held(PredictionPose::xyz(0.0, 0.0, 0.0));
        owned.predict_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        let (_, mode) = owned
            .reconcile_held(PredictionPose::xyz(0.0, 0.0, 0.0))
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
        assert!(owned.held_entity.is_none());
        assert!(owned.display_override(42).is_none());
    }

    #[test]
    fn after_grace_near_authority_keeps() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 1;
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        let _ = owned.reconcile_held(PredictionPose::xyz(1.0, 0.0, 0.0));
        owned.predict_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        let (out, mode) = owned
            .reconcile_held(PredictionPose::xyz(1.02, 0.0, 0.0))
            .unwrap();
        assert_eq!(mode, ReconcileMode::Keep);
        assert!((out.x - 1.0).abs() < 1e-5);
        assert!(!owned.take_grab_rejected());
    }

    #[test]
    fn missing_authority_force_rejects() {
        let mut owned = OwnedPrediction::new();
        assert!(owned.begin_held(9, PredictionPose::xyz(1.0, 0.0, 0.0)));
        owned.force_reject();
        assert!(owned.take_grab_rejected());
        assert!(owned.held_entity.is_none());
    }

    #[test]
    fn begin_held_fails_while_rejected() {
        let mut owned = OwnedPrediction::new();
        assert!(owned.begin_held(1, PredictionPose::xyz(0.0, 0.0, 0.0)));
        owned.force_reject();
        assert!(!owned.begin_held(2, PredictionPose::xyz(1.0, 0.0, 0.0)));
        assert!(owned.held_entity.is_none());
        assert!(owned.has_pending_reject());
    }

    #[test]
    fn heuristic_optimistic_during_grace() {
        let pred = PredictionPose::xyz(1.0, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
        assert!(grab_accepted_heuristic(
            1,
            2,
            pred,
            auth,
            DEFAULT_BLEND_THRESHOLD_M
        ));
        assert!(!grab_accepted_heuristic(
            3,
            2,
            pred,
            auth,
            DEFAULT_BLEND_THRESHOLD_M
        ));
    }

    #[test]
    fn holder_confirmed_keeps_during_fast_swing_far_from_authority() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 1;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        owned.begin_held(42, PredictionPose::xyz(3.5, 1.0, -2.0));
        // Even past grace with > 3m lag (fast mouse swing), wire holder == mine stays Keep.
        for tick in 1..=5 {
            owned.predict_held(42, PredictionPose::xyz(3.5, 1.0, -2.0));
            let (out, mode) = owned
                .reconcile_held_with_holder(
                    PredictionPose::xyz(0.0, 0.0, 0.0),
                    Some(mine),
                    Some(mine),
                    Some(tick),
                )
                .unwrap();
            assert_eq!(mode, ReconcileMode::Keep);
            assert!((out.x - 3.5).abs() < 1e-5);
            assert!(!owned.has_pending_reject());
            assert_eq!(owned.held_entity, Some(42));
        }
    }

    #[test]
    fn holder_other_player_rejects_immediately_even_during_grace() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 6;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        let other = alchemy_protocol::entity_holder_from_slot(1);
        owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
        let (out, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(1.0, 0.0, 0.0),
                Some(other),
                Some(mine),
                Some(1),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!((out.x - 1.0).abs() < 1e-5);
        assert!(owned.take_grab_rejected());
        assert!(owned.held_entity.is_none());
    }

    #[test]
    fn holder_none_after_host_confirmed_rejects_immediately() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 6;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        // Frame 1: host confirms hold.
        let (_, mode1) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(mine),
                Some(mine),
                Some(1),
            )
            .unwrap();
        assert_eq!(mode1, ReconcileMode::Keep);
        // Frame 2 (still inside grace=6): host clears holder -> immediate Snap/reject.
        owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        let (_, mode2) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(2),
            )
            .unwrap();
        assert_eq!(mode2, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
        assert!(owned.held_entity.is_none());
    }

    #[test]
    fn holder_none_before_confirm_respects_grace_then_rejects() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 2;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        // Frames 1..=2: waiting for host ack -> optimistic Keep.
        for tick in 1..=2 {
            owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
            let (_, mode) = owned
                .reconcile_held_with_holder(
                    PredictionPose::xyz(0.0, 0.0, 0.0),
                    Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                    Some(mine),
                    Some(tick),
                )
                .unwrap();
            assert_eq!(mode, ReconcileMode::Keep);
            assert!(!owned.has_pending_reject());
        }
        // Frame 3 (> grace): still NONE -> reject Snap.
        owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        let (_, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(3),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
        assert!(owned.held_entity.is_none());
    }

    #[test]
    fn holder_unavailable_falls_back_to_distance_heuristic() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 1;
        owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        // Frame 1: grace keeps even when local_holder is None.
        let (_, mode1) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::entity_holder_from_slot(0)),
                None,
                Some(1),
            )
            .unwrap();
        assert_eq!(mode1, ReconcileMode::Keep);
        // Frame 2: past grace and far -> fallback heuristic rejects.
        owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        let (_, mode2) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::entity_holder_from_slot(0)),
                None,
                Some(2),
            )
            .unwrap();
        assert_eq!(mode2, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn same_tick_multi_cell_reconcile_consumes_only_one_grace_frame() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 2;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        owned.begin_held(42, PredictionPose::xyz(0.0, 0.0, 0.0));
        // 10 cell frames on the same net tick (e.g. Moore 3x3x3 cell merge) count as 1 tick.
        for _ in 0..10 {
            let (_, mode) = owned
                .reconcile_held_with_holder(
                    PredictionPose::xyz(0.0, 0.0, 0.0),
                    Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                    Some(mine),
                    Some(100),
                )
                .unwrap();
            assert_eq!(mode, ReconcileMode::Keep);
            assert!(!owned.has_pending_reject());
        }
        assert_eq!(owned.held_auth_frames, 1);
        // Tick 101 still inside grace (count=2); tick 102 exceeds grace -> Snap.
        let (_, mode_101) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(101),
            )
            .unwrap();
        assert_eq!(mode_101, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 2);
        let (_, mode_102) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(102),
            )
            .unwrap();
        assert_eq!(mode_102, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn same_tick_multi_cell_reconcile_does_not_reapply_blend() {
        let mut owned = OwnedPrediction::new();
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        // err = 0.2m is inside (keep_threshold_m, blend_threshold_m].
        owned.begin_held(42, PredictionPose::xyz(0.2, 0.0, 0.0));
        let (first_out, first_mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(mine),
                Some(mine),
                Some(50),
            )
            .unwrap();
        assert_eq!(first_mode, ReconcileMode::Blend);
        // Same net tick arriving from another cell must Keep instead of compounding Blend.
        let (second_out, second_mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(mine),
                Some(mine),
                Some(50),
            )
            .unwrap();
        assert_eq!(second_mode, ReconcileMode::Keep);
        assert!((second_out.x - first_out.x).abs() < 1e-6);
    }

    #[test]
    fn invalid_local_holder_zero_or_oob_never_fails_open() {
        let oob_holder = alchemy_protocol::USER_ROOT_SLOTS_MAX as u32 + 1;
        assert!(!grab_accepted_by_holder(
            alchemy_protocol::ENTITY_HOLDER_NONE,
            alchemy_protocol::ENTITY_HOLDER_NONE,
            false,
            1,
            6
        ));
        assert!(!grab_accepted_by_holder(
            oob_holder, oob_holder, false, 1, 6
        ));

        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 6;
        owned.begin_held(42, PredictionPose::xyz(0.0, 0.0, 0.0));
        let (_, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(1),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn wire_holder_none_with_local_holder_falls_back_to_distance_heuristic() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 1;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        let (_, mode1) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                None,
                Some(mine),
                Some(1),
            )
            .unwrap();
        assert_eq!(mode1, ReconcileMode::Keep);
        owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        let (_, mode2) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                None,
                Some(mine),
                Some(2),
            )
            .unwrap();
        assert_eq!(mode2, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn reject_grace_frames_zero_rejects_unconfirmed_none_immediately() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 0;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        owned.begin_held(42, PredictionPose::xyz(0.0, 0.0, 0.0));
        let (_, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(1),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn regrab_ignores_stale_ack_confirm_and_stale_release_none() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 2;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        let pred = PredictionPose::xyz(3.0, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

        // Fresh re-grab after release (seq 10 was release; seq 11 is the new grab).
        assert!(owned.begin_held(42, pred));
        owned.note_grab_intent_seq(42, 11);

        // Stale frame (acked=9) still shows wire_holder == mine from the previous grab.
        // Must NOT set held_host_confirmed or advance grace.
        let (_, m1) = owned
            .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(100), Some(9))
            .unwrap();
        assert_eq!(m1, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 0);

        // Stale release frame (acked=10) shows NONE. Because acked < 11, must NOT Snap.
        let (_, m2) = owned
            .reconcile_held_with_holder_and_ack(
                auth,
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(101),
                Some(10),
            )
            .unwrap();
        assert_eq!(m2, ReconcileMode::Keep);
        assert!(!owned.has_pending_reject());
        assert_eq!(owned.held_auth_frames, 0);

        // Fresh frame (acked=11) confirms our new grab.
        let (_, m3) = owned
            .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(102), Some(11))
            .unwrap();
        assert_eq!(m3, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 1);

        // Subsequent host release (acked=12, NONE) after confirmation Snaps immediately.
        let (_, m4) = owned
            .reconcile_held_with_holder_and_ack(
                auth,
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(103),
                Some(12),
            )
            .unwrap();
        assert_eq!(m4, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn stale_ack_still_snaps_immediately_when_another_slot_holds_entity() {
        let mut owned = OwnedPrediction::new();
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        let other = alchemy_protocol::entity_holder_from_slot(1);
        assert!(owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0)));
        owned.note_grab_intent_seq(42, 11);

        let (_, mode) = owned
            .reconcile_held_with_holder_and_ack(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(other),
                Some(mine),
                Some(100),
                Some(9),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn begin_held_with_min_seq_blocks_stale_frames_before_first_input_publish() {
        let mut owned = OwnedPrediction::new();
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        let pred = PredictionPose::xyz(3.0, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

        // Immediate min_seq floor (= last_intent_seq + 1 = 11) before input thread publishes.
        assert!(owned.begin_held_with_min_seq(42, pred, Some(11)));
        // note_grab_intent_seq with 0, wrong entity, or below-floor stale seq must be ignored.
        owned.note_grab_intent_seq(42, 0);
        owned.note_grab_intent_seq(99, 20);
        owned.note_grab_intent_seq(42, 10);

        // Stale frame (acked=10, NONE) arrives before input publish -> ignored (Keep).
        let (_, m1) = owned
            .reconcile_held_with_holder_and_ack(
                auth,
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(100),
                Some(10),
            )
            .unwrap();
        assert_eq!(m1, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 0);

        // First real Grab Intent publishes at seq=12 (e.g. a non-grab Intent took seq=11),
        // raising the floor from 11 to 12; a subsequent seq=20 must not overwrite it.
        owned.note_grab_intent_seq(42, 12);
        owned.note_grab_intent_seq(42, 20);
        let (_, m1b) = owned
            .reconcile_held_with_holder_and_ack(
                auth,
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(101),
                Some(11),
            )
            .unwrap();
        assert_eq!(m1b, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 0);

        // Missing acked_intent_seq (None, e.g. fallback without Room ack) runs normal holder check.
        let (_, m2) = owned
            .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(102), None)
            .unwrap();
        assert_eq!(m2, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 1);
    }

    #[test]
    fn stale_ack_cap_falls_through_to_normal_holder_reconcile() {
        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 0;
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        let pred = PredictionPose::xyz(3.0, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

        assert!(owned.begin_held_with_min_seq(42, pred, Some(10)));
        for tick in 1..=u64::from(DEFAULT_STALE_ACK_MAX_FRAMES) {
            let (_, mode) = owned
                .reconcile_held_with_holder_and_ack(
                    auth,
                    Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                    Some(mine),
                    Some(tick),
                    Some(9),
                )
                .unwrap();
            assert_eq!(mode, ReconcileMode::Keep);
        }
        // Once the stale-ack cap is exhausted, normal holder reconcile runs and Snaps.
        let (_, mode) = owned
            .reconcile_held_with_holder_and_ack(
                auth,
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(u64::from(DEFAULT_STALE_ACK_MAX_FRAMES) + 1),
                Some(9),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Snap);
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn same_tick_cell_stale_ack_does_not_suppress_room_fresh_ack() {
        let mut owned = OwnedPrediction::new();
        let mine = alchemy_protocol::entity_holder_from_slot(0);
        let pred = PredictionPose::xyz(0.2, 0.0, 0.0);
        let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

        assert!(owned.begin_held_with_min_seq(42, pred, Some(10)));
        owned.note_grab_intent_seq(42, 10);

        // Cell frame (same tick 50) arrives with cached stale ack=9 -> Keep, does not set last_reconciled_tick.
        let (_, cell_mode) = owned
            .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(50), Some(9))
            .unwrap();
        assert_eq!(cell_mode, ReconcileMode::Keep);
        assert_eq!(owned.held_auth_frames, 0);

        // Room frame (same tick 50) arrives with fresh ack=10 -> must advance held_auth_frames & Blend.
        let (_, room_mode) = owned
            .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(50), Some(10))
            .unwrap();
        assert_eq!(room_mode, ReconcileMode::Blend);
        assert_eq!(owned.held_auth_frames, 1);
        assert!(owned.is_host_confirmed_for(42));
    }
}
