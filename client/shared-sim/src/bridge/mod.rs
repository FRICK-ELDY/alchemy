//! Frame-boundary patch merge + lock-free EpochSheet snapshot publish.
//!
//! Guarantees: Ring1 patches merge without clobbering DYNAMIC physics coords when
//! flagged; topology rebuild only on parent changes; `arc-swap` publishes immutable
//! snapshots to Ring3 readers; Sim Arena path (x00dc)
//! [`publish_arena_then_rotate`] stores **caller-owned** Prev/Curr sheets then
//! [`crate::sim_arena::SimArena::rotate_faces`] (never live face across rotate;
//! TELEPORT leave-clear stays on x00db).
//!
//! Prev/Curr contract for Ring3: publish **start-of-tick Prev** and **end-of-tick Curr**
//! (distinct faces for α-lerp), then commit Prev←Curr for the next tick's velocity.
//!
//! **Ring3 SSoT** is the Epoch sheet pair the caller passes (host: tick-start
//! `start` + `world.curr`). Arena is Carry-Over / TELEPORT lifetime auxiliary —
//! [`publish_arena_then_rotate`] does **not** overlay Arena f32 poses onto those
//! sheets (stale Work must not clobber f64 curr). Teleport for GPU snap is a
//! **flags-only** stamp via [`stamp_teleport_flags_from_arena_work`] onto a
//! **publish clone** (x00eb; live `world.curr` stays clean). Host `MvccXpbd`
//! marks sheet dirty on page→sheet pose change so Arena sync stays aligned.
//! Pure-Arena tests build sheets from faces via [`epoch_sheet_from_sim_face`]
//! before calling publish.
//!
//! [`FrameBridge::tick`] / [`FrameBridge::tick_mirror_publish`] remain the legacy
//! XPBD-only publish path (no Carry-Over). Host `sim.rs` is the Arena-wired barrier.
//! Non-guarantees: Loro CRDT / Hydration; Zenoh publish.
//!
//! Safety: `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use std::sync::Arc;

use arc_swap::ArcSwap;

use crate::ids::LocalSlotId;
use crate::sim_arena::{SimArena, SimFace};
use crate::spatial::SceneBounds;
use crate::tape::{EpochSheet, PendingPatch, ReadinessMask, TapeError, WorldTransformf64};
use crate::topology::{FlatTopology, TopologyError};
use crate::xpbd::{self, XpbdWorld};

/// Immutable Prev/Curr pair published atomically (one ArcSwap store).
///
/// `published_at_ns` is an optional publisher clock (0 = unset). Client mirror
/// sets process-monotonic ns so α and faces stay same-generation; host may leave 0.
#[derive(Clone, Debug)]
pub struct EpochFaces {
    pub prev: Arc<EpochSheet>,
    pub curr: Arc<EpochSheet>,
    pub published_at_ns: u64,
}

/// Shared Prev/Curr faces for lock-free render readers.
///
/// Guarantees: [`Self::publish`] / [`Self::publish_arcs`] replace both faces (and
/// optional clock) in **one** store so readers never observe a torn generation.
#[derive(Debug)]
pub struct EpochSnapshotPair {
    faces: ArcSwap<EpochFaces>,
}

impl EpochSnapshotPair {
    pub fn new(prev: EpochSheet, curr: EpochSheet) -> Self {
        Self {
            faces: ArcSwap::from_pointee(EpochFaces {
                prev: Arc::new(prev),
                curr: Arc::new(curr),
                published_at_ns: 0,
            }),
        }
    }

    pub fn publish(&self, prev: EpochSheet, curr: EpochSheet) {
        self.publish_arcs(Arc::new(prev), Arc::new(curr), 0);
    }

    /// Publish owned sheets and recycle unique prior faces into `recycle_*` (x0106).
    ///
    /// When Ring3 still holds the previous `Arc`, recycle is a no-op and callers
    /// re-grow scratch on the next `clone_columns_from` (counted by hot grows).
    /// Returns how many faces failed to recycle (`0..=2`) for host observability.
    pub fn publish_recycling(
        &self,
        prev: EpochSheet,
        curr: EpochSheet,
        recycle_prev: &mut EpochSheet,
        recycle_curr: &mut EpochSheet,
    ) -> u32 {
        let new_faces = Arc::new(EpochFaces {
            prev: Arc::new(prev),
            curr: Arc::new(curr),
            published_at_ns: 0,
        });
        let old = self.faces.swap(new_faces);
        let mut misses = 2u32;
        if let Ok(faces) = Arc::try_unwrap(old) {
            if let Ok(p) = Arc::try_unwrap(faces.prev) {
                *recycle_prev = p;
                misses = misses.saturating_sub(1);
            }
            if let Ok(c) = Arc::try_unwrap(faces.curr) {
                *recycle_curr = c;
                misses = misses.saturating_sub(1);
            }
        }
        misses
    }

    /// Publish existing Arcs (pointer share; callers own clone policy).
    pub fn publish_arcs(&self, prev: Arc<EpochSheet>, curr: Arc<EpochSheet>, published_at_ns: u64) {
        self.faces.store(Arc::new(EpochFaces {
            prev,
            curr,
            published_at_ns,
        }));
    }

    /// Load Prev and Curr from the same published generation.
    pub fn load_pair(&self) -> Arc<EpochFaces> {
        self.faces.load_full()
    }

    pub fn load_curr(&self) -> Arc<EpochSheet> {
        Arc::clone(&self.load_pair().curr)
    }

    pub fn load_prev(&self) -> Arc<EpochSheet> {
        Arc::clone(&self.load_pair().prev)
    }
}

#[derive(Clone, Debug, Default)]
pub struct FrameBridge {
    pub pending: Vec<PendingPatch>,
    pub parents_dirty: bool,
    /// Optional parent_of override queued from Ring1.
    pub pending_parents: Option<Vec<u32>>,
}

#[derive(Debug)]
pub enum BridgeError {
    Tape(TapeError),
    Topology(TopologyError),
}

impl FrameBridge {
    pub fn queue_patch(&mut self, patch: PendingPatch) {
        self.pending.push(patch);
    }

    pub fn queue_reparent(&mut self, parent_of: Vec<u32>) {
        self.pending_parents = Some(parent_of);
        self.parents_dirty = true;
    }

    /// Frame barrier: apply patches → rebuild topology if needed → XPBD tick →
    /// publish (pre-commit Prev, post-step Curr) → commit Prev←Curr.
    ///
    /// **Legacy XPBD-only path** — does not run Sim Arena Carry-Over / rotate.
    /// Host authoritative barrier is `host-server` `PhysicsWorld::step_dt` (x00dc).
    /// Pass `bounds: None` to skip LBVH/contact rebuild (predict/solve only). Host
    /// kinematic shadow should prefer [`Self::tick_mirror_publish`] instead.
    pub fn tick(
        &mut self,
        world: &mut XpbdWorld,
        topo: &mut FlatTopology,
        snapshots: &EpochSnapshotPair,
        grab_targets: &[(u32, [f64; 3])],
        bounds: Option<SceneBounds>,
        dt: f64,
    ) -> Result<Vec<(usize, TapeError)>, BridgeError> {
        let patches = std::mem::take(&mut self.pending);
        let errors = world.curr.apply_patches(&patches);

        if self.parents_dirty {
            self.apply_reparent(topo)?;
            self.parents_dirty = false;
        }

        xpbd::sync_prev_capacity(world);
        // Prev still holds start-of-tick; Curr is mutated in place.
        xpbd::step(world, topo, &[], grab_targets, bounds, dt);

        // Ring3 lerp needs distinct faces — publish before velocity commit.
        // Dirty contract: consumers (`extract_dirty_deltas`, GPU dirty pack) must read the
        // *published* Arc (`load_curr()`), not live `world.curr` after this point — we clear
        // live dirty so the next tick stays sparse. Published clones keep this tick's bits.
        // Legacy path: full Clone. Host authoritative barrier uses recycle in `step_dt` (x0106).
        snapshots.publish(world.prev.clone(), world.curr.clone());
        world.curr.clear_dirty();
        world.commit_prev_from_curr();
        Ok(errors)
    }

    /// Kinematic / Rapier-shadow barrier: apply patches → (optional reparent) →
    /// publish Prev/Curr → commit. **No** XPBD step, LBVH, or contact collect.
    ///
    /// **Legacy path** (no Sim Arena Carry-Over). See [`Self::tick`].
    ///
    /// Skips publish+clone when there were no patches, no reparent, and
    /// `force_publish` is false (faces unchanged). Pass `force_publish` after
    /// direct tape membership edits (alloc/tombstone) that bypass the patch queue.
    ///
    /// Returns `(patch_errors, published)`.
    pub fn tick_mirror_publish(
        &mut self,
        world: &mut XpbdWorld,
        topo: &mut FlatTopology,
        snapshots: &EpochSnapshotPair,
        force_publish: bool,
    ) -> Result<(Vec<(usize, TapeError)>, bool), BridgeError> {
        let patches = std::mem::take(&mut self.pending);
        let had_patches = !patches.is_empty();
        let errors = world.curr.apply_patches(&patches);

        let mut did_reparent = false;
        if self.parents_dirty {
            self.apply_reparent(topo)?;
            self.parents_dirty = false;
            did_reparent = true;
        }

        xpbd::sync_prev_capacity(world);
        let published = had_patches || did_reparent || force_publish;
        if published {
            snapshots.publish(world.prev.clone(), world.curr.clone());
            world.curr.clear_dirty();
            world.commit_prev_from_curr();
        }
        Ok((errors, published))
    }

    /// Apply pending parents only if bake succeeds; on failure restore prior topology.
    pub fn apply_reparent(&mut self, topo: &mut FlatTopology) -> Result<(), BridgeError> {
        let Some(parents) = self.pending_parents.take() else {
            return topo.rebuild().map_err(BridgeError::Topology);
        };
        let backup = topo.clone();
        topo.parent_of = parents.clone();
        if let Err(e) = topo.rebuild() {
            *topo = backup;
            self.pending_parents = Some(parents);
            return Err(BridgeError::Topology(e));
        }
        Ok(())
    }
}

/// Build a minimal allocated Epoch sheet whose poses match `face` (Phase 1a tests / seed).
///
/// Copies Arena teleport → [`WorldTransformf64::FLAG_TELEPORT`] (x00eb GPU snap).
pub fn epoch_sheet_from_sim_face(face: &SimFace, epoch_id: u64) -> EpochSheet {
    let n = face.slot_count();
    let mut sheet = EpochSheet::with_capacity(n);
    for slot in 0..n as LocalSlotId {
        let h = sheet.alloc_row();
        debug_assert_eq!(h.row_id, slot);
        let pos = face.pos(slot);
        let rot = face.rot(slot);
        let mut xf = WorldTransformf64::identity_at([
            f64::from(pos[0]),
            f64::from(pos[1]),
            f64::from(pos[2]),
        ]);
        xf.rotation = rot;
        xf.set_teleport(face.is_teleport(slot));
        sheet.world_transforms[h.row_id as usize] = xf;
        sheet.readiness[h.row_id as usize] =
            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
    }
    sheet.epoch_id = epoch_id;
    sheet.clear_dirty();
    sheet
}

/// Copy Arena **Work** teleport bits onto sheet [`WorldTransformf64::flags`] (x00eb).
///
/// Pose columns are untouched (Phase 1a / x00dc as-is contract). Call on a
/// **publish clone** so live `world.curr` does not sticky-carry `FLAG_TELEPORT`
/// into the next tick's Prev via `commit_prev_from_curr`.
///
/// Sparse over [`SimArena::this_tick_dirty`] (not O(n) full scan): teleport is
/// only set via `write_teleport` / SimPatch, which always `mark_dirty`. Live
/// publish clones start with flags cleared, so non-dirty rows need no clear pass.
pub fn stamp_teleport_flags_from_arena_work(sheet: &mut EpochSheet, arena: &SimArena) {
    let n = sheet
        .world_transforms
        .len()
        .min(arena.slot_count())
        .min(sheet.readiness.len());
    let work = arena.work();
    for &slot in arena.this_tick_dirty() {
        let i = slot as usize;
        if i >= n {
            continue;
        }
        sheet.world_transforms[i].set_teleport(work.is_teleport(slot));
    }
}

/// x00dc barrier tail: publish owned Epoch sheets, then rotate Arena faces.
///
/// Order (mandatory):
/// 1. [`EpochSnapshotPair::publish`] the caller-owned `prev_sheet` / `curr_sheet`
///    **as-is** — including `epoch_id` (no Arena field rewrite; host live sheet and
///    Ring3 Arc stay aligned). Do not overlay Arena f32 onto them.
/// 2. [`SimArena::rotate_faces`] (Published-leave TELEPORT clear is in-place on the
///    buffer that becomes Prev — Ring3 already holds owned clones).
///
/// Pure-Arena callers should build sheets from faces first
/// ([`epoch_sheet_from_sim_face`], which sets `epoch_id` from Arena epochs); host
/// passes tick-start / end-of-tick sheets with their own `epoch_id`.
pub fn publish_arena_then_rotate(
    arena: &mut SimArena,
    snapshots: &EpochSnapshotPair,
    prev_sheet: EpochSheet,
    curr_sheet: EpochSheet,
) {
    snapshots.publish(prev_sheet, curr_sheet);
    arena.rotate_faces();
}

/// Like [`publish_arena_then_rotate`], but recycles unique prior faces into scratches (x0106).
///
/// Returns recycle-miss count from [`EpochSnapshotPair::publish_recycling`] (`0..=2`).
pub fn publish_arena_then_rotate_recycle(
    arena: &mut SimArena,
    snapshots: &EpochSnapshotPair,
    prev_sheet: EpochSheet,
    curr_sheet: EpochSheet,
    recycle_prev: &mut EpochSheet,
    recycle_curr: &mut EpochSheet,
) -> u32 {
    let misses = snapshots.publish_recycling(prev_sheet, curr_sheet, recycle_prev, recycle_curr);
    arena.rotate_faces();
    misses
}

/// Sync dirty Epoch rows into Arena Work via `write_*` (host / bridge writers).
///
/// Prefer this over raw [`SimArena::work_mut`] so Carry-Over and Published-leave
/// TELEPORT clear stay on the dirty window. This keeps Arena aligned for Carry-Over;
/// it does **not** feed Ring3 (see [`publish_arena_then_rotate`]). f64→f32 is
/// intentional for Arena columns only.
///
/// Returns the number of dirty rows written (x0116 observability).
pub fn sync_dirty_sheet_to_arena_work(arena: &mut SimArena, sheet: &EpochSheet) -> u32 {
    if arena.slot_count() < sheet.len() {
        arena.resize(sheet.len());
    }
    let mut written = 0u32;
    for row in sheet.iter_dirty_rows() {
        let i = row as usize;
        if i >= sheet.world_transforms.len() || i >= arena.slot_count() {
            continue;
        }
        let xf = &sheet.world_transforms[i];
        arena.write_pos(
            row,
            xf.position[0] as f32,
            xf.position[1] as f32,
            xf.position[2] as f32,
        );
        arena.write_rot(
            row,
            xf.rotation[0],
            xf.rotation[1],
            xf.rotation[2],
            xf.rotation[3],
        );
        written = written.saturating_add(1);
    }
    written
}

/// Seed every allocated sheet row onto all Arena faces (host bootstrap; not a tick writer).
pub fn seed_arena_from_sheet(arena: &mut SimArena, sheet: &EpochSheet) {
    if arena.slot_count() < sheet.len() {
        arena.resize(sheet.len());
    }
    for row in sheet.iter_active_rows() {
        let i = row as usize;
        if i >= sheet.world_transforms.len() || i >= arena.slot_count() {
            continue;
        }
        let xf = &sheet.world_transforms[i];
        arena.seed_slot(
            row,
            xf.position[0] as f32,
            xf.position[1] as f32,
            xf.position[2] as f32,
            xf.rotation,
        );
    }
}

#[cfg(test)]
mod tests;
