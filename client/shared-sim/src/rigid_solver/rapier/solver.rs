//! `RapierRigidSolver` state, construction, gravity configuration, and `RigidSolver::step`.

use std::collections::HashMap;

use rapier3d::na::Vector3;
use rapier3d::prelude::{
    BroadPhaseMultiSap, CCDSolver, ColliderBuilder, ColliderHandle, ColliderSet, ImpulseJointSet,
    IntegrationParameters, IslandManager, MultibodyJointSet, NarrowPhase, PhysicsPipeline,
    RigidBodyHandle, RigidBodySet,
};

use super::super::RigidSolver;

/// Standard Earth gravity acceleration (`m/s²`, -Y) for Phase A rigid-body dynamics.
const GRAVITY_Y: f32 = -9.81;

/// Half-thickness of the static ground slab whose top surface lies at `y = 0.0`.
const GROUND_HALF_Y: f32 = 0.5;
const GROUND_HALF_XZ: f32 = 10_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TrackedRow {
    pub body: RigidBodyHandle,
    pub collider: ColliderHandle,
    pub generation: u32,
    pub is_dynamic: bool,
    pub shape_type: u32,
    pub extents: [f32; 3],
    pub offset: [f32; 3],
    pub inv_mass: f64,
    pub gravity_scale: f32,
    pub last_written_pos: [f64; 3],
    pub last_written_rot: [f32; 4],
}

/// Phase A Rapier-backed [`RigidSolver`] (s-790).
///
/// All `rapier3d` handles and pipelines are private to this struct so callers
/// interact exclusively via [`crate::tape::EpochSheet`] and [`super::super::step2_rigid`].
pub struct RapierRigidSolver {
    pipeline: PhysicsPipeline,
    integration_parameters: IntegrationParameters,
    pub(super) island_manager: IslandManager,
    broad_phase: BroadPhaseMultiSap,
    narrow_phase: NarrowPhase,
    pub(super) bodies: RigidBodySet,
    pub(super) colliders: ColliderSet,
    pub(super) impulse_joints: ImpulseJointSet,
    pub(super) multibody_joints: MultibodyJointSet,
    ccd_solver: CCDSolver,
    pub(super) rows: HashMap<u32, TrackedRow>,
    gravity: [f32; 3],
    pub(super) has_active_dynamic: bool,
    pub(super) stale_scratch: Vec<u32>,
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
