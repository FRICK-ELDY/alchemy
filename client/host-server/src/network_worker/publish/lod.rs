//! Lod soft-put publish (x00c7): LodCell publisher cache, occupied roster + exit removes.
//!
//! Guarantees: isolated from cell stats / cache; seal / put / declare / LRU failures never
//! fail-close Room; rate gate and `last_lod_ids` advance only when ≥1 lod put reaches the wire.
//! Non-guarantees: stable plan order; lod snapshot; world mesh / Grab on lod keys.
//!
//! `WorkerState` here (called from [`super::room`] `put_signed_frame` after cell):
//! `put_lod_after_room`. Wire I/O helper: `soft_put_lod_frame`. See [`super`] module index.

use super::{
    lru_evicts_before_insert, pick_lru_victim, plan_cell_roster_diff, put_soft, CellPublisherEntry,
    CellSoftPut, FrameWireScratch, SoftPutCtx,
};
use crate::network_worker::{to_entity, Pose, PublishStats, WorkerState};
use alchemy_protocol::frame_lod_key;
use alchemy_protocol::{cell_to_lod_cell, scene_entry_is_user_root, Entity};
use alchemy_shared_sim::sim_pages::CellId;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use zenoh::Wait;

/// Max cached lod-frame publishers (x00c7). Isolated from [`CELL_PUBLISHER_CACHE_MAX`].
pub const LOD_PUBLISHER_CACHE_MAX: usize = 64;

/// Minimum wall interval between lod soft-put batches (≤5 Hz · x00c7).
pub const LOD_MIN_INTERVAL: Duration = Duration::from_millis(200);

/// Cached lod-frame publishers with LRU at [`LOD_PUBLISHER_CACHE_MAX`] (x00c7).
///
/// Isolated from [`CellPublisherCache`] so cell cap pressure cannot starve mid-band keys.
pub(in crate::network_worker) struct LodPublisherCache {
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    pubs: HashMap<[i32; 3], CellPublisherEntry>,
    use_clock: u64,
    cap: usize,
}

impl LodPublisherCache {
    pub(in crate::network_worker) fn new(
        session: zenoh::Session,
        room_id: String,
        wire_cap: String,
    ) -> Self {
        Self::with_cap(session, room_id, wire_cap, LOD_PUBLISHER_CACHE_MAX)
    }

    fn with_cap(session: zenoh::Session, room_id: String, wire_cap: String, cap: usize) -> Self {
        Self {
            session,
            room_id,
            wire_cap,
            pubs: HashMap::new(),
            use_clock: 0,
            cap: cap.max(1),
        }
    }

    fn touch(&mut self, cell: [i32; 3]) {
        self.use_clock = self.use_clock.wrapping_add(1);
        if let Some(entry) = self.pubs.get_mut(&cell) {
            entry.last_used = self.use_clock;
        }
    }

    fn evict_lru(&mut self, stats: &PublishStats) {
        let Some(victim) = pick_lru_victim(self.pubs.iter().map(|(k, e)| (k, e.last_used))) else {
            return;
        };
        self.pubs.remove(&victim);
        stats.lod_publish_skips.fetch_add(1, Ordering::Relaxed);
    }

    fn publisher_for(
        &mut self,
        lod_cell: [i32; 3],
        stats: &PublishStats,
    ) -> Option<&zenoh::pubsub::Publisher<'static>> {
        if self.pubs.contains_key(&lod_cell) {
            self.touch(lod_cell);
            return self.pubs.get(&lod_cell).map(|e| &e.pub_);
        }
        let key = frame_lod_key(
            &self.room_id,
            &self.wire_cap,
            lod_cell[0],
            lod_cell[1],
            lod_cell[2],
        );
        let pub_ = match self.session.declare_publisher(key).wait() {
            Ok(p) => p,
            Err(e) => {
                log::warn!(
                    "frame_lod declare_publisher failed for {}_{}_{}: {e}",
                    lod_cell[0],
                    lod_cell[1],
                    lod_cell[2]
                );
                stats.lod_publish_failures.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        for _ in 0..lru_evicts_before_insert(self.pubs.len(), self.cap) {
            self.evict_lru(stats);
        }
        self.use_clock = self.use_clock.wrapping_add(1);
        self.pubs.insert(
            lod_cell,
            CellPublisherEntry {
                pub_,
                last_used: self.use_clock,
            },
        );
        self.pubs.get(&lod_cell).map(|e| &e.pub_)
    }
}

/// Whether a lod soft-put batch may run given the last lod put time (x00c7 · ≤5 Hz).
pub fn lod_rate_gate_open(last_lod_put_at: Option<Instant>, now: Instant) -> bool {
    match last_lod_put_at {
        None => true,
        Some(t) => now.saturating_duration_since(t) >= LOD_MIN_INTERVAL,
    }
}

/// Bucket `user_root` entities by LodCell for mid-band soft-put (x00c7).
///
/// Guarantees: non-user_root ids are dropped; LodCell uses fine [`CellId`] then
/// [`cell_to_lod_cell`]. Non-guarantees: stable map iteration order.
///
/// Contract: lod is an **occupied roster per LodCell** at ≤5 Hz (not a dirty delta).
pub fn bucket_user_roots_by_lod_cell(entities: &[Entity]) -> HashMap<[i32; 3], Vec<Entity>> {
    let mut buckets: HashMap<[i32; 3], Vec<Entity>> = HashMap::new();
    for e in entities {
        if !scene_entry_is_user_root(e.id) {
            continue;
        }
        let fine = CellId::from_world_f64(e.x, e.y, e.z).0;
        let lod = cell_to_lod_cell(fine[0], fine[1], fine[2]);
        buckets.entry(lod).or_default().push(*e);
    }
    buckets
}

/// Collect occupied user_root poses from `last_sent`, excluding Room `removes` (x00c7).
pub(in crate::network_worker) fn collect_lod_user_root_entities(
    last_sent: &HashMap<u32, Pose>,
    removes: &[u32],
) -> Vec<Entity> {
    let removed: HashSet<u32> = removes.iter().copied().collect();
    let mut out = Vec::new();
    for (&id, pose) in last_sent {
        if removed.contains(&id) || !scene_entry_is_user_root(id) {
            continue;
        }
        out.push(to_entity(id, *pose));
    }
    out
}

/// Plan lod soft-puts: current occupied roster + exit removes vs last published set (x00c7).
///
/// Guarantees: LodCells that become empty emit remove-only puts; ids that left a LodCell
/// appear in that cell's `removes`. Non-guarantees: stable output order.
/// Delegates the id-set diff to [`plan_cell_roster_diff`] (shared with cell keyframe).
pub fn plan_lod_soft_puts(
    current_entities: &[Entity],
    last_lod_ids: &HashMap<[i32; 3], HashSet<u32>>,
) -> Vec<CellSoftPut> {
    plan_cell_roster_diff(
        bucket_user_roots_by_lod_cell(current_entities),
        last_lod_ids,
    )
}

/// Apply a successful lod soft-put into the last-published id map (x00c7).
///
/// `upsert_ids` is the full occupied roster for this LodCell (empty → cell cleared).
pub fn apply_last_lod_ids(
    last_lod_ids: &mut HashMap<[i32; 3], HashSet<u32>>,
    lod_cell: [i32; 3],
    upsert_ids: &[u32],
) {
    if upsert_ids.is_empty() {
        last_lod_ids.remove(&lod_cell);
        return;
    }
    last_lod_ids.insert(lod_cell, upsert_ids.iter().copied().collect());
}

/// Soft-put one lod frame (x00c7). Returns true when it reached the wire.
fn soft_put_lod_frame(
    lod_pubs: &mut LodPublisherCache,
    ctx: &SoftPutCtx<'_>,
    scratch: &mut FrameWireScratch,
    lod_cell: [i32; 3],
    lod_upserts: Vec<Entity>,
    lod_removes: Vec<u32>,
) -> bool {
    if lod_upserts.is_empty() && lod_removes.is_empty() {
        return false;
    }
    let Some(lod_pub) = lod_pubs.publisher_for(lod_cell, ctx.stats) else {
        return false;
    };
    let Some(lod_env) = ctx.seal_frame_into(lod_upserts, lod_removes, scratch) else {
        ctx.stats
            .lod_publish_failures
            .fetch_add(1, Ordering::Relaxed);
        return false;
    };
    if put_soft("frame_lod", lod_pub, lod_env) {
        ctx.stats.lod_publishes.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        ctx.stats
            .lod_publish_failures
            .fetch_add(1, Ordering::Relaxed);
        false
    }
}

impl WorkerState {
    /// Mid-band lod after Room success (x00c7): occupied roster ≤5 Hz + exit removes.
    pub(in crate::network_worker) fn put_lod_after_room(
        &mut self,
        lod_pubs: &mut LodPublisherCache,
        ctx: &SoftPutCtx<'_>,
        lod_entities: &[Entity],
        now: Instant,
    ) {
        if !lod_rate_gate_open(self.last_lod_put_at, now) {
            return;
        }
        let lod_puts = plan_lod_soft_puts(lod_entities, &self.last_lod_ids);
        if lod_puts.is_empty() {
            return;
        }
        let mut any_ok = false;
        for (lod_cell, lod_upserts, lod_removes) in lod_puts {
            let upsert_ids: Vec<u32> = lod_upserts.iter().map(|e| e.id).collect();
            if soft_put_lod_frame(
                lod_pubs,
                ctx,
                &mut self.frame_scratch,
                lod_cell,
                lod_upserts,
                lod_removes,
            ) {
                apply_last_lod_ids(&mut self.last_lod_ids, lod_cell, &upsert_ids);
                any_ok = true;
            }
        }
        // Only advance the rate gate when at least one lod put reached the wire.
        if any_ok {
            self.last_lod_put_at = Some(now);
        }
    }
}
