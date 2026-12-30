//! Local Grab prediction lifecycle, release commits, intent-seq acks, and authority reconciliation.
//!
//! Guarantees: lock-order isolation (`owned_prediction` never nested with `world`), Release/Acquire
//! `has_held_grab` fast-path hint, and synchronized `pending_local` mirror on hold/clear/reconcile.
//! Non-guarantees: display-frame pose interpolation (`display_frame`) or Zenoh intent publishing.

use std::sync::atomic::Ordering;

use super::reconcile::{
    apply_pending_local_reconcile_action, drain_grab_release_commits_except_in,
    entity_holder_for_user_root, queue_grab_release_commit_into, reconcile_held_step,
    resolve_local_acked_intent_seq, PendingLocalReconcileAction,
};

use super::state::SharedState;

impl SharedState {
    /// Begin local Grab hold in the prediction tracker (Desktop Grab start).
    /// `false` if pending reject — Desktop must not set `held_grab` / Intent GRAB.
    ///
    /// x00f1: also mirrors into [`Self::pending_local`] (Published 非汚染の一般器).
    pub fn begin_held_grab(
        &self,
        entity_id: u32,
        pose: crate::sync::owned_prediction::PredictionPose,
    ) -> bool {
        let Ok(mut owned) = self.owned_prediction.lock() else {
            return false;
        };
        let min_seq = self
            .last_intent_seq
            .load(Ordering::Acquire)
            .saturating_add(1);
        if !owned.begin_held_with_min_seq(entity_id, pose, Some(min_seq)) {
            return false;
        }
        self.has_held_grab.store(true, Ordering::Release);
        drop(owned);
        self.pending_local.push_pose(entity_id, pose);
        true
    }

    /// Atomically read host-confirm for `entity_id` and clear the hold (#565).
    /// Avoids double-locking `owned_prediction` and closes any TOCTOU window with Applied Frame reject.
    pub fn take_held_grab_host_confirmed(&self, entity_id: u32) -> bool {
        let (confirmed, cleared_id) = self
            .owned_prediction
            .lock()
            .ok()
            .map(|mut owned| {
                let confirmed = owned.is_host_confirmed_for(entity_id);
                let id = owned.held_entity;
                owned.set_held(None);
                self.has_held_grab.store(false, Ordering::Release);
                (confirmed, id)
            })
            .unwrap_or((false, None));
        if let Some(id) = cleared_id {
            self.pending_local.clear(id);
        }
        confirmed
    }

    /// Drop prediction hold immediately (button release / dash). Keeps pending reject latch.
    pub fn clear_held_grab_prediction(&self) {
        let cleared_id = self.owned_prediction.lock().ok().and_then(|mut owned| {
            let id = owned.held_entity;
            owned.clear_released_scale();
            owned.set_held(None);
            self.has_held_grab.store(false, Ordering::Release);
            id
        });
        if let Some(id) = cleared_id {
            self.pending_local.clear(id);
        }
    }

    /// Push local Grab prediction only (every input tick). Does **not** reconcile —
    /// authority Snap/Keep runs on Applied Frame via [`Self::reconcile_held_on_authority`].
    ///
    /// Lock order: `owned_prediction` only (never acquire `world` under this lock).
    /// While `grab_rejected` is pending, updates are ignored (no hold resurrection).
    /// x00f1: mirrors pose into [`Self::pending_local`].
    pub fn predict_held_grab(
        &self,
        held_entity: Option<u32>,
        predicted_held: Option<crate::sync::owned_prediction::PredictionPose>,
    ) {
        let Ok(mut owned) = self.owned_prediction.lock() else {
            return;
        };
        if owned.has_pending_reject() {
            return;
        }
        match (held_entity, predicted_held) {
            (Some(id), Some(pose)) => {
                // Only mirror when owned actually accepted the pose (x00f1 review).
                if owned.predict_held(id, pose) {
                    drop(owned);
                    self.pending_local.push_pose(id, pose);
                }
            }
            (None, _) => {
                let prev = owned.held_entity;
                owned.set_held(None);
                self.has_held_grab.store(false, Ordering::Release);
                drop(owned);
                if let Some(id) = prev {
                    self.pending_local.clear(id);
                }
            }
            (Some(_), None) => {}
        }
    }

    /// Lock-free hint of whether a local Grab hold is active (#558).
    pub fn has_held_grab(&self) -> bool {
        self.has_held_grab.load(Ordering::Acquire)
    }

    /// Wire `Entity.holder` value for our local Presence slot, or `None` when unset/out of range (#558).
    pub fn local_entity_holder(&self) -> Option<u32> {
        entity_holder_for_user_root(self.local_user_root())
    }

    /// Queue a Grab-release `POS_{X,Y,Z}` Scene Store commit when displacement exceeds epsilon (#565).
    pub fn queue_grab_release_commit(
        &self,
        entity_id: u32,
        start_xyz: [f64; 3],
        end_xyz: [f64; 3],
    ) {
        if let Ok(mut q) = self.grab_release_commits.lock() {
            queue_grab_release_commit_into(&mut q, entity_id, start_xyz, end_xyz);
        }
    }

    /// Drain queued Grab-release `POS_{X,Y,Z}` commits except any currently active Grab entity (#565).
    pub fn drain_grab_release_commits_except(
        &self,
        active_grab_entity_id: u32,
    ) -> Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit> {
        let Ok(mut q) = self.grab_release_commits.lock() else {
            return Vec::new();
        };
        drain_grab_release_commits_except_in(&mut q, active_grab_entity_id)
    }

    /// Update cached Room-frame `acked_intent_seq[local_slot]` on every Applied Frame (#565).
    pub fn note_room_acked_intent_seq<I>(&self, acked_intent_seq: I)
    where
        I: IntoIterator<Item = u64>,
    {
        let Some(slot) = self
            .local_entity_holder()
            .and_then(alchemy_protocol::entity_holder_slot)
        else {
            return;
        };
        if let Some(seq) = acked_intent_seq.into_iter().nth(usize::from(slot)) {
            self.last_acked_intent_seq.store(seq, Ordering::Release);
        }
    }

    /// Raise the grab-correct tick watermark after snapshot / Room aux apply (s-1205).
    pub fn note_grab_correct_watermark(&self, tick: u64) {
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.last_grab_correct_tick = Some(match owned.last_grab_correct_tick {
                Some(prev) => prev.max(tick),
                None => tick,
            });
        }
    }

    /// Record the first published Grab `InputEvent.intent_seq` for the active hold (#565).
    /// Lock-free early return when no local Grab is active.
    pub fn note_grab_intent_seq(&self, entity_id: u32, intent_seq: u64) {
        if !self.has_held_grab() {
            return;
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.note_grab_intent_seq(entity_id, intent_seq);
        }
    }

    /// Reconcile held Grab against one kinematic authority sample (Applied Frame).
    ///
    /// Missing `held_id` in `authority` → force reject (despawn / gap).
    /// `entity_holders` carries the snapshot of [`crate::scene::WorldView::entity_holders`] from the same
    /// Applied Frame so `owned_prediction` never needs nested locking or pre-lock TOCTOU hints;
    /// `frame_tick` deduplicates multi-cell merges within a single net tick (#558);
    /// `acked_intent_seq` carries `RenderFrame.acked_intent_seq` so pre-regrab frames cannot
    /// confirm or prematurely Snap a freshly started hold (#565).
    /// x00f1: keeps [`Self::pending_local`] in sync (Snap/reject clears; Keep/Blend updates).
    pub fn reconcile_held_on_authority<I>(
        &self,
        authority: &std::collections::HashMap<u32, crate::sync::epoch_mirror::KinematicPose>,
        entity_holders: &std::collections::HashMap<u32, u32>,
        frame_tick: Option<u64>,
        acked_intent_seq: I,
    ) where
        I: IntoIterator<Item = u64>,
    {
        let local_holder = self.local_entity_holder();
        let local_acked_seq = resolve_local_acked_intent_seq(
            acked_intent_seq,
            self.last_acked_intent_seq.load(Ordering::Acquire),
            local_holder,
        );
        let action = {
            let Ok(mut owned) = self.owned_prediction.lock() else {
                return;
            };
            if let Some(tick) = frame_tick {
                owned.last_grab_correct_tick = Some(match owned.last_grab_correct_tick {
                    Some(prev) => prev.max(tick),
                    None => tick,
                });
            }
            let act = reconcile_held_step(
                &mut owned,
                authority,
                entity_holders,
                local_holder,
                frame_tick,
                local_acked_seq,
            );
            if owned.held_entity.is_none() {
                self.has_held_grab.store(false, Ordering::Release);
            }
            act
        };
        apply_pending_local_reconcile_action(&self.pending_local, action);
    }

    /// Apply one verified local-slot `GrabCorrect` under a single `owned_prediction` lock (s-1205).
    ///
    /// Tick / ack gates, watermark update, and pose/holder reconcile cannot interleave with
    /// snapshot apply on another thread.
    pub(crate) fn apply_local_grab_correct(&self, sample: &alchemy_protocol::GrabCorrect) {
        let action = {
            let Ok(mut owned) = self.owned_prediction.lock() else {
                return;
            };
            if owned
                .last_grab_correct_tick
                .is_some_and(|prev| sample.tick < prev)
            {
                return;
            }
            let holding = owned.held_entity.is_some();
            if holding && !owned.grab_correct_ack_allows(sample.acked_intent_seq) {
                return;
            }
            if holding && !sample.exists && owned.held_entity != Some(sample.entity_id) {
                return;
            }
            self.last_acked_intent_seq
                .store(sample.acked_intent_seq, Ordering::Release);
            owned.last_grab_correct_tick = Some(sample.tick);
            if !holding {
                return;
            }
            if !sample.exists {
                let id = owned.held_entity.unwrap_or(sample.entity_id);
                owned.force_reject();
                if owned.held_entity.is_none() {
                    self.has_held_grab.store(false, Ordering::Release);
                }
                PendingLocalReconcileAction::Clear(id)
            } else {
                let pose = crate::sync::epoch_mirror::KinematicPose {
                    x: sample.x as f32,
                    y: sample.y as f32,
                    z: sample.z as f32,
                    qx: sample.qx as f32,
                    qy: sample.qy as f32,
                    qz: sample.qz as f32,
                    qw: sample.qw as f32,
                    sx: sample.sx as f32,
                    sy: sample.sy as f32,
                    sz: sample.sz as f32,
                };
                let mut poses = std::collections::HashMap::new();
                poses.insert(sample.entity_id, pose);
                let mut holders = std::collections::HashMap::new();
                holders.insert(sample.entity_id, sample.holder);
                let local_holder = self.local_entity_holder();
                let act = reconcile_held_step(
                    &mut owned,
                    &poses,
                    &holders,
                    local_holder,
                    Some(sample.tick),
                    Some(sample.acked_intent_seq),
                );
                if owned.held_entity.is_none() {
                    self.has_held_grab.store(false, Ordering::Release);
                }
                act
            }
        };
        apply_pending_local_reconcile_action(&self.pending_local, action);
    }
}
