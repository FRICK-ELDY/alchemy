//! Cell soft-put publish (x00c0 · x00c2 · x0107): publisher cache, dirty plan, keyframe plan.
//!
//! Guarantees: seal / put / declare / LRU failures are logged + counted and never kill the
//! Room path; dirty cell puts run in Room consume order (upserts then remove-only cells).
//! Non-guarantees: stable plan order; reachability of cell keys (x00c5 client default).
//!
//! `WorkerState` here (called from [`super::room`] `put_signed_frame`):
//! `put_cell_dirty_after_room` then `put_cell_keyframe_after_room`. Wire I/O helper:
//! `soft_put_cell_frame`. See [`super`] module index.

use super::{
    lru_evicts_before_insert, pick_lru_victim, plan_cell_roster_diff, put_soft, CellPublisherEntry,
    CellSoftPut, FrameWireScratch, SoftPutCtx,
};
use crate::network_worker::{to_entity, Pose, PublishStats, WorkerState};
use alchemy_protocol::frame_cell_key;
use alchemy_protocol::Entity;
use alchemy_shared_sim::sim_pages::CellId;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use zenoh::Wait;

/// Max cached cell-frame publishers (x00c0). Overflow: declare the new cell, then **LRU-evict**.
pub const CELL_PUBLISHER_CACHE_MAX: usize = 64;

/// Minimum wall interval between cell keyframe soft-put batches (≤1 Hz · x0107).
pub const CELL_KEYFRAME_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Cached cell-frame publishers with LRU eviction at [`CELL_PUBLISHER_CACHE_MAX`] (x00c0).
///
/// Cap is **concurrent active cell publishers**, not lifetime unique cells. Declare
/// succeeds first; only then is an LRU victim dropped if at capacity (declare failure
/// never shrinks the cache). Touch is O(1) via a monotonic clock stamp.
pub(in crate::network_worker) struct CellPublisherCache {
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    pub(in crate::network_worker) pubs: HashMap<[i32; 3], CellPublisherEntry>,
    /// Monotonic stamp; bumped on every successful touch / insert.
    use_clock: u64,
    /// Concurrent publisher cap (production: [`CELL_PUBLISHER_CACHE_MAX`]).
    cap: usize,
}

impl CellPublisherCache {
    pub(in crate::network_worker) fn new(
        session: zenoh::Session,
        room_id: String,
        wire_cap: String,
    ) -> Self {
        Self::with_cap(session, room_id, wire_cap, CELL_PUBLISHER_CACHE_MAX)
    }

    pub(in crate::network_worker) fn with_cap(
        session: zenoh::Session,
        room_id: String,
        wire_cap: String,
        cap: usize,
    ) -> Self {
        Self {
            session,
            room_id,
            wire_cap,
            pubs: HashMap::new(),
            use_clock: 0,
            cap: cap.max(1),
        }
    }

    pub(in crate::network_worker) fn touch(&mut self, cell: [i32; 3]) {
        self.use_clock = self.use_clock.wrapping_add(1);
        if let Some(entry) = self.pubs.get_mut(&cell) {
            entry.last_used = self.use_clock;
        }
    }

    /// Drop the least-recently used entry (O(n), n ≤ cap; rare path).
    fn evict_lru(&mut self, stats: &PublishStats) {
        let Some(victim) = pick_lru_victim(self.pubs.iter().map(|(k, e)| (k, e.last_used))) else {
            return;
        };
        self.pubs.remove(&victim);
        stats.cell_publish_skips.fetch_add(1, Ordering::Relaxed);
    }

    /// Ready publisher, or `None` on declare failure (caller counts fail).
    /// At capacity: declare first, then LRU-evict to make room, then insert.
    pub(in crate::network_worker) fn publisher_for(
        &mut self,
        cell: [i32; 3],
        stats: &PublishStats,
    ) -> Option<&zenoh::pubsub::Publisher<'static>> {
        if self.pubs.contains_key(&cell) {
            self.touch(cell);
            return self.pubs.get(&cell).map(|e| &e.pub_);
        }
        let key = frame_cell_key(&self.room_id, &self.wire_cap, cell[0], cell[1], cell[2]);
        let pub_ = match self.session.declare_publisher(key).wait() {
            Ok(p) => p,
            Err(e) => {
                log::warn!(
                    "frame_cell declare_publisher failed for {}_{}_{}: {e}",
                    cell[0],
                    cell[1],
                    cell[2]
                );
                stats.cell_publish_failures.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        for _ in 0..lru_evicts_before_insert(self.pubs.len(), self.cap) {
            self.evict_lru(stats);
        }
        self.use_clock = self.use_clock.wrapping_add(1);
        self.pubs.insert(
            cell,
            CellPublisherEntry {
                pub_,
                last_used: self.use_clock,
            },
        );
        self.pubs.get(&cell).map(|e| &e.pub_)
    }
}

/// Whether a cell keyframe soft-put batch may be **attempted** (x0107 · ≤1 Hz).
///
/// `last_attempt_at` is the last try time (success or fail), not the last success.
pub fn cell_keyframe_rate_gate_open(last_attempt_at: Option<Instant>, now: Instant) -> bool {
    match last_attempt_at {
        None => true,
        Some(t) => now.saturating_duration_since(t) >= CELL_KEYFRAME_MIN_INTERVAL,
    }
}

/// Collect all live entities from `last_sent` for cell keyframe roster (x0107).
pub(in crate::network_worker) fn collect_keyframe_entities(
    last_sent: &HashMap<u32, Pose>,
) -> Vec<Entity> {
    let mut out = Vec::with_capacity(last_sent.len());
    for (&id, pose) in last_sent {
        out.push(to_entity(id, *pose));
    }
    out
}

/// Bucket all entities by fine [`CellId`] for cell keyframe soft-put (x0107).
///
/// Guarantees: empty input → empty map. Non-guarantees: stable map iteration order.
pub fn bucket_entities_by_cell(entities: &[Entity]) -> HashMap<[i32; 3], Vec<Entity>> {
    let mut buckets: HashMap<[i32; 3], Vec<Entity>> = HashMap::new();
    for e in entities {
        let cell = CellId::from_world_f64(e.x, e.y, e.z).0;
        buckets.entry(cell).or_default().push(*e);
    }
    buckets
}

/// Plan cell keyframe soft-puts: current occupied roster + exit removes (x0107).
///
/// Same contract as [`super::plan_lod_soft_puts`] but for fine cells and all entity kinds
/// (both delegate to [`plan_cell_roster_diff`]).
/// Guarantees: cells that become empty emit remove-only puts; ids that left a cell
/// appear in that cell's `removes`. Non-guarantees: stable output order.
pub fn plan_cell_keyframe_puts(
    current_entities: &[Entity],
    last_keyframe_ids: &HashMap<[i32; 3], HashSet<u32>>,
) -> Vec<CellSoftPut> {
    plan_cell_roster_diff(bucket_entities_by_cell(current_entities), last_keyframe_ids)
}

/// Apply a successful cell keyframe soft-put into the last-published id map (x0107).
///
/// `upsert_ids` is the full occupied roster for this cell (empty → cell cleared).
pub fn apply_last_keyframe_ids(
    last_keyframe_ids: &mut HashMap<[i32; 3], HashSet<u32>>,
    cell: [i32; 3],
    upsert_ids: &[u32],
) {
    if upsert_ids.is_empty() {
        last_keyframe_ids.remove(&cell);
        return;
    }
    last_keyframe_ids.insert(cell, upsert_ids.iter().copied().collect());
}

/// Merge a successful **dirty** cell soft-put into the keyframe roster map (x0107).
///
/// Guarantees: removes are applied then upsert ids inserted; empty set clears the cell
/// (exit-remove / vacated-cell roster coherence for the next keyframe plan).
/// Non-guarantees: suppressing full-roster keyframe upserts — [`plan_cell_keyframe_puts`]
/// still emits the occupied roster every attempt; dirty upserts alone do not invent
/// unseen ids already live in the cell but never rostered.
pub fn merge_keyframe_ids_after_dirty(
    last_keyframe_ids: &mut HashMap<[i32; 3], HashSet<u32>>,
    cell: [i32; 3],
    upserts: &[Entity],
    removes: &[u32],
) {
    let set = last_keyframe_ids.entry(cell).or_default();
    for &id in removes {
        set.remove(&id);
    }
    for e in upserts {
        set.insert(e.id);
    }
    if set.is_empty() {
        last_keyframe_ids.remove(&cell);
    }
}

/// Index dirty upserts by delivery cell (`CellId` / `CELL_SIZE_M=64` center origin · x00c0).
///
/// Guarantees: empty input → empty map; indices refer into the caller's slice (no Entity clone);
/// ids in `exclude` are skipped (Room `removes` win over same-tick upserts · x00c2).
/// Non-guarantees: stable iteration order.
pub fn bucket_upsert_indices_by_cell(
    upserts: &[Entity],
    exclude: &HashSet<u32>,
) -> HashMap<[i32; 3], Vec<usize>> {
    let mut buckets: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for (i, e) in upserts.iter().enumerate() {
        if exclude.contains(&e.id) {
            continue;
        }
        let cell = CellId::from_world_f64(e.x, e.y, e.z).0;
        buckets.entry(cell).or_default().push(i);
    }
    buckets
}

/// Bucket cell-scoped exit / despawn removes for Spatial Interest (x00c2).
///
/// Guarantees: first-seen upsert (no prior cell) yields no remove; same-cell upsert
/// yields no remove; `old != new` pushes `id` onto the **old** cell; Room `removes`
/// push onto the last published cell when known; ids in `removed` skip the cross path;
/// each bucket is sorted unique.
/// Non-guarantees: stable map iteration order; intermediate cells on long teleports.
pub fn bucket_cell_exit_removes(
    upserts: &[Entity],
    removes: &[u32],
    last_wire_cell: &HashMap<u32, [i32; 3]>,
    removed: &HashSet<u32>,
) -> HashMap<[i32; 3], Vec<u32>> {
    let mut buckets: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    for &id in removes {
        if let Some(&old) = last_wire_cell.get(&id) {
            buckets.entry(old).or_default().push(id);
        }
    }
    for e in upserts {
        if removed.contains(&e.id) {
            continue;
        }
        let new_cell = CellId::from_world_f64(e.x, e.y, e.z).0;
        if let Some(&old) = last_wire_cell.get(&e.id) {
            if old != new_cell {
                buckets.entry(old).or_default().push(e.id);
            }
        }
    }
    for ids in buckets.values_mut() {
        ids.sort_unstable();
        ids.dedup();
    }
    buckets
}

/// Upsert-index buckets + exit-remove id buckets for cell soft-puts (x00c2).
type CellFrameBuckets = (HashMap<[i32; 3], Vec<usize>>, HashMap<[i32; 3], Vec<u32>>);

/// Plan per-cell soft-put contents after a successful Room frame (x00c0 / x00c2).
///
/// Guarantees: ids in Room `removes` are **not** cell-upserted; boundary crosses and
/// despawns appear as old-cell removes; remove-only cells are included when the remove
/// bucket is non-empty and the upsert bucket is empty.
/// Returns `(upsert_index_buckets, remove_id_buckets)` into the caller's `upserts` slice.
pub fn plan_cell_frame_buckets(
    upserts: &[Entity],
    removes: &[u32],
    last_wire_cell: &HashMap<u32, [i32; 3]>,
) -> CellFrameBuckets {
    let removed: HashSet<u32> = removes.iter().copied().collect();
    let upsert_buckets = bucket_upsert_indices_by_cell(upserts, &removed);
    let remove_buckets = bucket_cell_exit_removes(upserts, removes, last_wire_cell, &removed);
    (upsert_buckets, remove_buckets)
}

/// Materialize planned cell soft-puts in the same consume order as [`WorkerState::put_signed_frame`]
/// (x00c2): upsert cells first (owning paired removes by move), then leftover remove-only cells.
///
/// Guarantees: every non-empty planned bucket appears exactly once; remove-only cells are
/// preserved when they have no upsert counterpart. Non-guarantees: stable output order.
pub fn materialize_cell_soft_puts(
    upserts: &[Entity],
    upsert_buckets: HashMap<[i32; 3], Vec<usize>>,
    mut remove_buckets: HashMap<[i32; 3], Vec<u32>>,
) -> Vec<([i32; 3], Vec<Entity>, Vec<u32>)> {
    let mut out = Vec::with_capacity(upsert_buckets.len() + remove_buckets.len());
    for (cell, idxs) in upsert_buckets {
        let cell_removes = remove_buckets.remove(&cell).unwrap_or_default();
        let cell_upserts: Vec<Entity> = idxs.iter().map(|&i| upserts[i]).collect();
        if cell_upserts.is_empty() && cell_removes.is_empty() {
            continue;
        }
        out.push((cell, cell_upserts, cell_removes));
    }
    for (cell, cell_removes) in remove_buckets {
        if cell_removes.is_empty() {
            continue;
        }
        out.push((cell, Vec::new(), cell_removes));
    }
    out
}

/// Update `last_wire_cell` after a successful Room frame put (x00c2).
///
/// Order matches client `apply_frame` and host `last_sent` post-put cleanup: upserts
/// first, then removes (**remove wins** when an id is in both — coalesce of net poses
/// with a later `removes_only` can produce that intersection).
pub(in crate::network_worker) fn apply_last_wire_cell(
    last_wire_cell: &mut HashMap<u32, [i32; 3]>,
    upserts: &[Entity],
    removes: &[u32],
) {
    for e in upserts {
        let cell = CellId::from_world_f64(e.x, e.y, e.z).0;
        last_wire_cell.insert(e.id, cell);
    }
    for &id in removes {
        last_wire_cell.remove(&id);
    }
}

/// Test helper: materialize [`bucket_upsert_indices_by_cell`] into owned Entities.
#[cfg(test)]
pub(in crate::network_worker) fn bucket_upserts_by_cell(
    upserts: &[Entity],
) -> HashMap<[i32; 3], Vec<Entity>> {
    let empty = HashSet::new();
    let indices = bucket_upsert_indices_by_cell(upserts, &empty);
    indices
        .into_iter()
        .map(|(cell, idxs)| {
            let ents = idxs.into_iter().map(|i| upserts[i]).collect();
            (cell, ents)
        })
        .collect()
}

/// Soft-put one cell frame (Spatial Interest · x00c0). Returns true when it reached the wire.
fn soft_put_cell_frame(
    cell_pubs: &mut CellPublisherCache,
    ctx: &SoftPutCtx<'_>,
    scratch: &mut FrameWireScratch,
    cell: [i32; 3],
    cell_upserts: Vec<Entity>,
    cell_removes: Vec<u32>,
) -> bool {
    if cell_upserts.is_empty() && cell_removes.is_empty() {
        return false;
    }
    let Some(cell_pub) = cell_pubs.publisher_for(cell, ctx.stats) else {
        return false;
    };
    let Some(cell_env) = ctx.seal_frame_into(cell_upserts, cell_removes, scratch) else {
        ctx.stats
            .cell_publish_failures
            .fetch_add(1, Ordering::Relaxed);
        return false;
    };
    if put_soft("frame_cell", cell_pub, cell_env) {
        ctx.stats.cell_publishes.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        ctx.stats
            .cell_publish_failures
            .fetch_add(1, Ordering::Relaxed);
        false
    }
}

impl WorkerState {
    /// Dirty cell soft-puts after Room success (x00c2): same order as
    /// [`materialize_cell_soft_puts`]. Returns cells that were dirty-put this tick.
    pub(in crate::network_worker) fn put_cell_dirty_after_room(
        &mut self,
        cell_pubs: &mut CellPublisherCache,
        ctx: &SoftPutCtx<'_>,
        cell_soft_puts: Vec<CellSoftPut>,
    ) -> HashSet<[i32; 3]> {
        let mut dirty_cells: HashSet<[i32; 3]> = HashSet::new();
        for (cell, cell_upserts, cell_removes) in cell_soft_puts {
            dirty_cells.insert(cell);
            // Clone: soft_put consumes the vecs; merge still needs the dirty delta.
            if soft_put_cell_frame(
                cell_pubs,
                ctx,
                &mut self.frame_scratch,
                cell,
                cell_upserts.clone(),
                cell_removes.clone(),
            ) {
                // Keep exit-remove / empty-cell roster coherent after dirty success
                // (full-roster keyframe upserts still re-emit on the next attempt).
                merge_keyframe_ids_after_dirty(
                    &mut self.last_keyframe_ids,
                    cell,
                    &cell_upserts,
                    &cell_removes,
                );
            }
        }
        dirty_cells
    }

    /// Cell keyframe after Room success (x0107): occupied roster ≤1 Hz + exit removes.
    /// Attempt gate always advances when we try (Room flood guard on empty-delta).
    /// Roster also advances on dirty soft-put success; keyframe success below.
    /// Skip cells already dirty-put this tick (retry next attempt window if dirty failed).
    pub(in crate::network_worker) fn put_cell_keyframe_after_room(
        &mut self,
        cell_pubs: &mut CellPublisherCache,
        ctx: &SoftPutCtx<'_>,
        frame_upserts_empty: bool,
        frame_removes: &[u32],
        dirty_cells: &HashSet<[i32; 3]>,
        now: Instant,
    ) {
        if !cell_keyframe_rate_gate_open(self.last_cell_keyframe_attempt_at, now) {
            return;
        }
        // `last_sent` still holds ids listed in `frame.removes` until handle_frame
        // returns — filter them out so the keyframe roster matches post-put live set.
        let removed: HashSet<u32> = frame_removes.iter().copied().collect();
        let kf_entities: Vec<Entity> = collect_keyframe_entities(&self.last_sent)
            .into_iter()
            .filter(|e| !removed.contains(&e.id))
            .collect();
        let kf_puts = plan_cell_keyframe_puts(&kf_entities, &self.last_keyframe_ids);
        if kf_puts.is_empty() {
            // Empty Room carriage with vacant plan (should be rare): still stamp
            // attempt so empty-delta cannot Room-flood next physics tick.
            if frame_upserts_empty && frame_removes.is_empty() {
                self.last_cell_keyframe_attempt_at = Some(now);
            }
            return;
        }
        // Stamp attempt even if every soft-put fails (≤1 Hz empty-delta Room cap).
        self.last_cell_keyframe_attempt_at = Some(now);
        let mut any_ok = false;
        for (cell, cell_upserts, cell_removes) in kf_puts {
            if dirty_cells.contains(&cell) {
                continue;
            }
            let upsert_ids: Vec<u32> = cell_upserts.iter().map(|e| e.id).collect();
            if soft_put_cell_frame(
                cell_pubs,
                ctx,
                &mut self.frame_scratch,
                cell,
                cell_upserts,
                cell_removes,
            ) {
                apply_last_keyframe_ids(&mut self.last_keyframe_ids, cell, &upsert_ids);
                any_ok = true;
            }
        }
        if any_ok {
            self.last_cell_keyframe_at = Some(now);
        }
    }
}
