//! `EpochSheet` ↔ `rapier3d` synchronization, write-back, and sleeping state mirror.

use std::collections::HashSet;

use rapier3d::na::Vector3;
use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder, RigidBodyType};

use super::convert::{
    collider_is_valid, collider_local_offset, dist_sq, pos_is_finite, quat_diff_exceeds,
    quat_diff_micro, quat_from_xyzw, sanitize_gravity_scale, sanitize_linear_damping,
    shape_from_collider, vec3_from_f64, vel_from_delta,
};
use super::solver::{RapierRigidSolver, TrackedRow};
use crate::tape::{EpochSheet, ReadinessMask};

/// Position divergence threshold (m²) above which external edits (Inspector POS,
/// Grab release, teleport, handover) override Rapier's cached body state.
const EXTERNAL_POS_SYNC_EPS_SQ: f64 = 1e-10;

impl RapierRigidSolver {
    /// Synchronize [`EpochSheet`] rows into Rapier before [`super::super::step2_rigid`].
    ///
    /// - `tick_start`: sheet snapshot before `xpbd::step` (used for `DYNAMIC && !GRABBED`
    ///   rows driven by `RigidBody` components so gravity/integration is not double-applied).
    /// - `curr`: sheet after `xpbd::step` (used for `GRABBED` / Static / Kinematic /
    ///   legacy XPBD rows so they act as kinematic obstacles for `RigidBody` entities).
    /// - `rigid_body_rows`: row indices owned by active dynamic `RigidBody` components.
    pub fn sync_from_sheet(
        &mut self,
        tick_start: &EpochSheet,
        curr: &EpochSheet,
        rigid_body_rows: &HashSet<u32>,
        dt: f64,
    ) {
        let n = curr.world_transforms.len().min(curr.readiness.len());
        let dt_inv = if dt.is_finite() && dt > 1e-6 {
            (1.0 / dt) as f32
        } else {
            60.0
        };

        // Pre-compute whether any non-grabbed dynamic RigidBody row is active (order-independent).
        self.has_active_dynamic = rigid_body_rows.iter().any(|&row_u32| {
            let i = row_u32 as usize;
            i < n
                && curr.readiness[i].contains(ReadinessMask::COLLIDER)
                && curr.readiness[i].contains(ReadinessMask::DYNAMIC)
                && !curr.readiness[i].contains(ReadinessMask::GRABBED)
                && curr.world_transforms[i].inv_mass > 0.0
                && curr.world_transforms[i].inv_mass.is_finite()
                && collider_is_valid(curr.colliders.get(i).copied())
        });

        if rigid_body_rows.is_empty() {
            if !self.rows.is_empty() {
                for (_, tracked) in self.rows.drain() {
                    self.bodies.remove(
                        tracked.body,
                        &mut self.island_manager,
                        &mut self.colliders,
                        &mut self.impulse_joints,
                        &mut self.multibody_joints,
                        true,
                    );
                }
            }
            return;
        }

        // Remove rows that no longer exist, changed generation, or lost COLLIDER readiness.
        self.stale_scratch.clear();
        for (&row_u32, tracked) in &self.rows {
            let i = row_u32 as usize;
            let keep = i < n
                && curr.generation(row_u32) == Some(tracked.generation)
                && curr.readiness[i].contains(ReadinessMask::COLLIDER)
                && collider_is_valid(curr.colliders.get(i).copied());
            if !keep {
                self.stale_scratch.push(row_u32);
            }
        }
        for row_u32 in self.stale_scratch.drain(..) {
            if let Some(tracked) = self.rows.remove(&row_u32) {
                self.bodies.remove(
                    tracked.body,
                    &mut self.island_manager,
                    &mut self.colliders,
                    &mut self.impulse_joints,
                    &mut self.multibody_joints,
                    true,
                );
            }
        }

        for i in 0..n {
            let mask = curr.readiness[i];
            if !mask.contains(ReadinessMask::COLLIDER) {
                continue;
            }
            let collider_shape = curr.colliders.get(i).copied().unwrap_or_default();
            if !collider_is_valid(Some(collider_shape)) {
                continue;
            }

            let is_grabbed = mask.contains(ReadinessMask::GRABBED);
            let curr_inv_mass = curr.world_transforms[i].inv_mass;
            let is_dynamic = rigid_body_rows.contains(&(i as u32))
                && mask.contains(ReadinessMask::DYNAMIC)
                && !is_grabbed
                && curr_inv_mass > 0.0
                && curr_inv_mass.is_finite();

            let src = if is_dynamic && i < tick_start.world_transforms.len() {
                &tick_start.world_transforms[i]
            } else {
                &curr.world_transforms[i]
            };

            let row_u32 = i as u32;
            if !pos_is_finite(src.position) {
                // Fail-closed: evict any previously tracked Rapier body so stale state cannot collide.
                if let Some(tracked) = self.rows.remove(&row_u32) {
                    self.bodies.remove(
                        tracked.body,
                        &mut self.island_manager,
                        &mut self.colliders,
                        &mut self.impulse_joints,
                        &mut self.multibody_joints,
                        true,
                    );
                }
                continue;
            }
            let safe_quat = quat_from_xyzw(src.rotation);
            let safe_rot = [safe_quat.i, safe_quat.j, safe_quat.k, safe_quat.w];

            let gravity_scale = sanitize_gravity_scale(curr.gravity_scale.get(i).copied());
            let linear_damping = sanitize_linear_damping(curr.linear_damping.get(i).copied());
            let generation = curr.generation(row_u32).unwrap_or(0);

            if let Some(tracked) = self.rows.get_mut(&row_u32) {
                // Update collider shape / local offset only if changed (zero alloc in steady state).
                let shape_changed = tracked.shape_type != collider_shape.shape_type
                    || tracked.extents != collider_shape.extents;
                let offset_changed = tracked.offset != collider_shape.offset;
                if shape_changed || offset_changed {
                    if let Some(col) = self.colliders.get_mut(tracked.collider) {
                        if shape_changed {
                            if let Some(shared_shape) = shape_from_collider(Some(collider_shape)) {
                                col.set_shape(shared_shape);
                            }
                        }
                        if offset_changed || shape_changed {
                            col.set_position_wrt_parent(collider_local_offset(collider_shape));
                        }
                    }
                    if let Some(rb) = self.bodies.get_mut(tracked.body) {
                        rb.wake_up(true);
                    }
                    tracked.shape_type = collider_shape.shape_type;
                    tracked.extents = collider_shape.extents;
                    tracked.offset = collider_shape.offset;
                }

                if let Some(rb) = self.bodies.get_mut(tracked.body) {
                    let want_type = if is_dynamic {
                        RigidBodyType::Dynamic
                    } else {
                        RigidBodyType::KinematicPositionBased
                    };
                    if rb.body_type() != want_type {
                        rb.set_body_type(want_type, true);
                        tracked.is_dynamic = is_dynamic;
                        if is_dynamic {
                            rb.set_translation(vec3_from_f64(src.position), true);
                            rb.set_rotation(safe_quat, true);
                            rb.set_linvel(vel_from_delta(src.frame_delta_xyz, dt_inv), true);
                            rb.set_angvel(Vector3::zeros(), true);
                            rb.set_gravity_scale(gravity_scale, true);
                            rb.set_linear_damping(linear_damping);
                            rb.set_angular_damping(0.05);
                            let mass = (1.0 / curr_inv_mass) as f32;
                            if mass.is_finite() && mass > 0.0 {
                                if let Some(col) = self.colliders.get_mut(tracked.collider) {
                                    col.set_mass(mass);
                                }
                            }
                            tracked.inv_mass = curr_inv_mass;
                            tracked.gravity_scale = gravity_scale;
                            tracked.last_written_pos = src.position;
                            tracked.last_written_rot = safe_rot;
                        }
                    }

                    if is_dynamic {
                        if tracked.gravity_scale.to_bits() != gravity_scale.to_bits() {
                            rb.set_gravity_scale(gravity_scale, true);
                            tracked.gravity_scale = gravity_scale;
                        }
                        rb.set_linear_damping(linear_damping);
                        if (tracked.inv_mass - curr_inv_mass).abs() > 1e-9 {
                            let mass = (1.0 / curr_inv_mass) as f32;
                            if mass.is_finite() && mass > 0.0 {
                                if let Some(col) = self.colliders.get_mut(tracked.collider) {
                                    col.set_mass(mass);
                                }
                            }
                            tracked.inv_mass = curr_inv_mass;
                        }
                        if !mask.contains(ReadinessMask::SLEEPING) && rb.is_sleeping() {
                            rb.wake_up(true);
                        }
                        // External edit / teleport detection: if sheet position or rotation
                        // diverged from our last written pose, re-sync Rapier with zeroed
                        // velocity so teleports / Inspector POS edits never inject huge impulses.
                        if dist_sq(src.position, tracked.last_written_pos)
                            > EXTERNAL_POS_SYNC_EPS_SQ
                            || quat_diff_exceeds(safe_rot, tracked.last_written_rot)
                        {
                            rb.set_translation(vec3_from_f64(src.position), true);
                            rb.set_rotation(safe_quat, true);
                            rb.set_linvel(Vector3::zeros(), true);
                            rb.set_angvel(Vector3::zeros(), true);
                            tracked.last_written_pos = src.position;
                            tracked.last_written_rot = safe_rot;
                        }
                    } else {
                        let kin_moved = dist_sq(src.position, tracked.last_written_pos) > 1e-12
                            || quat_diff_micro(safe_rot, tracked.last_written_rot);
                        if kin_moved {
                            if self.has_active_dynamic {
                                rb.set_next_kinematic_translation(vec3_from_f64(src.position));
                                rb.set_next_kinematic_rotation(safe_quat);
                            } else {
                                rb.set_translation(vec3_from_f64(src.position), false);
                                rb.set_rotation(safe_quat, false);
                            }
                            tracked.last_written_pos = src.position;
                            tracked.last_written_rot = safe_rot;
                        }
                    }
                }
            } else {
                let Some(shared_shape) = shape_from_collider(Some(collider_shape)) else {
                    continue;
                };
                let mut builder = if is_dynamic {
                    RigidBodyBuilder::dynamic()
                        .gravity_scale(gravity_scale)
                        .linear_damping(linear_damping)
                        .angular_damping(0.05)
                        .linvel(vel_from_delta(src.frame_delta_xyz, dt_inv))
                } else {
                    RigidBodyBuilder::kinematic_position_based()
                };
                builder = builder
                    .translation(vec3_from_f64(src.position))
                    .rotation(safe_quat.scaled_axis());

                let rb_handle = self.bodies.insert(builder.build());
                let mut col_builder = ColliderBuilder::new(shared_shape)
                    .position(collider_local_offset(collider_shape))
                    .friction(0.5)
                    .restitution(0.15);
                if is_dynamic {
                    let mass = (1.0 / curr_inv_mass) as f32;
                    if mass.is_finite() && mass > 0.0 {
                        col_builder = col_builder.mass(mass);
                    }
                }
                let col_handle = self.colliders.insert_with_parent(
                    col_builder.build(),
                    rb_handle,
                    &mut self.bodies,
                );
                self.rows.insert(
                    row_u32,
                    TrackedRow {
                        body: rb_handle,
                        collider: col_handle,
                        generation,
                        is_dynamic,
                        shape_type: collider_shape.shape_type,
                        extents: collider_shape.extents,
                        offset: collider_shape.offset,
                        inv_mass: curr_inv_mass,
                        gravity_scale,
                        last_written_pos: src.position,
                        last_written_rot: safe_rot,
                    },
                );
            }
        }
    }

    /// Write simulated `DYNAMIC && !GRABBED` poses back into `curr` (fail-closed on non-finite).
    pub fn write_back_to_sheet(&mut self, curr: &mut EpochSheet) {
        let n = curr.world_transforms.len().min(curr.readiness.len());
        for (&row_u32, tracked) in &mut self.rows {
            if !tracked.is_dynamic {
                continue;
            }
            let i = row_u32 as usize;
            if i >= n || curr.generation(row_u32) != Some(tracked.generation) {
                continue;
            }
            let mask = curr.readiness[i];
            if !mask.contains(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            let Some(rb) = self.bodies.get_mut(tracked.body) else {
                continue;
            };
            let t = rb.translation();
            let q = rb.rotation();
            let pos = [f64::from(t.x), f64::from(t.y), f64::from(t.z)];
            let rot = [q.i, q.j, q.k, q.w];
            if !pos_is_finite(pos) || !rot.iter().all(|v| v.is_finite()) {
                // Fail-closed recovery: reset corrupted Rapier body and sheet to last known safe pose.
                rb.set_translation(vec3_from_f64(tracked.last_written_pos), true);
                rb.set_rotation(quat_from_xyzw(tracked.last_written_rot), true);
                rb.set_linvel(Vector3::zeros(), true);
                rb.set_angvel(Vector3::zeros(), true);
                curr.world_transforms[i].position = tracked.last_written_pos;
                curr.world_transforms[i].rotation = tracked.last_written_rot;
                curr.mark_dirty(row_u32);
                continue;
            }
            let pos_changed = dist_sq(pos, tracked.last_written_pos) > 1e-12;
            let rot_changed = quat_diff_micro(rot, tracked.last_written_rot);
            if pos_changed || rot_changed {
                curr.world_transforms[i].position = pos;
                curr.world_transforms[i].rotation = rot;
                curr.mark_dirty(row_u32);
                tracked.last_written_pos = pos;
                tracked.last_written_rot = rot;
            }
        }
    }

    /// Synchronize Rapier's authoritative sleeping state onto `curr.readiness` after
    /// `xpbd::update_sleeping` so rotating-in-place rigid bodies are never falsely marked sleeping.
    pub fn sync_sleeping_to_sheet(&self, curr: &mut EpochSheet) {
        let n = curr.readiness.len();
        for (&row_u32, tracked) in &self.rows {
            if !tracked.is_dynamic {
                continue;
            }
            let i = row_u32 as usize;
            if i >= n || curr.generation(row_u32) != Some(tracked.generation) {
                continue;
            }
            let mask = curr.readiness[i];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            let Some(rb) = self.bodies.get(tracked.body) else {
                continue;
            };
            curr.readiness[i] = if rb.is_sleeping() {
                mask.with_bits(ReadinessMask::SLEEPING)
            } else {
                mask.without_bits(ReadinessMask::SLEEPING)
            };
        }
    }
}
