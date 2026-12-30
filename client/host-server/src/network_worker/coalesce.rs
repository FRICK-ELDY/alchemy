//! Pose scratch pool, Frame coalesce, and [`OutboundHub`] (x0042 / x0095).
//!
//! Guarantees: physics → worker slots never block on Zenoh; coalesce unions `removes`
//! and sticky-ORs `resume_catchup`; discarded pose buffers return to the pool.
//! Non-guarantees: wire encode, Zenoh put, cell / lod publish.

use super::{FrameSample, ManifestJob, Pose, PresenceJob};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

/// In-flight pose scratches: physics fill + hub pending + worker handle_frame.
pub(super) const POSE_SCRATCH_POOLED: usize = 3;
/// Pre-size for mesh + user_root band + grabbable boxes (grows if scene is larger).
pub(super) const POSE_SCRATCH_CAPACITY: usize = 64;

/// Recycled pose buffers for physics → network (x0095).
///
/// Guarantees: at most [`POSE_SCRATCH_POOLED`] buffers stay in the free list; acquire never
/// blocks (allocates on miss using the pool's configured capacity). With 3 pooled
/// scratches, the steady path covering fill+pending+worker does not call
/// `Vec::with_capacity`. Non-guarantees: capacity shrink; pooling empty `vec![]`;
/// pathological backlog beyond 3 still allocates then drops on release.
pub struct PoseScratchPool {
    pub(super) free: Mutex<Vec<Vec<(u32, Pose)>>>,
    /// Capacity used for startup buffers and acquire-on-miss.
    pub(super) buf_capacity: usize,
}

impl PoseScratchPool {
    pub fn new(capacity: usize) -> Self {
        let mut free = Vec::with_capacity(POSE_SCRATCH_POOLED);
        for _ in 0..POSE_SCRATCH_POOLED {
            free.push(Vec::with_capacity(capacity));
        }
        Self {
            free: Mutex::new(free),
            buf_capacity: capacity,
        }
    }

    pub fn acquire(&self) -> Vec<(u32, Pose)> {
        let mut g = self.free.lock().unwrap_or_else(|p| p.into_inner());
        g.pop()
            .unwrap_or_else(|| Vec::with_capacity(self.buf_capacity))
    }

    pub fn release(&self, mut buf: Vec<(u32, Pose)>) {
        buf.clear();
        // Mid-net `poses: vec![]` must not occupy a pooled slot.
        if buf.capacity() == 0 {
            return;
        }
        let mut g = self.free.lock().unwrap_or_else(|p| p.into_inner());
        if g.len() < POSE_SCRATCH_POOLED {
            g.push(buf);
        }
    }

    #[cfg(test)]
    pub(super) fn free_len(&self) -> usize {
        self.free.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

/// Merge two pending Frame samples (x0042 coalesce contract · x0095 recycle).
///
/// - **poses / host_time / publish_allowed**: latest (`next`) wins, except a
///   `removes_only` next must not wipe a prior net-tick pose set.
/// - **dirty↔dirty poses** (x00b1): entity_id union with last-write-wins (`next` wins);
///   `dirty_inflight_mask` is bitwise OR so empty/fail restore covers both packs.
/// - **dirty→full**: `next` poses win, but prev inflight mask is OR'd onto next so a
///   successful full put discards both; empty/fail restores both.
/// - **removes**: sorted unique union (mid-net reclaim must survive net-tick coalesce).
/// - **resume_catchup**: sticky OR (gate catch-up must not be cleared by a later tick).
/// - **removes_only**: true only if **both** sides are remove-only (else net path).
/// - **sim_tick** / **acked_intent_seq**: when keeping prior poses (removes-only `next`),
///   always `prev` so both stay paired with the pose sample (mid-net must not advance alone).
/// - Discarded pose buffers are returned to `pool`.
pub fn coalesce_frame(prev: FrameSample, next: FrameSample, pool: &PoseScratchPool) -> FrameSample {
    let removes = union_sorted_ids(prev.removes, next.removes);
    let resume_catchup = prev.resume_catchup || next.resume_catchup;
    let removes_only = prev.removes_only && next.removes_only;
    let keep_prev_poses = next.removes_only && next.poses.is_empty();
    if keep_prev_poses {
        // Keep prior net-tick poses when only flushing more removes.
        pool.release(next.poses);
        let _ = next.acked_intent_seq;
        let _ = next.sim_tick;
        // removes_only next should not carry inflight; OR any stray bits onto prev.
        let dirty_inflight_mask =
            or_dirty_masks(prev.dirty_inflight_mask, next.dirty_inflight_mask);
        return FrameSample {
            poses: prev.poses,
            removes,
            resume_catchup,
            publish_allowed: prev.publish_allowed || next.publish_allowed,
            removes_only,
            host_time_ms: prev.host_time_ms.max(next.host_time_ms),
            sim_tick: prev.sim_tick,
            acked_intent_seq: prev.acked_intent_seq,
            dirty_authored: prev.dirty_authored,
            dirty_inflight_mask,
            scene_rev: prev.scene_rev.max(next.scene_rev),
            visual_overrides: if next.visual_overrides.is_empty() {
                prev.visual_overrides
            } else {
                next.visual_overrides
            },
            grab_corrects: if next.grab_corrects.is_empty() {
                prev.grab_corrects
            } else {
                next.grab_corrects
            },
        };
    }

    if prev.dirty_authored && next.dirty_authored {
        let dirty_inflight_mask =
            or_dirty_masks(prev.dirty_inflight_mask, next.dirty_inflight_mask);
        let poses = union_dirty_poses_lww(prev.poses, next.poses, pool);
        return FrameSample {
            poses,
            removes,
            resume_catchup,
            publish_allowed: next.publish_allowed,
            removes_only,
            host_time_ms: next.host_time_ms,
            sim_tick: next.sim_tick,
            acked_intent_seq: next.acked_intent_seq,
            dirty_authored: true,
            dirty_inflight_mask,
            scene_rev: prev.scene_rev.max(next.scene_rev),
            visual_overrides: next.visual_overrides,
            grab_corrects: next.grab_corrects,
        };
    }

    // Full / catchup wins poses; keep prior dirty inflight so success discards / fail restores.
    pool.release(prev.poses);
    let dirty_inflight_mask = or_dirty_masks(prev.dirty_inflight_mask, next.dirty_inflight_mask);
    FrameSample {
        poses: next.poses,
        removes,
        resume_catchup,
        publish_allowed: next.publish_allowed,
        removes_only,
        host_time_ms: next.host_time_ms,
        sim_tick: next.sim_tick,
        acked_intent_seq: next.acked_intent_seq,
        dirty_authored: next.dirty_authored,
        dirty_inflight_mask,
        scene_rev: prev.scene_rev.max(next.scene_rev),
        visual_overrides: next.visual_overrides,
        grab_corrects: next.grab_corrects,
    }
}

pub(super) fn or_dirty_masks(a: Option<Vec<u64>>, b: Option<Vec<u64>>) -> Option<Vec<u64>> {
    match (a, b) {
        (None, None) => None,
        (Some(x), None) | (None, Some(x)) => Some(x),
        (Some(mut x), Some(y)) => {
            if x.len() < y.len() {
                x.resize(y.len(), 0);
            }
            for (dst, src) in x.iter_mut().zip(y.iter()) {
                *dst |= *src;
            }
            Some(x)
        }
    }
}

/// Last-write-wins by `entity_id` (`next` overwrites `prev`); recycles `next` buffer.
///
/// O(n·m) scan is intentional while dirty cardinality stays scene-small (full-mesh
/// Phase 3). Larger sets belong with Spatial Interest — swap to a scratch map then.
pub(super) fn union_dirty_poses_lww(
    mut prev: Vec<(u32, Pose)>,
    mut next: Vec<(u32, Pose)>,
    pool: &PoseScratchPool,
) -> Vec<(u32, Pose)> {
    for (id, pose) in next.drain(..) {
        if let Some((_, slot)) = prev.iter_mut().find(|(i, _)| *i == id) {
            *slot = pose;
        } else {
            prev.push((id, pose));
        }
    }
    pool.release(next);
    prev
}

/// Merge two id lists into a sorted unique vec (O(n+m) when inputs are sorted).
pub(super) fn union_sorted_ids(mut a: Vec<u32>, mut b: Vec<u32>) -> Vec<u32> {
    if a.is_empty() {
        b.sort_unstable();
        b.dedup();
        return b;
    }
    if b.is_empty() {
        a.sort_unstable();
        a.dedup();
        return a;
    }
    a.sort_unstable();
    b.sort_unstable();
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

#[derive(Default)]
pub(super) struct Pending {
    pub(super) frame: Option<FrameSample>,
    pub(super) presence: Option<PresenceJob>,
    pub(super) manifest: Option<ManifestJob>,
}

/// Bounded coalesce slots + wake (`OutboundSlots` in the x0042 slice). Physics never blocks on Zenoh.
pub struct OutboundHub {
    pub(super) pending: Mutex<Pending>,
    pub(super) wake: Condvar,
    /// Set by physics on shutdown so the worker can exit.
    pub(super) stop: AtomicBool,
    pub(super) pose_pool: PoseScratchPool,
}

impl OutboundHub {
    pub fn new() -> Self {
        Self {
            pending: Mutex::new(Pending::default()),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            pose_pool: PoseScratchPool::new(POSE_SCRATCH_CAPACITY),
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.notify_one();
    }

    /// Take a recycled pose scratch (x0095).
    /// Empty when returned from the pool (`release` clears); capacity preserved when pooled.
    pub fn acquire_poses(&self) -> Vec<(u32, Pose)> {
        self.pose_pool.acquire()
    }

    /// Return a pose scratch after encode (or coalesce drop).
    pub fn release_poses(&self, buf: Vec<(u32, Pose)>) {
        self.pose_pool.release(buf);
    }

    pub fn submit_frame(&self, sample: FrameSample) -> bool {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let coalesced = g.frame.is_some();
        g.frame = Some(match g.frame.take() {
            Some(prev) => coalesce_frame(prev, sample, &self.pose_pool),
            None => sample,
        });
        self.wake.notify_one();
        coalesced
    }

    /// Test helper: take the coalesced pending frame without running the worker (x0099).
    #[cfg(test)]
    pub fn take_pending_frame_for_test(&self) -> Option<FrameSample> {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        g.frame.take()
    }

    pub fn submit_presence(&self, job: PresenceJob) -> bool {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let coalesced = g.presence.is_some();
        g.presence = Some(match g.presence.take() {
            // Latest state wins; republish log only if *all* coalesced jobs were republish.
            Some(prev) => PresenceJob {
                state: job.state,
                republish: prev.republish && job.republish,
            },
            None => job,
        });
        self.wake.notify_one();
        coalesced
    }

    pub fn submit_manifest(&self, job: ManifestJob) -> bool {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let coalesced = g.manifest.is_some();
        g.manifest = Some(job);
        self.wake.notify_one();
        coalesced
    }

    pub(super) fn take_batch(
        &self,
    ) -> Option<(
        Option<FrameSample>,
        Option<PresenceJob>,
        Option<ManifestJob>,
    )> {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return None;
            }
            let has = g.frame.is_some() || g.presence.is_some() || g.manifest.is_some();
            if has {
                let frame = g.frame.take();
                let presence = g.presence.take();
                let manifest = g.manifest.take();
                return Some((frame, presence, manifest));
            }
            g = self.wake.wait(g).unwrap_or_else(|p| p.into_inner());
        }
    }
}
