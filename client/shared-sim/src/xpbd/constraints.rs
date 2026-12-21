//! XPBD constraint coloring, distance/grab/contact constraint generation and solving.

use crate::spatial::FlatLbvh;
use crate::tape::{
    ColliderShape, EpochHotGrowCounter, EpochSheet, ReadinessMask, XpbdConstraintRow,
};
use crate::topology::FlatTopology;

use super::world::XpbdWorld;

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
    // Fixed world boxes/cones (inv_mass typically 0, no DYNAMIC bit).
    matches!(
        sheet.colliders[idx].shape_type,
        ColliderShape::BOX | ColliderShape::CONE
    )
}

fn collider_radius_estimate(shape: &ColliderShape) -> f32 {
    match shape.shape_type {
        ColliderShape::SPHERE => shape.extents[0],
        ColliderShape::CAPSULE => shape.extents[0] + shape.extents[1],
        ColliderShape::BOX => {
            let e = shape.extents;
            (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt()
        }
        ColliderShape::CONE => {
            let r = shape.extents[0];
            let hh = shape.extents[1];
            (r * r + hh * hh).sqrt()
        }
        _ => shape.extents[0],
    }
}
