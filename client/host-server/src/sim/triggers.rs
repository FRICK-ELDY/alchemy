//! Host-authoritative Formula contact and participant head-gaze trigger extraction (s-1112).
//!
//! Guarantees:
//! - Extracts active physical contact entity IDs from AVBD rigid contacts and `spatial/` LBVH
//!   collider overlap pairs into caller-owned scratch buffers with zero steady-state allocation.
//! - Excludes unoccupied participant `user_root` colliders from both contact and gaze evaluation.
//! - Filters contact pairs against `filter_targets` before applying `MAX_CONTACT_PAIRS_EVAL` so
//!   unrelated scene-wide contacts cannot evict monitored trigger entities.
//! - Evaluates participant head-gaze rays (`user_root` world pose, `-Z` forward) against target
//!   entity OBB / collider shapes with finite-value validation, distance clamp (`<= 20.0 m`),
//!   and per-tick evaluation ceilings (`MAX_GAZE_EVAL_TARGETS`, `MAX_TRIGGER_ENTITIES_PER_TICK`).
//! - Fail-closed on non-finite poses, zero-length quaternions (both ray and target), tombstoned
//!   rows, invalid collider extents, or missing colliders.
//!
//! Non-guarantees:
//! - Biometric eye-gaze tracking or per-triangle concave mesh raycasting.
//! - Real-time client-to-host head orientation streaming via `InputEvent` (evaluates the
//!   server-authoritative `user_root` pose maintained by `PhysicsWorld`; live head rotation
//!   ingestion is tracked in a separate avatar-pose slice).

use alchemy_shared_sim::spatial::ray_collider;
use alchemy_shared_sim::{ColliderShape, MAX_TRIGGER_ENTITIES_PER_TICK};

use super::triggers_geom::{normalize_quat_strict, quat_rotate, rows_narrow_overlap};
use super::*;

/// Maximum head-gaze ray intersection distance in meters (s-1112).
pub const MAX_GAZE_DISTANCE_M: f32 = 20.0;
/// Maximum distinct target entities evaluated per tick for `OnGazeEnter` / `OnGazeExit` (s-1112).
pub const MAX_GAZE_EVAL_TARGETS: usize = 64;
/// Maximum target-matched contact row pairs scanned per solver source per tick (s-1112).
pub const MAX_CONTACT_PAIRS_EVAL: usize = 256;

impl PhysicsWorld {
    /// Collect entity IDs in `filter_targets` currently participating in a physical contact pair
    /// (AVBD rigid contacts + `spatial/` LBVH collider overlaps) into `out` (zero-alloc steady path).
    pub fn collect_contacted_entities_into(
        &mut self,
        occupied: &[Option<String>],
        slot_count: usize,
        filter_targets: &[u32],
        out: &mut Vec<u32>,
    ) {
        out.clear();
        if filter_targets.is_empty() {
            return;
        }
        let active_slots = slot_count.min(self.slot_count).min(occupied.len());
        let max_slots = self.slot_count;

        // Source 1: AVBD (or Rapier) narrow-phase body-body contact pairs from the last physics step.
        {
            let sheet = &self.world.curr;
            self.rigid_solver.collect_contact_row_pairs_matching_into(
                |row_a, row_b| {
                    pair_matches_targets(
                        sheet,
                        row_a,
                        row_b,
                        occupied,
                        active_slots,
                        max_slots,
                        filter_targets,
                    )
                },
                &mut self.contact_pairs_scratch,
                MAX_CONTACT_PAIRS_EVAL,
            );
        }
        for &(row_a, row_b) in &self.contact_pairs_scratch {
            if out.len() >= MAX_TRIGGER_ENTITIES_PER_TICK {
                return;
            }
            push_contact_pair_entities(
                &self.world.curr,
                row_a,
                row_b,
                occupied,
                active_slots,
                max_slots,
                filter_targets,
                out,
            );
        }

        // Source 2: `spatial/` LBVH collider overlap pairs (covers legacy XPBD boxes, static
        // colliders, and kinematic `user_root` proximity sensors across Epoch and MVCC backends).
        self.world.collect_lbvh_overlap_pairs_matching_into(
            self.scene_bounds,
            |sheet, row_a, row_b| {
                pair_matches_targets(
                    sheet,
                    row_a,
                    row_b,
                    occupied,
                    active_slots,
                    max_slots,
                    filter_targets,
                )
            },
            &mut self.lbvh_pairs_scratch,
            MAX_CONTACT_PAIRS_EVAL,
        );
        for &(row_a, row_b) in &self.lbvh_pairs_scratch {
            if out.len() >= MAX_TRIGGER_ENTITIES_PER_TICK {
                return;
            }
            if !rows_narrow_overlap(&self.world.curr, row_a, row_b) {
                continue;
            }
            push_contact_pair_entities(
                &self.world.curr,
                row_a,
                row_b,
                occupied,
                active_slots,
                max_slots,
                filter_targets,
                out,
            );
        }
    }

    /// Collect entity IDs in `filter_targets` intersected by any occupied participant's head gaze
    /// ray (`user_root` position + `-Z` rotated by `user_root` orientation, `t <= 20.0 m`) into `out`.
    pub fn collect_gazed_entities_into(
        &self,
        occupied: &[Option<String>],
        slot_count: usize,
        filter_targets: &[u32],
        out: &mut Vec<u32>,
    ) {
        out.clear();
        if filter_targets.is_empty() {
            return;
        }
        let target_limit = filter_targets.len().min(MAX_GAZE_EVAL_TARGETS);
        let bounded_targets = &filter_targets[..target_limit];
        let active_slots = slot_count.min(self.slot_count).min(occupied.len());

        for (slot, sub) in occupied.iter().take(active_slots).enumerate() {
            if sub.is_none() {
                continue;
            }
            let Some((origin, dir)) = self.participant_head_ray(slot) else {
                continue;
            };
            let self_eid = Self::user_root_entity_id(slot);

            for &target_eid in bounded_targets {
                if out.len() >= MAX_TRIGGER_ENTITIES_PER_TICK {
                    return;
                }
                if target_eid == 0 || target_eid == self_eid || out.contains(&target_eid) {
                    continue;
                }
                if self.ray_hits_entity_collider(origin, dir, target_eid, MAX_GAZE_DISTANCE_M) {
                    out.push(target_eid);
                }
            }
        }
    }

    /// Build a sanitized world-space head gaze ray `(origin, unit_dir)` for `slot`, failing closed
    /// on non-finite coordinates or degenerate quaternions.
    fn participant_head_ray(&self, slot: usize) -> Option<([f32; 3], [f32; 3])> {
        let ((px, py, pz), q_raw) = self.user_root_pose(slot);
        if !(px.is_finite()
            && py.is_finite()
            && pz.is_finite()
            && q_raw.iter().all(|v| v.is_finite()))
        {
            return None;
        }
        let q = normalize_quat_strict(q_raw)?;
        let dir = quat_rotate(q, [0.0, 0.0, -1.0]);
        let dir_len_sq = dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2];
        if !dir.iter().all(|v| v.is_finite()) || !dir_len_sq.is_finite() || dir_len_sq <= 1e-12 {
            return None;
        }
        let inv_dir_len = dir_len_sq.sqrt().recip();
        Some((
            [px, py, pz],
            [
                dir[0] * inv_dir_len,
                dir[1] * inv_dir_len,
                dir[2] * inv_dir_len,
            ],
        ))
    }

    /// Test whether ray `(origin, dir)` hits `entity_id`'s live collider within `[0.0, max_dist]`.
    fn ray_hits_entity_collider(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        entity_id: u32,
        max_dist: f32,
    ) -> bool {
        let Some(handle) = self.entity_rows.get(&entity_id) else {
            return false;
        };
        let idx = handle.row_id as usize;
        if idx >= self.world.curr.len() {
            return false;
        }
        let mask = self.world.curr.readiness[idx];
        if mask.contains(ReadinessMask::TOMBSTONE) || !mask.is_ready(ReadinessMask::COLLIDER) {
            return false;
        }
        let xf = &self.world.curr.world_transforms[idx];
        if !xf.is_finite() || normalize_quat_strict(xf.rotation).is_none() {
            return false;
        }
        let shape = &self.world.curr.colliders[idx];
        if shape.shape_type == ColliderShape::SPHERE
            && !(shape.extents[0].is_finite() && shape.extents[0] > 0.0)
        {
            return false;
        }
        match ray_collider(origin, dir, xf, shape) {
            Some(t) => t.is_finite() && (0.0..=max_dist).contains(&t),
            None => false,
        }
    }

    /// Test helper: set `user_root` world-space position and quaternion `(xyzw)` for `slot`.
    #[cfg(test)]
    pub fn set_user_root_pose_for_test(&mut self, slot: usize, pos: [f64; 3], rot: [f32; 4]) {
        if slot >= self.slot_count {
            return;
        }
        let Some(handle) = self.user_root_rows[slot] else {
            return;
        };
        let idx = handle.row_id as usize;
        if idx >= self.world.curr.len() {
            return;
        }
        self.world.curr.world_transforms[idx].position = pos;
        self.world.curr.world_transforms[idx].rotation = rot;
        if idx < self.world.prev.len() {
            self.world.prev.world_transforms[idx].position = pos;
            self.world.prev.world_transforms[idx].rotation = rot;
        }
        self.world.curr.mark_dirty(handle.row_id);
        self.publish_dirty = true;
    }
}

/// True when `eid` belongs to a `user_root` slot that is currently unoccupied.
#[inline]
fn is_unoccupied_user_root_entity(
    eid: u32,
    occupied: &[Option<String>],
    active_slots: usize,
    max_slots: usize,
) -> bool {
    let base = PhysicsWorld::user_root_entity_id(0);
    if eid < base {
        return false;
    }
    let slot = (eid - base) as usize;
    if slot >= max_slots {
        return false;
    }
    slot >= active_slots || occupied.get(slot).is_none_or(Option::is_none)
}

#[inline]
fn pair_matches_targets(
    sheet: &EpochSheet,
    row_a: u32,
    row_b: u32,
    occupied: &[Option<String>],
    active_slots: usize,
    max_slots: usize,
    filter_targets: &[u32],
) -> bool {
    let ia = row_a as usize;
    let ib = row_b as usize;
    if ia >= sheet.len() || ib >= sheet.len() {
        return false;
    }
    if sheet.readiness[ia].contains(ReadinessMask::TOMBSTONE)
        || sheet.readiness[ib].contains(ReadinessMask::TOMBSTONE)
    {
        return false;
    }
    let eid_a = sheet.owner_scope[ia];
    let eid_b = sheet.owner_scope[ib];
    if eid_a == 0 || eid_b == 0 || eid_a == eid_b {
        return false;
    }
    if is_unoccupied_user_root_entity(eid_a, occupied, active_slots, max_slots)
        || is_unoccupied_user_root_entity(eid_b, occupied, active_slots, max_slots)
    {
        return false;
    }
    filter_targets.contains(&eid_a) || filter_targets.contains(&eid_b)
}

#[allow(clippy::too_many_arguments)]
fn push_contact_pair_entities(
    sheet: &EpochSheet,
    row_a: u32,
    row_b: u32,
    occupied: &[Option<String>],
    active_slots: usize,
    max_slots: usize,
    filter_targets: &[u32],
    out: &mut Vec<u32>,
) {
    if !pair_matches_targets(
        sheet,
        row_a,
        row_b,
        occupied,
        active_slots,
        max_slots,
        filter_targets,
    ) {
        return;
    }
    let eid_a = sheet.owner_scope[row_a as usize];
    let eid_b = sheet.owner_scope[row_b as usize];
    for eid in [eid_a, eid_b] {
        if out.len() >= MAX_TRIGGER_ENTITIES_PER_TICK {
            break;
        }
        if filter_targets.contains(&eid) && !out.contains(&eid) {
            out.push(eid);
        }
    }
}
