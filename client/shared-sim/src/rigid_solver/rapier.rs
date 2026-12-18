//! Phase A bridge rigid-body solver backed by `rapier3d` (s-790).
//!
//! Guarantees:
//! - Implements [`super::RigidSolver`] (`step(&mut self, dt: f64)` only; x00e9 contract).
//! - Keeps all `rapier3d` types strictly private inside this module (zero leakage to
//!   `SceneStore` or `host-server`).
//! - Supports OBB (`ColliderShape::BOX`) and sphere (`ColliderShape::SPHERE`) rotation,
//!   stacking, friction/restitution, per-row `gravity_scale` / `linear_damping`, and
//!   coordination with Grabbed / Static / Kinematic bodies.
//! - Non-finite output poses are rejected (fail-closed) before write-back.
//!
//! Non-guarantees:
//! - Exact numerical parity with Native XPBD or Phase B AVBD.
//! - Cross-architecture bit-identical determinism.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};

use rapier3d::na::{Quaternion, UnitQuaternion, Vector3};
use rapier3d::prelude::{
    BroadPhaseMultiSap, CCDSolver, ColliderBuilder, ColliderHandle, ColliderSet, ImpulseJointSet,
    IntegrationParameters, IslandManager, MultibodyJointSet, NarrowPhase, PhysicsPipeline,
    RigidBodyBuilder, RigidBodyHandle, RigidBodySet, RigidBodyType, SharedShape,
};

use crate::tape::{ColliderShape, EpochSheet, ReadinessMask};

use super::RigidSolver;

/// Standard Earth gravity acceleration (`m/s²`, -Y) for Phase A rigid-body dynamics.
const GRAVITY_Y: f32 = -9.81;

/// Half-thickness of the static ground slab whose top surface lies at `y = 0.0`.
const GROUND_HALF_Y: f32 = 0.5;
const GROUND_HALF_XZ: f32 = 10_000.0;

/// Position divergence threshold (m²) above which external edits (Inspector POS,
/// Grab release, teleport, handover) override Rapier's cached body state.
const EXTERNAL_POS_SYNC_EPS_SQ: f64 = 1e-10;

#[derive(Clone, Copy, Debug, PartialEq)]
struct TrackedRow {
    body: RigidBodyHandle,
    collider: ColliderHandle,
    generation: u32,
    is_dynamic: bool,
    shape_type: u32,
    extents: [f32; 3],
    inv_mass: f64,
    gravity_scale: f32,
    last_written_pos: [f64; 3],
    last_written_rot: [f32; 4],
}

/// Phase A Rapier-backed [`RigidSolver`] (s-790).
///
/// All `rapier3d` handles and pipelines are private to this struct so callers
/// interact exclusively via [`EpochSheet`] and [`super::step2_rigid`].
pub struct RapierRigidSolver {
    pipeline: PhysicsPipeline,
    integration_parameters: IntegrationParameters,
    island_manager: IslandManager,
    broad_phase: BroadPhaseMultiSap,
    narrow_phase: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    ccd_solver: CCDSolver,
    rows: HashMap<u32, TrackedRow>,
    gravity: [f32; 3],
    has_active_dynamic: bool,
    stale_scratch: Vec<u32>,
}

impl Default for RapierRigidSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl RapierRigidSolver {
    /// Construct a fresh solver with a static ground plane at `y = 0.0`.
    pub fn new() -> Self {
        let mut colliders = ColliderSet::new();
        let ground = ColliderBuilder::cuboid(GROUND_HALF_XZ, GROUND_HALF_Y, GROUND_HALF_XZ)
            .translation(Vector3::new(0.0, -GROUND_HALF_Y, 0.0))
            .friction(0.6)
            .restitution(0.1)
            .build();
        colliders.insert(ground);

        Self {
            pipeline: PhysicsPipeline::new(),
            integration_parameters: IntegrationParameters::default(),
            island_manager: IslandManager::new(),
            broad_phase: BroadPhaseMultiSap::new(),
            narrow_phase: NarrowPhase::new(),
            bodies: RigidBodySet::new(),
            colliders,
            impulse_joints: ImpulseJointSet::new(),
            multibody_joints: MultibodyJointSet::new(),
            ccd_solver: CCDSolver::new(),
            rows: HashMap::new(),
            gravity: [0.0, GRAVITY_Y, 0.0],
            has_active_dynamic: false,
            stale_scratch: Vec::new(),
        }
    }

    /// Set world gravity acceleration (`m/s²`), failing closed to default `[0, -9.81, 0]` on non-finite input.
    #[inline]
    pub fn set_gravity(&mut self, gravity: [f32; 3]) {
        if gravity.iter().all(|v| v.is_finite()) {
            self.gravity = gravity;
        } else {
            self.gravity = [0.0, GRAVITY_Y, 0.0];
        }
    }

    /// True if at least one non-grabbed `DYNAMIC` rigid body is currently tracked.
    #[inline]
    pub fn has_active_dynamic(&self) -> bool {
        self.has_active_dynamic
    }

    /// Synchronize [`EpochSheet`] rows into Rapier before [`super::step2_rigid`].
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
                // Update collider shape only if extents or shape_type changed (zero alloc in steady state).
                if tracked.shape_type != collider_shape.shape_type
                    || tracked.extents != collider_shape.extents
                {
                    if let (Some(col), Some(shared_shape)) = (
                        self.colliders.get_mut(tracked.collider),
                        shape_from_collider(Some(collider_shape)),
                    ) {
                        col.set_shape(shared_shape);
                    }
                    tracked.shape_type = collider_shape.shape_type;
                    tracked.extents = collider_shape.extents;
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

impl RigidSolver for RapierRigidSolver {
    fn step(&mut self, dt: f64) {
        if !self.has_active_dynamic {
            return;
        }
        let raw_dt = dt as f32;
        let dt_f32 = if raw_dt.is_finite() && raw_dt > 1e-6 {
            raw_dt.min(0.1)
        } else {
            1.0 / 60.0
        };
        self.integration_parameters.dt = dt_f32;
        let gravity = Vector3::new(self.gravity[0], self.gravity[1], self.gravity[2]);
        self.pipeline.step(
            &gravity,
            &self.integration_parameters,
            &mut self.island_manager,
            &mut self.broad_phase,
            &mut self.narrow_phase,
            &mut self.bodies,
            &mut self.colliders,
            &mut self.impulse_joints,
            &mut self.multibody_joints,
            &mut self.ccd_solver,
            None,
            &(),
            &(),
        );
    }
}

#[inline]
fn collider_is_valid(shape: Option<ColliderShape>) -> bool {
    let Some(s) = shape else {
        return false;
    };
    match s.shape_type {
        ColliderShape::BOX => {
            let [hx, hy, hz] = s.extents;
            hx.is_finite() && hy.is_finite() && hz.is_finite() && hx > 0.0 && hy > 0.0 && hz > 0.0
        }
        ColliderShape::SPHERE => {
            let r = s.extents[0];
            r.is_finite() && r > 0.0
        }
        _ => false,
    }
}

#[inline]
fn sanitize_gravity_scale(v: Option<f32>) -> f32 {
    match v {
        Some(g)
            if g.is_finite()
                && (crate::RIGID_BODY_GRAVITY_SCALE_MIN..=crate::RIGID_BODY_GRAVITY_SCALE_MAX)
                    .contains(&g) =>
        {
            g
        }
        _ => crate::RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    }
}

#[inline]
fn sanitize_linear_damping(v: Option<f32>) -> f32 {
    match v {
        Some(d)
            if d.is_finite()
                && (crate::RIGID_BODY_LINEAR_DAMPING_MIN
                    ..=crate::RIGID_BODY_LINEAR_DAMPING_MAX)
                    .contains(&d) =>
        {
            d
        }
        _ => crate::RIGID_BODY_DEFAULT_LINEAR_DAMPING,
    }
}

#[inline]
fn shape_from_collider(shape: Option<ColliderShape>) -> Option<SharedShape> {
    let s = shape?;
    match s.shape_type {
        ColliderShape::BOX => {
            let [hx, hy, hz] = s.extents;
            if hx.is_finite()
                && hy.is_finite()
                && hz.is_finite()
                && hx > 0.0
                && hy > 0.0
                && hz > 0.0
            {
                Some(SharedShape::cuboid(hx, hy, hz))
            } else {
                None
            }
        }
        ColliderShape::SPHERE => {
            let r = s.extents[0];
            if r.is_finite() && r > 0.0 {
                Some(SharedShape::ball(r))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[inline]
fn pos_is_finite(p: [f64; 3]) -> bool {
    p[0].is_finite()
        && p[1].is_finite()
        && p[2].is_finite()
        && (p[0] as f32).is_finite()
        && (p[1] as f32).is_finite()
        && (p[2] as f32).is_finite()
}

#[inline]
fn vec3_from_f64(p: [f64; 3]) -> Vector3<f32> {
    Vector3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

#[inline]
fn quat_from_xyzw(q: [f32; 4]) -> UnitQuaternion<f32> {
    let norm_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if norm_sq.is_finite() && norm_sq > 1e-8 {
        UnitQuaternion::from_quaternion(Quaternion::new(q[3], q[0], q[1], q[2]))
    } else {
        UnitQuaternion::identity()
    }
}

#[inline]
fn vel_from_delta(delta: [f32; 3], dt_inv: f32) -> Vector3<f32> {
    let vx = delta[0] * dt_inv;
    let vy = delta[1] * dt_inv;
    let vz = delta[2] * dt_inv;
    if vx.is_finite() && vy.is_finite() && vz.is_finite() {
        Vector3::new(vx, vy, vz)
    } else {
        Vector3::zeros()
    }
}

#[inline]
fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn quat_diff_exceeds(a: [f32; 4], b: [f32; 4]) -> bool {
    let dot = (f64::from(a[0]) * f64::from(b[0])
        + f64::from(a[1]) * f64::from(b[1])
        + f64::from(a[2]) * f64::from(b[2])
        + f64::from(a[3]) * f64::from(b[3]))
    .abs();
    !dot.is_finite() || (1.0 - dot) > 1e-4
}

#[inline]
fn quat_diff_micro(a: [f32; 4], b: [f32; 4]) -> bool {
    if a == b {
        return false;
    }
    let dot = (f64::from(a[0]) * f64::from(b[0])
        + f64::from(a[1]) * f64::from(b[1])
        + f64::from(a[2]) * f64::from(b[2])
        + f64::from(a[3]) * f64::from(b[3]))
    .abs();
    !dot.is_finite() || (1.0 - dot) > 1e-10
}
