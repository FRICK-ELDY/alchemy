//! Native XPBD solver over EpochPrev / EpochCurr tapes.
//!
//! Guarantees: position-based constraints (no force blow-up); Grab via GRABBED bit;
//! sleeping / dirty bitsets for sparse work; finite gate on writes;
//! with `bounds: Some`, LBVH **rebuild on substep 0** then **refit** (x00d8);
//! hot-path sheet/scratch Vec reuse via [`EpochHotGrowCounter`] (x0106) — capacity-stable
//! ticks record **0** backing grows for the **counted** set: sheet `clone_columns_from`,
//! `active_rows` / constraint / color / overlap / sub_prev / x_before / grab rows / topo
//! color batch buffers. LBVH `nodes`/radix/level scratch is **out of scope** (x00d8 reuse;
//! not fed into `hot_grows`).
//! Non-guarantees: full-body IK UX; Zenoh delta publish; Dual-AST Kernel;
//! Grab-vs-contact priority under heavy overlap (sensor exclusion is best-effort);
//! GlobalAlloc / full-heap zero; client ingest clones; LBVH tree buffer grows.
//!
//! Safety: `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::spatial::FlatLbvh;
use crate::tape::{
    ColliderShape, EpochHotGrowCounter, EpochSheet, ReadinessMask, XpbdConstraintRow,
};
use crate::topology::FlatTopology;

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
    constraint_scratch: Vec<XpbdConstraintRow>,
    sub_prev_scratch: Vec<[f64; 3]>,
    x_before_scratch: Vec<[f64; 3]>,
    /// Reused active-row index list (predict / sleep).
    active_rows_scratch: Vec<u32>,
    /// Constraint coloring: per-node epoch stamp (replaces per-batch HashSet).
    color_mark: Vec<u32>,
    color_epoch: u32,
    color_remaining: Vec<XpbdConstraintRow>,
    color_batch_scratch: Vec<XpbdConstraintRow>,
    color_rest_scratch: Vec<XpbdConstraintRow>,
    /// Flat LBVH scratch: rebuild once per tick, refit on later substeps (x00d8).
    lbvh_scratch: FlatLbvh,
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

/// Graph-color constraints so each batch has disjoint node endpoints.
///
/// Uses epoch-stamped marks on [`XpbdWorld`] (no per-batch `HashSet`) (x0106).
pub fn color_constraints(
    world: &mut XpbdWorld,
    constraints: &[XpbdConstraintRow],
    topo: &mut FlatTopology,
) {
    let mut max_node = 0u32;
    for c in constraints {
        max_node = max_node.max(c.node_a);
        if c.node_b != u32::MAX {
            max_node = max_node.max(c.node_b);
        }
    }
    let need = (max_node as usize).saturating_add(1);
    if world.color_mark.len() < need {
        world
            .hot_grows
            .note_reserve(world.color_mark.capacity(), need);
        world.color_mark.resize(need, 0);
    }

    world
        .hot_grows
        .note_reserve(world.color_remaining.capacity(), constraints.len());
    world.color_remaining.clear();
    world.color_remaining.extend_from_slice(constraints);

    topo.constraint_color_batches.clear();
    topo.color_batch_offsets.clear();
    {
        let off_before = topo.color_batch_offsets.capacity();
        topo.color_batch_offsets.push(0);
        world
            .hot_grows
            .note_capacity_change(off_before, topo.color_batch_offsets.capacity());
    }

    while !world.color_remaining.is_empty() {
        world.color_epoch = world.color_epoch.wrapping_add(1);
        if world.color_epoch == 0 {
            world.color_mark.fill(0);
            world.color_epoch = 1;
        }
        let epoch = world.color_epoch;
        world.color_batch_scratch.clear();
        world.color_rest_scratch.clear();
        // Count actual capacity growth after pushes (not speculative n_rem — avoids
        // false positives when one side stays within capacity).
        let batch_before = world.color_batch_scratch.capacity();
        let rest_before = world.color_rest_scratch.capacity();
        for &c in &world.color_remaining {
            let conflict = world.color_mark[c.node_a as usize] == epoch
                || (c.node_b != u32::MAX && world.color_mark[c.node_b as usize] == epoch);
            if conflict {
                world.color_rest_scratch.push(c);
            } else {
                world.color_mark[c.node_a as usize] = epoch;
                if c.node_b != u32::MAX {
                    world.color_mark[c.node_b as usize] = epoch;
                }
                world.color_batch_scratch.push(c);
            }
        }
        world
            .hot_grows
            .note_capacity_change(batch_before, world.color_batch_scratch.capacity());
        world
            .hot_grows
            .note_capacity_change(rest_before, world.color_rest_scratch.capacity());
        let before_cap = topo.constraint_color_batches.capacity();
        topo.constraint_color_batches
            .extend_from_slice(&world.color_batch_scratch);
        world
            .hot_grows
            .note_capacity_change(before_cap, topo.constraint_color_batches.capacity());
        let off_before = topo.color_batch_offsets.capacity();
        topo.color_batch_offsets
            .push(topo.constraint_color_batches.len() as u32);
        world
            .hot_grows
            .note_capacity_change(off_before, topo.color_batch_offsets.capacity());
        std::mem::swap(&mut world.color_remaining, &mut world.color_rest_scratch);
    }
}

/// Solve distance constraints (hard + soft via compliance) one batch color at a time.
pub fn solve_distance_batches(
    sheet: &mut EpochSheet,
    topo: &FlatTopology,
    grab_targets: &[(u32, [f64; 3])],
    dt: f64,
) {
    let alpha_scale = if dt > 0.0 { 1.0 / (dt * dt) } else { 0.0 };
    for bi in 0..topo.color_batch_offsets.len().saturating_sub(1) {
        let start = topo.color_batch_offsets[bi] as usize;
        let end = topo.color_batch_offsets[bi + 1] as usize;
        for c in &topo.constraint_color_batches[start..end] {
            solve_one(sheet, c, grab_targets, alpha_scale);
        }
    }
}

fn solve_one(
    sheet: &mut EpochSheet,
    c: &XpbdConstraintRow,
    grab_targets: &[(u32, [f64; 3])],
    alpha_scale: f64,
) {
    let a = c.node_a as usize;
    if a >= sheet.world_transforms.len() {
        return;
    }
    let off_a = [
        c.anchor_offset_a[0] as f64,
        c.anchor_offset_a[1] as f64,
        c.anchor_offset_a[2] as f64,
    ];
    if c.node_b == u32::MAX {
        // World / Grab anchor: drive node_a so (position + anchor_offset_a) → target.
        let target = grab_targets
            .iter()
            .find(|(row, _)| *row == c.node_a)
            .map(|(_, p)| *p);
        let Some(target) = target else {
            return;
        };
        let desired = [
            target[0] - off_a[0],
            target[1] - off_a[1],
            target[2] - off_a[2],
        ];
        let mut xf = sheet.world_transforms[a];
        // Static / Kinematic grabbable bodies (s-788: `Collider + Grabbable` without `Dynamic`
        // `RigidBody`) have `inv_mass == 0.0` so gravity never pulls them, yet must still follow
        // an active `GRABBED` anchor while held. Non-grabbed world pin constraints keep `inv_mass == 0.0`
        // immovable.
        let is_grabbed = sheet.readiness[a].contains(ReadinessMask::GRABBED);
        if xf.inv_mass == 0.0 && !is_grabbed {
            return;
        }
        let compliance = c.compliance as f64;
        if compliance <= 0.0 {
            xf.position = desired;
        } else {
            let alpha = compliance * alpha_scale;
            let w = 1.0 / (1.0 + alpha);
            xf.position = [
                xf.position[0] + (desired[0] - xf.position[0]) * w,
                xf.position[1] + (desired[1] - xf.position[1]) * w,
                xf.position[2] + (desired[2] - xf.position[2]) * w,
            ];
        }
        if xf.is_finite() {
            let _ = sheet.set_transform(c.node_a, xf);
            sheet.mark_dirty(c.node_a);
        }
        return;
    }

    let b = c.node_b as usize;
    if b >= sheet.world_transforms.len() {
        return;
    }
    let off_b = [
        c.anchor_offset_b[0] as f64,
        c.anchor_offset_b[1] as f64,
        c.anchor_offset_b[2] as f64,
    ];
    let ba = sheet.world_transforms[a].position;
    let bb = sheet.world_transforms[b].position;
    let pa = [ba[0] + off_a[0], ba[1] + off_a[1], ba[2] + off_a[2]];
    let pb = [bb[0] + off_b[0], bb[1] + off_b[1], bb[2] + off_b[2]];
    let wa = sheet.world_transforms[a].inv_mass;
    let wb = sheet.world_transforms[b].inv_mass;
    if wa + wb == 0.0 {
        return;
    }
    let mut d = [pa[0] - pb[0], pa[1] - pb[1], pa[2] - pb[2]];
    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if dist < 1e-12 {
        d = [1.0, 0.0, 0.0];
    } else {
        d = [d[0] / dist, d[1] / dist, d[2] / dist];
    }
    let rest = c.target_distance as f64;
    let c_err = dist - rest;
    // Inequality contact: only push apart when penetrating (dist < rest).
    // Equality joints / springs still attract when too far.
    if c.is_inequality() && c_err >= 0.0 {
        return;
    }
    let alpha = (c.compliance as f64) * alpha_scale;
    let denom = wa + wb + alpha;
    if denom == 0.0 {
        return;
    }
    let lambda = -c_err / denom;
    let corr = [d[0] * lambda, d[1] * lambda, d[2] * lambda];
    if wa > 0.0 {
        let mut xa = sheet.world_transforms[a];
        xa.position = [
            xa.position[0] + corr[0] * wa,
            xa.position[1] + corr[1] * wa,
            xa.position[2] + corr[2] * wa,
        ];
        if xa.is_finite() {
            let _ = sheet.set_transform(c.node_a, xa);
            sheet.mark_dirty(c.node_a);
        }
    }
    if wb > 0.0 {
        let mut xb = sheet.world_transforms[b];
        xb.position = [
            xb.position[0] - corr[0] * wb,
            xb.position[1] - corr[1] * wb,
            xb.position[2] - corr[2] * wb,
        ];
        if xb.is_finite() {
            let _ = sheet.set_transform(c.node_b, xb);
            sheet.mark_dirty(c.node_b);
        }
    }
    let _ = c.damping; // reserved for velocity-level damping on soft constraints
}

/// Build Grab constraints for rows with GRABBED bit (extends `out`).
pub fn grab_constraint_rows_into(
    sheet: &EpochSheet,
    out: &mut Vec<XpbdConstraintRow>,
    grows: &mut EpochHotGrowCounter,
) {
    for row in sheet.iter_active_rows() {
        let idx = row as usize;
        if sheet.readiness[idx].contains(ReadinessMask::GRABBED) {
            let before = out.capacity();
            out.push(XpbdConstraintRow {
                node_a: row,
                node_b: u32::MAX,
                ..Default::default()
            });
            grows.note_capacity_change(before, out.capacity());
        }
    }
}

/// Convert overlapping pairs into inequality non-penetration constraints (extends `out`).
///
/// Separated bodies (`dist >= ra+rb`) are not pulled together (x00a8).
///
/// Pair filter (x00ad follow-up): a row participates if it is **DYNAMIC**, or a
/// **static BOX** (world geometry). Non-DYNAMIC spheres (host `user_root` sensors)
/// do **not** emit contacts — they must not shove dynamics on proximity.
pub fn contact_constraints_from_lbvh_into(
    sheet: &EpochSheet,
    lbvh: &mut FlatLbvh,
    out: &mut Vec<XpbdConstraintRow>,
    grows: &mut EpochHotGrowCounter,
) {
    lbvh.collect_overlap_pairs_into(grows);
    for &(a, b) in lbvh.overlap_pairs() {
        if !row_emits_body_contact(sheet, a) || !row_emits_body_contact(sheet, b) {
            continue;
        }
        let ia = a as usize;
        let ib = b as usize;
        let ra = collider_radius_estimate(&sheet.colliders[ia]);
        let rb = collider_radius_estimate(&sheet.colliders[ib]);
        let before_cap = out.capacity();
        out.push(XpbdConstraintRow {
            node_a: a,
            node_b: b,
            target_distance: ra + rb,
            flags: XpbdConstraintRow::FLAG_INEQUALITY,
            ..Default::default()
        });
        if out.capacity() > before_cap {
            grows.record_grow();
        }
    }
}

#[inline]
fn row_emits_body_contact(sheet: &EpochSheet, row: u32) -> bool {
    let idx = row as usize;
    if idx >= sheet.len() {
        return false;
    }
    let mask = sheet.readiness[idx];
    if !mask.is_ready(ReadinessMask::COLLIDER) {
        return false;
    }
    if mask.is_ready(ReadinessMask::DYNAMIC) {
        return true;
    }
    // Fixed world boxes (inv_mass typically 0, no DYNAMIC bit).
    sheet.colliders[idx].shape_type == ColliderShape::BOX
}

fn collider_radius_estimate(shape: &ColliderShape) -> f32 {
    match shape.shape_type {
        ColliderShape::SPHERE => shape.extents[0],
        ColliderShape::CAPSULE => shape.extents[0] + shape.extents[1],
        ColliderShape::BOX => {
            let e = shape.extents;
            (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt()
        }
        _ => shape.extents[0],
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

/// One XPBD tick: predict → color → solve (grab + contacts + user constraints) → sleep.
///
/// Does **not** commit Prev←Curr. Caller must publish for Ring3 (legacy
/// `EpochSnapshotPair::publish`, or x00dc [`crate::bridge::publish_arena_then_rotate`]
/// after syncing dirty rows into [`crate::sim_arena::SimArena`]), then
/// [`XpbdWorld::commit_prev_from_curr`] so next tick's velocity uses end-of-frame Curr.
///
/// Frame `world.prev` stays at start-of-tick for publish. Substep Verlet uses a scratch
/// `sub_prev` advanced after each substep so gravity is not re-applied against the frame start.
///
/// When `bounds` is `Some`, rebuilds Flat LBVH on the first substep then refits
/// (topology-fixed AABB update) on later substeps so contacts track motion (x00d8).
pub fn step(
    world: &mut XpbdWorld,
    topo: &mut FlatTopology,
    user_constraints: &[XpbdConstraintRow],
    grab_targets: &[(u32, [f64; 3])],
    bounds: Option<crate::spatial::SceneBounds>,
    dt: f64,
) {
    let sub_dt = dt / world.substeps.max(1) as f64;
    // Substep Verlet x_old — starts as frame Prev (usually == Curr after sync).
    // Frame `world.prev` stays start-of-tick for Ring3 publish.
    let n = world.curr.len();
    {
        let before = world.sub_prev_scratch.capacity();
        world.hot_grows.note_reserve(before, n);
        world.sub_prev_scratch.resize(n, [0.0; 3]);
        for i in 0..n {
            world.sub_prev_scratch[i] = if i < world.prev.len() {
                world.prev.world_transforms[i].position
            } else {
                world.curr.world_transforms[i].position
            };
        }
    }
    {
        let before = world.x_before_scratch.capacity();
        world.hot_grows.note_reserve(before, n);
        world.x_before_scratch.resize(n, [0.0; 3]);
    }
    for substep_i in 0..world.substeps.max(1) {
        let n = world.curr.len();
        if world.x_before_scratch.len() < n {
            world
                .hot_grows
                .note_reserve(world.x_before_scratch.capacity(), n);
            world.x_before_scratch.resize(n, [0.0; 3]);
        }
        if world.sub_prev_scratch.len() < n {
            world
                .hot_grows
                .note_reserve(world.sub_prev_scratch.capacity(), n);
            let start = world.sub_prev_scratch.len();
            world.sub_prev_scratch.resize(n, [0.0; 3]);
            for i in start..n {
                world.sub_prev_scratch[i] = world.curr.world_transforms[i].position;
            }
        }
        for (i, xf) in world.curr.world_transforms.iter().enumerate() {
            world.x_before_scratch[i] = xf.position;
        }
        predict_integrate(world, sub_dt);
        {
            let before = world.constraint_scratch.capacity();
            world.constraint_scratch.clear();
            world.constraint_scratch.extend_from_slice(user_constraints);
            if world.constraint_scratch.capacity() > before {
                world.hot_grows.record_grow();
            }
        }
        {
            let XpbdWorld {
                curr,
                constraint_scratch,
                hot_grows,
                ..
            } = world;
            grab_constraint_rows_into(curr, constraint_scratch, hot_grows);
        }
        if let Some(b) = bounds {
            if substep_i == 0 || !world.lbvh_scratch.refit_from_sheet(&world.curr) {
                world.lbvh_scratch.rebuild_from_sheet(&world.curr, b);
            }
            let XpbdWorld {
                curr,
                lbvh_scratch,
                constraint_scratch,
                hot_grows,
                ..
            } = world;
            contact_constraints_from_lbvh_into(curr, lbvh_scratch, constraint_scratch, hot_grows);
        }
        // color_constraints borrows world scratches + constraint_scratch contents.
        // Split: take constraints list, color, put back.
        let constraints = std::mem::take(&mut world.constraint_scratch);
        color_constraints(world, &constraints, topo);
        world.constraint_scratch = constraints;
        solve_distance_batches(&mut world.curr, topo, grab_targets, sub_dt);
        // Classic Verlet: x_old ← pre-predict Curr (not post-solve).
        std::mem::swap(&mut world.sub_prev_scratch, &mut world.x_before_scratch);
    }
    update_sleeping(world);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial::{FlatLbvh, SceneBounds};
    use crate::tape::WorldTransformf64;
    use crate::topology::validate_color_batches;

    fn dynamic_at(sheet: &mut EpochSheet, pos: [f64; 3]) -> u32 {
        let h = sheet.alloc_row();
        let mut xf = WorldTransformf64::identity_at(pos);
        xf.inv_mass = 1.0;
        sheet.set_transform(h.row_id, xf).unwrap();
        sheet.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC | ReadinessMask::TRANSFORM,
        );
        h.row_id
    }

    #[test]
    fn free_fall_moves_down_static_stays() {
        let mut world = XpbdWorld::new(2);
        let dyn_row = dynamic_at(&mut world.curr, [0.0, 10.0, 0.0]);
        let static_row = {
            let h = world.curr.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
            xf.inv_mass = 0.0;
            world.curr.set_transform(h.row_id, xf).unwrap();
            world.curr.readiness[h.row_id as usize] =
                ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
            h.row_id
        };
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        world.sub_prev_scratch = world
            .prev
            .world_transforms
            .iter()
            .map(|t| t.position)
            .collect();
        predict_integrate(&mut world, 1.0 / 60.0);
        assert!(world.curr.world_transforms[dyn_row as usize].position[1] < 10.0);
        assert_eq!(
            world.curr.world_transforms[static_row as usize].position,
            [0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn sync_prev_does_not_loop_when_prev_has_freelist() {
        let mut world = XpbdWorld::new(2);
        let a = world.prev.alloc_row();
        world.prev.tombstone(a).unwrap();
        // Curr longer than Prev occupied slots but Prev free_list non-empty.
        let _ = world.curr.alloc_row();
        let _ = world.curr.alloc_row();
        sync_prev_capacity(&mut world);
        assert_eq!(world.prev.len(), world.curr.len());
    }

    #[test]
    fn sync_prev_resets_aba_generation_mismatch() {
        let mut world = XpbdWorld::new(1);
        let old = world.curr.alloc_row();
        world
            .curr
            .set_transform(old.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
            .unwrap();
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        world.curr.tombstone(old).unwrap();
        let neu = world.curr.alloc_row();
        assert_eq!(neu.row_id, old.row_id);
        world
            .curr
            .set_transform(neu.row_id, WorldTransformf64::identity_at([9.0, 9.0, 9.0]))
            .unwrap();
        // Without sync, prev still has [1,2,3] at same row_id → false velocity.
        sync_prev_capacity(&mut world);
        assert_eq!(
            world.prev.world_transforms[neu.row_id as usize].position,
            [9.0, 9.0, 9.0]
        );
        assert_eq!(
            world.prev.generation(neu.row_id),
            world.curr.generation(neu.row_id)
        );
    }

    #[test]
    fn sync_prev_copies_appended_gen0_live_over_tombstone_pad() {
        let mut world = XpbdWorld::new(0);
        // Curr grows with a live gen=0 row; Prev pad from ensure_len is also gen=0 TOMBSTONE.
        let h = world.curr.alloc_row();
        world
            .curr
            .set_transform(h.row_id, WorldTransformf64::identity_at([3.0, 4.0, 5.0]))
            .unwrap();
        world.curr.readiness[h.row_id as usize] =
            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
        sync_prev_capacity(&mut world);
        assert_eq!(
            world.prev.world_transforms[h.row_id as usize].position,
            [3.0, 4.0, 5.0]
        );
        assert!(!world.prev.readiness[h.row_id as usize].contains(ReadinessMask::TOMBSTONE));
    }

    #[test]
    fn multi_substep_fall_matches_single_order() {
        let mut one = XpbdWorld::new(1);
        let mut four = XpbdWorld::new(1);
        one.substeps = 1;
        four.substeps = 4;
        for w in [&mut one, &mut four] {
            let _ = dynamic_at(&mut w.curr, [0.0, 10.0, 0.0]);
            sync_prev_capacity(w);
            w.prev = w.curr.clone();
        }
        let mut topo = FlatTopology::default();
        let dt = 1.0 / 60.0;
        step(&mut one, &mut topo, &[], &[], None, dt);
        step(&mut four, &mut topo, &[], &[], None, dt);
        let drop1 = 10.0 - one.curr.world_transforms[0].position[1];
        let drop4 = 10.0 - four.curr.world_transforms[0].position[1];
        assert!(drop1 > 0.0 && drop4 > 0.0);
        // Must not explode (~4×) nor collapse to ~1/n (solve-after sub_prev=curr bug).
        let ratio = drop4 / drop1;
        assert!(
            (0.5..=2.0).contains(&ratio),
            "4-substep/1-substep drop ratio {ratio} (drop1={drop1} drop4={drop4})"
        );
    }

    #[test]
    fn hard_distance_converges() {
        let mut world = XpbdWorld::new(2);
        let a = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
        let b = dynamic_at(&mut world.curr, [2.0, 0.0, 0.0]);
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        let mut topo = FlatTopology::default();
        let constraints = [XpbdConstraintRow {
            node_a: a,
            node_b: b,
            target_distance: 1.0,
            ..Default::default()
        }];
        color_constraints(&mut world, &constraints, &mut topo);
        assert!(validate_color_batches(&topo));
        for _ in 0..20 {
            solve_distance_batches(&mut world.curr, &topo, &[], 1.0 / 60.0);
        }
        let pa = world.curr.world_transforms[a as usize].position;
        let pb = world.curr.world_transforms[b as usize].position;
        let dist =
            ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
        assert!((dist - 1.0).abs() < 1e-3, "dist={dist}");
        assert!(dist.is_finite());
    }

    #[test]
    fn coloring_chain_and_star_disjoint() {
        let mut world = XpbdWorld::new(4);
        let mut topo = FlatTopology::default();
        // chain 0-1, 1-2, 2-3
        let chain = [
            XpbdConstraintRow {
                node_a: 0,
                node_b: 1,
                ..Default::default()
            },
            XpbdConstraintRow {
                node_a: 1,
                node_b: 2,
                ..Default::default()
            },
            XpbdConstraintRow {
                node_a: 2,
                node_b: 3,
                ..Default::default()
            },
        ];
        color_constraints(&mut world, &chain, &mut topo);
        assert!(validate_color_batches(&topo));
        // star: 0-1, 0-2, 0-3 → each own color
        color_constraints(
            &mut world,
            &[
                XpbdConstraintRow {
                    node_a: 0,
                    node_b: 1,
                    ..Default::default()
                },
                XpbdConstraintRow {
                    node_a: 0,
                    node_b: 2,
                    ..Default::default()
                },
                XpbdConstraintRow {
                    node_a: 0,
                    node_b: 3,
                    ..Default::default()
                },
            ],
            &mut topo,
        );
        assert!(validate_color_batches(&topo));
        assert!(topo.color_batch_offsets.len() >= 4); // 3 batches + terminal offset
    }

    #[test]
    fn grab_follows_target_then_releases() {
        let mut world = XpbdWorld::new(1);
        let row = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
        world.curr.readiness[row as usize] =
            world.curr.readiness[row as usize].with_bits(ReadinessMask::GRABBED);
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        let mut topo = FlatTopology::default();
        let mut grabs = Vec::new();
        grab_constraint_rows_into(&world.curr, &mut grabs, &mut world.hot_grows);
        color_constraints(&mut world, &grabs, &mut topo);
        solve_distance_batches(
            &mut world.curr,
            &topo,
            &[(row, [5.0, 1.0, 2.0])],
            1.0 / 60.0,
        );
        assert_eq!(
            world.curr.world_transforms[row as usize].position,
            [5.0, 1.0, 2.0]
        );
        world.curr.readiness[row as usize] =
            world.curr.readiness[row as usize].without_bits(ReadinessMask::GRABBED);
        assert!(!world.curr.readiness[row as usize].contains(ReadinessMask::GRABBED));
    }

    #[test]
    fn contact_keeps_sphere_above_floor_estimate() {
        let mut world = XpbdWorld::new(2);
        let ball = dynamic_at(&mut world.curr, [0.0, 0.4, 0.0]);
        let floor = {
            let h = world.curr.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.0, -1.0, 0.0]);
            xf.inv_mass = 0.0;
            world.curr.set_transform(h.row_id, xf).unwrap();
            world.curr.colliders[h.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::BOX,
                extents: [5.0, 1.0, 5.0],
            };
            world.curr.readiness[h.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER | ReadinessMask::TRANSFORM,
            );
            h.row_id
        };
        world.curr.colliders[ball as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.5, 0.0, 0.0],
        };
        world.curr.readiness[ball as usize] =
            world.curr.readiness[ball as usize].with_bits(ReadinessMask::COLLIDER);
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        let mut tree = FlatLbvh::build_from_sheet(&world.curr, SceneBounds::default());
        let mut topo = FlatTopology::default();
        let mut contacts = Vec::new();
        contact_constraints_from_lbvh_into(
            &world.curr,
            &mut tree,
            &mut contacts,
            &mut world.hot_grows,
        );
        color_constraints(&mut world, &contacts, &mut topo);
        for _ in 0..30 {
            solve_distance_batches(&mut world.curr, &topo, &[], 1.0 / 60.0);
        }
        let y = world.curr.world_transforms[ball as usize].position[1];
        let floor_y = world.curr.world_transforms[floor as usize].position[1];
        // radius estimate separation should push ball up relative to deep overlap
        assert!(y.is_finite());
        assert!(y > floor_y);
    }

    #[test]
    fn contact_never_attracts() {
        // Two spheres far apart with an inequality contact at rest=1 must not pull together.
        let mut world = XpbdWorld::new(2);
        let a = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
        let b = dynamic_at(&mut world.curr, [5.0, 0.0, 0.0]);
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        let mut topo = FlatTopology::default();
        let constraints = [XpbdConstraintRow {
            node_a: a,
            node_b: b,
            target_distance: 1.0,
            flags: XpbdConstraintRow::FLAG_INEQUALITY,
            ..Default::default()
        }];
        color_constraints(&mut world, &constraints, &mut topo);
        for _ in 0..20 {
            solve_distance_batches(&mut world.curr, &topo, &[], 1.0 / 60.0);
        }
        let pa = world.curr.world_transforms[a as usize].position;
        let pb = world.curr.world_transforms[b as usize].position;
        let dist =
            ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
        assert!(
            (dist - 5.0).abs() < 1e-6,
            "inequality must not attract: dist={dist}"
        );
    }

    #[test]
    fn step_rebuilds_once_then_refits_remaining_substeps() {
        // x00d8: default-shaped tick with bounds → 1 rebuild + (substeps−1) successful refits.
        let mut world = XpbdWorld::new(2);
        world.gravity = [0.0, 0.0, 0.0];
        world.substeps = 4;
        let a = dynamic_at(&mut world.curr, [-0.1, 0.0, 0.0]);
        let b = dynamic_at(&mut world.curr, [0.1, 0.0, 0.0]);
        for row in [a, b] {
            world.curr.colliders[row as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [0.5, 0.0, 0.0],
            };
            world.curr.readiness[row as usize] =
                world.curr.readiness[row as usize].with_bits(ReadinessMask::COLLIDER);
        }
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        {
            let lbvh = world.lbvh_scratch_for_test();
            lbvh.test_rebuild_calls = 0;
            lbvh.test_refit_ok_calls = 0;
            lbvh.test_refit_fail_calls = 0;
        }
        let mut topo = FlatTopology::default();
        let bounds = SceneBounds {
            min: [-10.0, -10.0, -10.0],
            max: [10.0, 10.0, 10.0],
        };
        step(&mut world, &mut topo, &[], &[], Some(bounds), 1.0 / 60.0);
        let lbvh = world.lbvh_scratch_for_test();
        assert_eq!(lbvh.test_rebuild_calls, 1, "one rebuild on first substep");
        assert_eq!(lbvh.test_refit_ok_calls, 3, "refit on substeps 1..3");
        assert_eq!(lbvh.test_refit_fail_calls, 0);
    }

    #[test]
    fn contact_never_attracts_via_lbvh_step() {
        // Overlapping spheres: LBVH must emit FLAG_INEQUALITY rows, push apart, then stop
        // (no pull-back once separated).
        let mut world = XpbdWorld::new(2);
        world.gravity = [0.0, 0.0, 0.0];
        world.substeps = 8;
        let a = dynamic_at(&mut world.curr, [-0.1, 0.0, 0.0]);
        let b = dynamic_at(&mut world.curr, [0.1, 0.0, 0.0]);
        let radius = 0.5_f32;
        world.curr.colliders[a as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [radius, 0.0, 0.0],
        };
        world.curr.colliders[b as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [radius, 0.0, 0.0],
        };
        world.curr.readiness[a as usize] =
            world.curr.readiness[a as usize].with_bits(ReadinessMask::COLLIDER);
        world.curr.readiness[b as usize] =
            world.curr.readiness[b as usize].with_bits(ReadinessMask::COLLIDER);
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();

        let bounds = SceneBounds {
            min: [-10.0, -10.0, -10.0],
            max: [10.0, 10.0, 10.0],
        };
        let mut tree = FlatLbvh::build_from_sheet(&world.curr, bounds);
        let mut contacts = Vec::new();
        contact_constraints_from_lbvh_into(
            &world.curr,
            &mut tree,
            &mut contacts,
            &mut world.hot_grows,
        );
        assert!(
            !contacts.is_empty(),
            "overlapping spheres must produce LBVH contact rows"
        );
        assert!(
            contacts.iter().all(|c| c.is_inequality()),
            "every LBVH contact row must carry FLAG_INEQUALITY"
        );

        let mut topo = FlatTopology::default();
        let dt = 1.0 / 60.0;
        for _ in 0..40 {
            step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
        }
        let pa = world.curr.world_transforms[a as usize].position;
        let pb = world.curr.world_transforms[b as usize].position;
        let dist =
            ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
        let min_sep = f64::from(radius) * 2.0;
        assert!(
            dist + 1e-3 >= min_sep,
            "must separate overlapping spheres: dist={dist} min_sep={min_sep}"
        );

        // Place exactly at rest with zero frame_delta; inequality must not pull closer.
        {
            let xa = &mut world.curr.world_transforms[a as usize];
            xa.position = [-f64::from(radius), 0.0, 0.0];
            xa.frame_delta_xyz = [0.0, 0.0, 0.0];
            let xb = &mut world.curr.world_transforms[b as usize];
            xb.position = [f64::from(radius), 0.0, 0.0];
            xb.frame_delta_xyz = [0.0, 0.0, 0.0];
        }
        world.prev = world.curr.clone();
        for _ in 0..20 {
            step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
        }
        let pa2 = world.curr.world_transforms[a as usize].position;
        let pb2 = world.curr.world_transforms[b as usize].position;
        let dist2 =
            ((pa2[0] - pb2[0]).powi(2) + (pa2[1] - pb2[1]).powi(2) + (pa2[2] - pb2[2]).powi(2))
                .sqrt();
        assert!(
            dist2 + 1e-4 >= min_sep,
            "resting contact must not attract: dist={dist2} min_sep={min_sep}"
        );
        assert!(
            (dist2 - min_sep).abs() < 1e-3,
            "resting spheres should stay near rest distance: dist={dist2}"
        );
    }

    #[test]
    fn sensor_sphere_emits_no_contact_with_dynamic() {
        // Non-DYNAMIC SPHERE (user_root sensor) × DYNAMIC must yield 0 contact rows.
        let mut sheet = EpochSheet::with_capacity(2);
        let sensor = {
            let h = sheet.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
            xf.inv_mass = 0.0;
            sheet.set_transform(h.row_id, xf).unwrap();
            sheet.colliders[h.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [0.5, 0.0, 0.0],
            };
            sheet.readiness[h.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
            );
            h.row_id
        };
        let dyn_row = {
            let h = sheet.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.2, 0.0, 0.0]);
            xf.inv_mass = 1.0;
            sheet.set_transform(h.row_id, xf).unwrap();
            sheet.colliders[h.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [0.5, 0.0, 0.0],
            };
            sheet.readiness[h.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED
                    | ReadinessMask::TRANSFORM
                    | ReadinessMask::COLLIDER
                    | ReadinessMask::DYNAMIC,
            );
            h.row_id
        };
        let _ = (sensor, dyn_row);
        let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
        let mut contacts = Vec::new();
        let mut grows = EpochHotGrowCounter::default();
        contact_constraints_from_lbvh_into(&sheet, &mut tree, &mut contacts, &mut grows);
        assert!(
            contacts.is_empty(),
            "sensor SPHERE must not emit body contact, got {}",
            contacts.len()
        );
    }

    #[test]
    fn static_box_emits_contact_with_dynamic() {
        // Non-DYNAMIC BOX (wall) × DYNAMIC must yield ≥1 contact when overlapping.
        let mut sheet = EpochSheet::with_capacity(2);
        let wall = {
            let h = sheet.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
            xf.inv_mass = 0.0;
            sheet.set_transform(h.row_id, xf).unwrap();
            sheet.colliders[h.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::BOX,
                extents: [0.5, 0.5, 0.5],
            };
            sheet.readiness[h.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
            );
            h.row_id
        };
        let dyn_row = {
            let h = sheet.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.2, 0.0, 0.0]);
            xf.inv_mass = 1.0;
            sheet.set_transform(h.row_id, xf).unwrap();
            sheet.colliders[h.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [0.5, 0.0, 0.0],
            };
            sheet.readiness[h.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED
                    | ReadinessMask::TRANSFORM
                    | ReadinessMask::COLLIDER
                    | ReadinessMask::DYNAMIC,
            );
            h.row_id
        };
        let _ = (wall, dyn_row);
        let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
        let mut contacts = Vec::new();
        let mut grows = EpochHotGrowCounter::default();
        contact_constraints_from_lbvh_into(&sheet, &mut tree, &mut contacts, &mut grows);
        assert_eq!(
            contacts.len(),
            1,
            "static BOX × DYNAMIC must emit one contact"
        );
        assert!(contacts[0].is_inequality());
    }

    #[test]
    fn soft_leaves_more_error_than_hard() {
        let mut hard = XpbdWorld::new(2);
        let mut soft = XpbdWorld::new(2);
        for w in [&mut hard, &mut soft] {
            let _a = dynamic_at(&mut w.curr, [0.0, 0.0, 0.0]);
            let _b = dynamic_at(&mut w.curr, [2.0, 0.0, 0.0]);
            sync_prev_capacity(w);
            w.prev = w.curr.clone();
        }
        let mut th = FlatTopology::default();
        let mut ts = FlatTopology::default();
        color_constraints(
            &mut hard,
            &[XpbdConstraintRow {
                node_a: 0,
                node_b: 1,
                target_distance: 1.0,
                compliance: 0.0,
                ..Default::default()
            }],
            &mut th,
        );
        color_constraints(
            &mut soft,
            &[XpbdConstraintRow {
                node_a: 0,
                node_b: 1,
                target_distance: 1.0,
                compliance: 0.5,
                ..Default::default()
            }],
            &mut ts,
        );
        for _ in 0..5 {
            solve_distance_batches(&mut hard.curr, &th, &[], 1.0 / 60.0);
            solve_distance_batches(&mut soft.curr, &ts, &[], 1.0 / 60.0);
        }
        let dist = |s: &EpochSheet| {
            let a = s.world_transforms[0].position;
            let b = s.world_transforms[1].position;
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        let eh = (dist(&hard.curr) - 1.0).abs();
        let es = (dist(&soft.curr) - 1.0).abs();
        assert!(es + 1e-6 >= eh, "soft={es} hard={eh}");
        assert!(dist(&soft.curr).is_finite());
    }

    #[test]
    fn sleeping_and_dirty_extraction() {
        let mut world = XpbdWorld::new(1);
        let row = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
        sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        world.curr.clear_dirty();
        update_sleeping(&mut world);
        assert!(world.curr.readiness[row as usize].contains(ReadinessMask::SLEEPING));
        // Grab wakes
        world.curr.readiness[row as usize] =
            world.curr.readiness[row as usize].with_bits(ReadinessMask::GRABBED);
        update_sleeping(&mut world);
        assert!(!world.curr.readiness[row as usize].contains(ReadinessMask::SLEEPING));
        world.curr.mark_dirty(row);
        let deltas = extract_dirty_deltas(&world.curr);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].row_id, row);
    }

    #[test]
    fn epoch_xpbd_1k_entities_500_ticks_hot_grow_bounded() {
        // x0106: after warmup, capacity-stable Epoch XPBD records 0 counted Vec grows/tick.
        // Spacing 0.15 < 2r=0.3 so neighbors overlap; static floor feeds contacts /
        // color batches / overlap scratch (not sheet-only).
        let mut world = XpbdWorld::new(1100);
        world.gravity = [0.0, -9.81, 0.0];
        world.substeps = 4;
        const RADIUS: f32 = 0.15;
        const SPACING: f64 = 0.15;
        let floor = {
            let h = world.curr.alloc_row();
            let mut xf = WorldTransformf64::identity_at([0.0, -1.0, 0.0]);
            xf.inv_mass = 0.0;
            world.curr.set_transform(h.row_id, xf).unwrap();
            world.curr.colliders[h.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::BOX,
                extents: [20.0, 1.0, 20.0],
            };
            world.curr.readiness[h.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
            );
            h.row_id
        };
        let _ = floor;
        for i in 0..1000 {
            let x = (i % 32) as f64 * SPACING - 2.4;
            let z = (i / 32) as f64 * SPACING - 2.4;
            let row = dynamic_at(&mut world.curr, [x, 1.5 + (i % 7) as f64 * 0.01, z]);
            world.curr.colliders[row as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [RADIUS, 0.0, 0.0],
            };
            world.curr.readiness[row as usize] =
                world.curr.readiness[row as usize].with_bits(ReadinessMask::COLLIDER);
        }
        sync_prev_capacity(&mut world);
        world.commit_prev_from_curr();

        let mut topo = FlatTopology::default();
        let bounds = SceneBounds {
            min: [-20.0, -5.0, -20.0],
            max: [20.0, 20.0, 20.0],
        };
        let dt = 1.0 / 60.0;

        // First tick: dense overlapping spawn must hit contact → color → overlap scratch.
        world.hot_grows.begin_tick();
        step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
        world.commit_prev_from_curr();
        assert!(
            !topo.constraint_color_batches.is_empty(),
            "overlapping spawn + floor must emit colored contacts (got 0 batches)"
        );

        // Warm remaining capacity after contact path is live.
        for _ in 0..31 {
            world.hot_grows.begin_tick();
            step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
            world.commit_prev_from_curr();
        }

        for tick in 1u32..=500 {
            world.hot_grows.begin_tick();
            step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
            world.commit_prev_from_curr();
            assert_eq!(
                world.hot_grows.tick_grows(),
                0,
                "tick {tick} hot grows {}",
                world.hot_grows.tick_grows()
            );
        }
    }

    /// Wall-clock probe for SceneBudget ceiling (x0106). Not a CI SLA.
    ///
    /// Documented p95 budget is **16.6 ms** (aspirational / architecture). The assert
    /// below uses a loose **500 ms** ceiling only to catch pathological O(n²)-class
    /// regressions in ignored local runs — it does **not** enforce the p95 budget.
    #[test]
    #[ignore]
    fn epoch_step_timing_1024_4096() {
        for n in [1024usize, 4096usize] {
            let mut world = XpbdWorld::new(n);
            world.gravity = [0.0, -9.81, 0.0];
            world.substeps = 4;
            // Spacing 0.2 < 2r=0.4 so neighbors overlap (contact/color path exercised).
            for i in 0..n {
                let x = (i % 64) as f64 * 0.2 - 6.4;
                let z = (i / 64) as f64 * 0.2 - 6.4;
                let row = dynamic_at(&mut world.curr, [x, 1.0, z]);
                world.curr.colliders[row as usize] = ColliderShape {
                    shape_type: ColliderShape::SPHERE,
                    extents: [0.2, 0.0, 0.0],
                };
                world.curr.readiness[row as usize] =
                    world.curr.readiness[row as usize].with_bits(ReadinessMask::COLLIDER);
            }
            sync_prev_capacity(&mut world);
            world.commit_prev_from_curr();
            let mut topo = FlatTopology::default();
            let bounds = SceneBounds::default();
            let dt = 1.0 / 60.0;
            for _ in 0..4 {
                step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
                world.commit_prev_from_curr();
            }
            let t0 = std::time::Instant::now();
            const ITERS: u32 = 30;
            for _ in 0..ITERS {
                step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
                world.commit_prev_from_curr();
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(ITERS);
            eprintln!(
                "epoch_step n={n} mean_ms={ms:.3} (aspirational p95=16.6ms; assert ceiling=500ms)"
            );
            // 500ms ≠ p95 budget: aspirational 16.6ms is documentation-only; this
            // enforce is only a pathological-regression tripwire for ignored runs.
            assert!(
                ms < 500.0,
                "n={n} mean_ms={ms} (pathological ceiling 500ms; aspirational p95 16.6ms)"
            );
        }
    }

    /// s-788: A static (`!DYNAMIC`, `inv_mass == 0.0`) grabbable body follows an active `GRABBED`
    /// target while held and remains suspended in mid-air after release; non-grabbed world pin
    /// constraints with `inv_mass == 0.0` stay immovable.
    #[test]
    fn s788_grabbed_static_body_follows_target_and_stays_in_air_after_release() {
        let mut world = XpbdWorld::new(4);
        world.gravity = [0.0, -9.81, 0.0];
        world.substeps = 4;

        let grabbed_row = world.curr.alloc_row().row_id;
        let mut xf = WorldTransformf64::identity_at([0.0, 2.0, 0.0]);
        xf.inv_mass = 0.0;
        let _ = world.curr.set_transform(grabbed_row, xf);
        world.curr.colliders[grabbed_row as usize] = ColliderShape {
            shape_type: ColliderShape::BOX,
            extents: [0.5, 0.5, 0.5],
        };
        world.curr.readiness[grabbed_row as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED
                | ReadinessMask::TRANSFORM
                | ReadinessMask::COLLIDER
                | ReadinessMask::GRABBED,
        );

        let pinned_row = world.curr.alloc_row().row_id;
        let mut pinned_xf = WorldTransformf64::identity_at([3.0, 2.0, 0.0]);
        pinned_xf.inv_mass = 0.0;
        let _ = world.curr.set_transform(pinned_row, pinned_xf);
        world.curr.readiness[pinned_row as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
        );

        sync_prev_capacity(&mut world);
        world.commit_prev_from_curr();
        let mut topo = FlatTopology::default();
        let dt = 1.0 / 60.0;

        let user_pin = [XpbdConstraintRow {
            node_a: pinned_row,
            node_b: u32::MAX,
            ..Default::default()
        }];
        let targets = [
            (grabbed_row, [1.5, 3.25, -0.75]),
            (pinned_row, [9.0, 9.0, 9.0]),
        ];
        step(&mut world, &mut topo, &user_pin, &targets, None, dt);
        world.commit_prev_from_curr();

        let moved = world.curr.world_transforms[grabbed_row as usize].position;
        assert!((moved[0] - 1.5).abs() < 1e-6);
        assert!((moved[1] - 3.25).abs() < 1e-6);
        assert!((moved[2] - (-0.75)).abs() < 1e-6);

        let stayed = world.curr.world_transforms[pinned_row as usize].position;
        assert!(
            (stayed[0] - 3.0).abs() < 1e-9 && (stayed[1] - 2.0).abs() < 1e-9,
            "non-grabbed inv_mass==0 row must stay immovable under world pin constraint"
        );

        // Release GRABBED and run 60 ticks under gravity: static body remains suspended at y=3.25.
        world.curr.readiness[grabbed_row as usize] =
            world.curr.readiness[grabbed_row as usize].without_bits(ReadinessMask::GRABBED);
        for _ in 0..60 {
            step(&mut world, &mut topo, &[], &[], None, dt);
            world.commit_prev_from_curr();
        }
        let after_release = world.curr.world_transforms[grabbed_row as usize].position;
        assert!((after_release[0] - 1.5).abs() < 1e-9);
        assert!((after_release[1] - 3.25).abs() < 1e-9);
        assert!((after_release[2] - (-0.75)).abs() < 1e-9);
    }

    #[test]
    fn s789_predict_integrate_gravity_scale_and_linear_damping() {
        let mut world = XpbdWorld::default();
        world.gravity = [0.0, -9.81, 0.0];
        world.substeps = 4;

        let spawn_dyn = |w: &mut XpbdWorld, pos: [f64; 3], gs: f32, ld: f32| -> u32 {
            let row = w.curr.alloc_row().row_id;
            let mut xf = WorldTransformf64::identity_at(pos);
            xf.inv_mass = 1.0;
            w.curr.set_transform(row, xf).unwrap();
            w.curr.readiness[row as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED
                    | ReadinessMask::TRANSFORM
                    | ReadinessMask::COLLIDER
                    | ReadinessMask::DYNAMIC,
            );
            w.curr.set_dynamics_params(row, gs, ld).unwrap();
            row
        };

        let r_normal = spawn_dyn(&mut world, [0.0, 10.0, 0.0], 1.0, 0.0);
        let r_zero_g = spawn_dyn(&mut world, [2.0, 10.0, 0.0], 0.0, 0.0);
        let r_upward = spawn_dyn(&mut world, [4.0, 10.0, 0.0], -1.0, 0.0);
        let r_undamped = spawn_dyn(&mut world, [6.0, 10.0, 0.0], 0.0, 0.0);
        let r_damped = spawn_dyn(&mut world, [8.0, 10.0, 0.0], 0.0, 0.9);

        sync_prev_capacity(&mut world);
        world.commit_prev_from_curr();
        // Give r_undamped and r_damped identical initial +X velocity (prev.x = curr.x - 0.1).
        world.prev.world_transforms[r_undamped as usize].position[0] -= 0.1;
        world.prev.world_transforms[r_damped as usize].position[0] -= 0.1;

        let mut topo = FlatTopology::default();
        let dt = 1.0 / 60.0;
        for _ in 0..60 {
            step(&mut world, &mut topo, &[], &[], None, dt);
            // Carry Verlet velocity into next tick via last substep's `sub_prev_scratch`.
            for i in 0..world.curr.len() {
                world.prev.world_transforms[i].position = world.sub_prev_scratch[i];
            }
        }

        let y_norm = world.curr.world_transforms[r_normal as usize].position[1];
        let y_zero = world.curr.world_transforms[r_zero_g as usize].position[1];
        let y_up = world.curr.world_transforms[r_upward as usize].position[1];
        assert!(
            y_norm < 7.0,
            "default gravity_scale=1.0 must fall: {y_norm}"
        );
        assert!(
            (y_zero - 10.0).abs() < 1e-12,
            "gravity_scale=0.0 must stay at y=10.0: {y_zero}"
        );
        assert!(
            y_up > 13.0,
            "gravity_scale=-1.0 must float upward above y=13.0: {y_up}"
        );

        let dx_undamped = world.curr.world_transforms[r_undamped as usize].position[0] - 6.0;
        let dx_damped = world.curr.world_transforms[r_damped as usize].position[0] - 8.0;
        assert!(dx_undamped.is_finite() && dx_damped.is_finite());
        assert!(
            dx_damped > 0.0 && dx_damped < dx_undamped * 0.75,
            "linear_damping=0.9 must damp horizontal drift: damped={dx_damped} undamped={dx_undamped}"
        );
    }
}
