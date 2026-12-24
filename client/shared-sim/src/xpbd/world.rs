//! XPBD simulation world state, inertial prediction, sleeping, dirty extraction, and Prev/Curr sync.

use crate::spatial::FlatLbvh;
use crate::tape::{EpochHotGrowCounter, EpochSheet, ReadinessMask, XpbdConstraintRow};

/// Dual-buffered simulation state.
#[derive(Clone, Debug, Default)]
pub struct XpbdWorld {
    pub prev: EpochSheet,
    pub curr: EpochSheet,
    pub gravity: [f64; 3],
    pub substeps: u32,
    pub sleep_epsilon: f32,
    /// Hot-path Vec backing grows this tick (x0106).
    pub hot_grows: EpochHotGrowCounter,
    /// Reused across substeps (not part of the published face).
    pub(super) constraint_scratch: Vec<XpbdConstraintRow>,
    pub(super) sub_prev_scratch: Vec<[f64; 3]>,
    pub(super) x_before_scratch: Vec<[f64; 3]>,
    /// Reused active-row index list (predict / sleep).
    pub(super) active_rows_scratch: Vec<u32>,
    /// Constraint coloring: per-node epoch stamp (replaces per-batch HashSet).
    pub(super) color_mark: Vec<u32>,
    pub(super) color_epoch: u32,
    pub(super) color_remaining: Vec<XpbdConstraintRow>,
    pub(super) color_batch_scratch: Vec<XpbdConstraintRow>,
    pub(super) color_rest_scratch: Vec<XpbdConstraintRow>,
    /// Flat LBVH scratch: rebuild once per tick, refit on later substeps (x00d8).
    pub(super) lbvh_scratch: FlatLbvh,
}

impl XpbdWorld {
    pub fn new(capacity: usize) -> Self {
        Self {
            prev: EpochSheet::with_capacity(capacity),
            curr: EpochSheet::with_capacity(capacity),
            gravity: [0.0, -9.81, 0.0],
            substeps: 4,
            sleep_epsilon: 1e-4,
            hot_grows: EpochHotGrowCounter::default(),
            constraint_scratch: Vec::new(),
            sub_prev_scratch: Vec::with_capacity(capacity),
            x_before_scratch: Vec::with_capacity(capacity),
            active_rows_scratch: Vec::with_capacity(capacity),
            color_mark: Vec::new(),
            color_epoch: 0,
            color_remaining: Vec::new(),
            color_batch_scratch: Vec::new(),
            color_rest_scratch: Vec::new(),
            lbvh_scratch: FlatLbvh::default(),
        }
    }

    /// Mirror curr into prev after a committed tick (call after solve).
    ///
    /// Uses [`EpochSheet::clone_columns_from`] so Prev Vec capacity is reused (x0106).
    pub fn commit_prev_from_curr(&mut self) {
        // Split borrows: clone into prev from curr while counting on hot_grows.
        let XpbdWorld {
            prev,
            curr,
            hot_grows,
            ..
        } = self;
        prev.clone_columns_from(curr, hot_grows);
    }

    /// Test access to LBVH scratch counters / tree (x00d8).
    #[cfg(test)]
    pub fn lbvh_scratch_for_test(&mut self) -> &mut FlatLbvh {
        &mut self.lbvh_scratch
    }

    /// Rebuild or refit the internal LBVH over `self.curr` and collect overlapping collider
    /// row pairs matching `keep` into `out` (reusing LBVH scratch buffers for zero-alloc steady ticks · s-1112).
    pub fn collect_lbvh_overlap_pairs_matching_into(
        &mut self,
        bounds: crate::spatial::SceneBounds,
        mut keep: impl FnMut(&EpochSheet, u32, u32) -> bool,
        out: &mut Vec<(u32, u32)>,
        max_pairs: usize,
    ) {
        out.clear();
        if !self.lbvh_scratch.refit_from_sheet(&self.curr) {
            self.lbvh_scratch.rebuild_from_sheet(&self.curr, bounds);
        }
        self.lbvh_scratch
            .collect_overlap_pairs_into(&mut self.hot_grows);
        for &(a, b) in self.lbvh_scratch.overlap_pairs() {
            if out.len() >= max_pairs {
                break;
            }
            if !keep(&self.curr, a, b) {
                continue;
            }
            out.push((a, b));
        }
    }
}

fn refill_active_rows(world: &mut XpbdWorld) {
    let before_cap = world.active_rows_scratch.capacity();
    world.active_rows_scratch.clear();
    world
        .active_rows_scratch
        .extend(world.curr.iter_active_rows());
    if world.active_rows_scratch.capacity() > before_cap {
        world.hot_grows.record_grow();
    }
}

/// Inertial predict:
/// `Curr = Curr + (Curr - sub_prev_scratch) * clamp(1 - linear_damping * dt, 0, 1) + g * gravity_scale * dt²`
/// (s-789: per-body `gravity_scale` and `linear_damping` [1/s]; default `(1.0, 0.0)` is bit-identical).
///
/// Reads [`XpbdWorld::sub_prev_scratch`] (position at start of this substep).
pub fn predict_integrate(world: &mut XpbdWorld, dt: f64) {
    let dt2 = dt * dt;
    refill_active_rows(world);
    let g = world.gravity;
    for i in 0..world.active_rows_scratch.len() {
        let row = world.active_rows_scratch[i];
        let idx = row as usize;
        if idx >= world.curr.len() || idx >= world.sub_prev_scratch.len() {
            continue;
        }
        let mask = world.curr.readiness[idx];
        if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::SLEEPING) {
            continue;
        }
        if mask.contains(ReadinessMask::GRABBED) {
            continue;
        }
        let inv_mass = world.curr.world_transforms[idx].inv_mass;
        if inv_mass == 0.0 {
            continue;
        }
        let gravity_scale = f64::from(
            world
                .curr
                .gravity_scale
                .get(idx)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE)
                .clamp(
                    crate::scene_store::RIGID_BODY_GRAVITY_SCALE_MIN,
                    crate::scene_store::RIGID_BODY_GRAVITY_SCALE_MAX,
                ),
        );
        let linear_damping = f64::from(
            world
                .curr
                .linear_damping
                .get(idx)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING)
                .clamp(
                    crate::scene_store::RIGID_BODY_LINEAR_DAMPING_MIN,
                    crate::scene_store::RIGID_BODY_LINEAR_DAMPING_MAX,
                ),
        );
        let damp = if linear_damping > 0.0 {
            (1.0 - linear_damping * dt).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let curr = world.curr.world_transforms[idx].position;
        let prev = world.sub_prev_scratch[idx];
        let mut next = [
            curr[0] + (curr[0] - prev[0]) * damp + g[0] * gravity_scale * dt2,
            curr[1] + (curr[1] - prev[1]) * damp + g[1] * gravity_scale * dt2,
            curr[2] + (curr[2] - prev[2]) * damp + g[2] * gravity_scale * dt2,
        ];
        if !next.iter().all(|v| v.is_finite()) {
            next = curr;
        }
        let mut xf = world.curr.world_transforms[idx];
        xf.frame_delta_xyz = [
            (next[0] - curr[0]) as f32,
            (next[1] - curr[1]) as f32,
            (next[2] - curr[2]) as f32,
        ];
        xf.position = next;
        let _ = world.curr.set_transform(row, xf);
    }
}

/// Sleep nearly-static dynamic bodies; wake on Grab or large delta.
pub fn update_sleeping(world: &mut XpbdWorld) {
    let n = world.curr.len().min(world.prev.len());
    let eps2 = (world.sleep_epsilon as f64) * (world.sleep_epsilon as f64);
    refill_active_rows(world);
    for i in 0..world.active_rows_scratch.len() {
        let row = world.active_rows_scratch[i];
        let idx = row as usize;
        if idx >= n {
            continue;
        }
        let mut mask = world.curr.readiness[idx];
        if !mask.is_ready(ReadinessMask::DYNAMIC) {
            continue;
        }
        if mask.contains(ReadinessMask::GRABBED) {
            mask = mask.without_bits(ReadinessMask::SLEEPING);
            world.curr.readiness[idx] = mask;
            world.curr.mark_dirty(row);
            continue;
        }
        let c = world.curr.world_transforms[idx].position;
        let p = world.prev.world_transforms[idx].position;
        let d2 = (c[0] - p[0]).powi(2) + (c[1] - p[1]).powi(2) + (c[2] - p[2]).powi(2);
        if d2 < eps2 {
            mask = mask.with_bits(ReadinessMask::SLEEPING);
        } else {
            mask = mask.without_bits(ReadinessMask::SLEEPING);
            world.curr.mark_dirty(row);
        }
        world.curr.readiness[idx] = mask;
    }
}

/// Extract dirty row transforms for network publish (API only).
#[derive(Clone, Debug)]
pub struct TransformDelta {
    pub row_id: u32,
    pub position: [f64; 3],
    pub rotation: [f32; 4],
}

/// Extract dirty transforms. Prefer the **published** Curr Arc from
/// [`crate::bridge::EpochSnapshotPair::load_curr`] after a tick — live `world.curr`
/// is cleared of dirty bits at the end of [`crate::bridge::FrameBridge::tick`].
pub fn extract_dirty_deltas(sheet: &EpochSheet) -> Vec<TransformDelta> {
    let mut out = Vec::new();
    for row in sheet.iter_dirty_rows() {
        let idx = row as usize;
        if idx >= sheet.world_transforms.len() {
            continue;
        }
        if sheet.readiness[idx].contains(ReadinessMask::SLEEPING) {
            continue;
        }
        let xf = &sheet.world_transforms[idx];
        out.push(TransformDelta {
            row_id: row,
            position: xf.position,
            rotation: xf.rotation,
        });
    }
    out
}

/// Align Prev to Curr for ABA-safe Verlet.
///
/// Copy Curr → Prev when:
/// - generation mismatch (freelist reuse), or
/// - Prev slot is TOMBSTONE / inactive while Curr is live (newly appended gen=0 pads,
///   both gens are 0 so mismatch alone is not enough).
///
/// Uses [`EpochSheet::ensure_len_append`] (never freelist) so Prev growth cannot loop.
pub fn sync_prev_capacity(world: &mut XpbdWorld) {
    world.prev.ensure_len_append(world.curr.len());
    for i in 0..world.curr.len() {
        let row = i as u32;
        let prev_gen = world.prev.generation(row).unwrap_or(0);
        let curr_gen = world.curr.generation(row).unwrap_or(0);
        let prev_tomb = world.prev.readiness[i].contains(ReadinessMask::TOMBSTONE);
        let curr_live = !world.curr.readiness[i].contains(ReadinessMask::TOMBSTONE);
        if prev_gen != curr_gen || (prev_tomb && curr_live) {
            world.prev.copy_row_from(row, &world.curr, row);
        }
    }
}
