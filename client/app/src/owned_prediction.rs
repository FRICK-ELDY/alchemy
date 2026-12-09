//! Local prediction for owned Grab entities (x00ab / #558).
//!
//! Guarantees: Keep / Blend / Snap reconcile against host authority; `Entity.holder`
//! authority determines accept/reject when local slot holder and wire holder are known
//! (fast swings with large predicted↔authority lag stay `Keep` while host reports our slot);
//! Grab reject forces Snap; under Keep the display pose stays within `keep_threshold_m` of the
//! predicted pose; [`display_override`] is consumed by hit ([`crate::scene::SharedState::grabbable_display_poses`])
//! and draw (`model_override` when pack would otherwise ignore CPU TRS).
//! Non-guarantees: `acked_intent_seq` Snap wiring (when holder metadata is unavailable,
//! falls back to authority-distance heuristic after grace);
//! user_root loco prediction (Epoch eye path); rewriting Epoch GPU storage rows.
//!
//! Pose / nlerp / [`ReconcileMode`] / Keep–Blend thresholds are owned by
//! [`crate::pending_local_ops`] (x00e6); this module re-exports them for Grab callers.

pub use crate::pending_local_ops::ReconcileMode;

/// Grab-facing pose type — same layout/API as [`crate::pending_local_ops::PendingPose`].
pub type PredictionPose = crate::pending_local_ops::PendingPose;

/// Default keep distance (meters) — held object stays with the hand.
pub const DEFAULT_KEEP_THRESHOLD_M: f32 = crate::pending_local_ops::DEFAULT_KEEP_THRESHOLD_M;
/// Beyond this, snap instead of blend. Also the post-grace fallback accept radius.
pub const DEFAULT_BLEND_THRESHOLD_M: f32 = crate::pending_local_ops::DEFAULT_BLEND_THRESHOLD_M;
/// Blend factor toward authority when in [`ReconcileMode::Blend`].
pub const DEFAULT_BLEND_ALPHA: f32 = crate::pending_local_ops::DEFAULT_BLEND_ALPHA;
/// Optimistic Applied Frame count before unconfirmed Grab is rejected.
/// With `N`, frames `1..=N` stay accepted while waiting for host confirmation; reject is
/// eligible from frame `N+1` (`held_auth_frames <= N` → optimistic).
/// Default 6 (~200ms at 30Hz) covers local + WAN RTT for initial `Entity.holder` ack.
pub const DEFAULT_REJECT_GRACE_FRAMES: u32 = 6;

/// Reconcile local prediction with host authority.
///
/// `authority_accepted == false` (Grab reject / authority NACK) maps to
/// [`crate::pending_local_ops::ErrorSmoothing::reconcile`] with `teleport=true`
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
    crate::pending_local_ops::ErrorSmoothing {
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
    /// Distinct Applied Frame tick count while the current hold has been active.
    pub held_auth_frames: u32,
    /// Last reconciled wire `RenderFrame.tick` for the current hold (dedups same-tick
    /// multi-cell merges so grace frames are consumed at most once per net tick; #558).
    last_reconciled_tick: Option<u64>,
    /// True once an Applied Frame reported `Entity.holder == local_holder` for this hold (#558).
    held_host_confirmed: bool,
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
            held_auth_frames: 0,
            last_reconciled_tick: None,
            held_host_confirmed: false,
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
            self.held_pose = None;
            self.held_auth_frames = 0;
            self.last_reconciled_tick = None;
            self.held_host_confirmed = false;
        }
        self.held_entity = id;
    }

    /// Begin a new local hold (Desktop Grab start).
    /// Returns `false` while `grab_rejected` is set (caller must not set local held state).
    pub fn begin_held(&mut self, entity_id: u32, pose: PredictionPose) -> bool {
        if self.grab_rejected {
            return false;
        }
        self.held_entity = Some(entity_id);
        self.held_pose = Some(pose);
        self.held_auth_frames = 0;
        self.last_reconciled_tick = None;
        self.held_host_confirmed = false;
        true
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
        self.grab_rejected = true;
        self.held_entity = None;
        self.held_pose = None;
        self.held_auth_frames = 0;
        self.last_reconciled_tick = None;
        self.held_host_confirmed = false;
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
        let predicted = self.held_pose?;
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
            self.grab_rejected = true;
            self.held_entity = None;
            self.held_pose = None;
            self.held_auth_frames = 0;
            self.last_reconciled_tick = None;
            self.held_host_confirmed = false;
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
}
