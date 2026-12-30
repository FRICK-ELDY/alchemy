//! Hold lifecycle, local scale preview, and intent-seq gating state for [`OwnedPrediction`].

/// Grab-facing pose type — same layout/API as [`crate::sync::pending_local_ops::PendingPose`].
pub type PredictionPose = crate::sync::pending_local_ops::PendingPose;

/// Default keep distance (meters) — held object stays with the hand.
pub const DEFAULT_KEEP_THRESHOLD_M: f32 = crate::sync::pending_local_ops::DEFAULT_KEEP_THRESHOLD_M;
/// Beyond this, snap instead of blend. Also the post-grace fallback accept radius.
pub const DEFAULT_BLEND_THRESHOLD_M: f32 =
    crate::sync::pending_local_ops::DEFAULT_BLEND_THRESHOLD_M;
/// Blend factor toward authority when in [`super::ReconcileMode::Blend`].
pub const DEFAULT_BLEND_ALPHA: f32 = crate::sync::pending_local_ops::DEFAULT_BLEND_ALPHA;
/// Optimistic Applied Frame count before unconfirmed Grab is rejected.
/// With `N`, frames `1..=N` stay accepted while waiting for host confirmation; reject is
/// eligible from frame `N+1` (`held_auth_frames <= N` → optimistic).
/// Default 6 (~200ms at 30Hz) covers local + WAN RTT for initial `Entity.holder` ack.
pub const DEFAULT_REJECT_GRACE_FRAMES: u32 = 6;
/// Maximum consecutive stale-ack frames tolerated before falling through to normal holder
/// reconciliation (~1s at 30Hz; prevents permanent `Keep` if an Intent is lost · #565).
pub const DEFAULT_STALE_ACK_MAX_FRAMES: u32 = 30;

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
    pub(super) last_reconciled_tick: Option<u64>,
    /// True once an Applied Frame reported `Entity.holder == local_holder` for this hold (#558).
    pub(super) held_host_confirmed: bool,
    /// First `InputEvent.intent_seq` published for the current hold (#565).
    /// Frames with `acked_intent_seq[local_slot] < min_seq` predate this hold and must not
    /// confirm or prematurely Snap it.
    pub(super) held_grab_min_seq: Option<u64>,
    /// True once `note_grab_intent_seq` has locked in the actual published Grab `intent_seq`
    /// (allowing the provisional `last_intent_seq + 1` floor from `begin_held_with_min_seq`
    /// to be raised if a non-grab Intent was sent in between · #565).
    pub(super) held_grab_seq_confirmed: bool,
    /// Consecutive stale-ack frames observed for the current hold (bounded by
    /// `DEFAULT_STALE_ACK_MAX_FRAMES` so packet loss cannot freeze `Keep` forever · #565).
    pub(super) stale_ack_frames: u32,
    /// Last `frame_tick` that incremented `stale_ack_frames` (kept separate from
    /// `last_reconciled_tick` so a same-tick Cell→Room arrival still advances Room reconcile · #565).
    pub(super) last_stale_ack_tick: Option<u64>,
    /// Last applied `…/grab_correct/{slot}` tick (s-1205 stale drop).
    pub last_grab_correct_tick: Option<u64>,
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
            last_grab_correct_tick: None,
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

    /// True when a grab-correct ack may affect the current hold (#565 / s-1205).
    #[must_use]
    pub fn grab_correct_ack_allows(&self, acked_intent_seq: u64) -> bool {
        match self.held_grab_min_seq {
            Some(min_seq) => self.held_grab_seq_confirmed && acked_intent_seq >= min_seq,
            None => true,
        }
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
        self.last_grab_correct_tick = None;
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
        // Drop the previous hold's grab_correct watermark so a same-tick re-grab
        // cannot reuse that sample; stale acks are still gated by `held_grab_min_seq`.
        self.last_grab_correct_tick = None;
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
    pub(super) fn reject_hold(&mut self) {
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
