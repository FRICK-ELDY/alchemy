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

mod convert;
mod solver;
mod sync;
#[cfg(test)]
mod tests;

pub use solver::RapierRigidSolver;
