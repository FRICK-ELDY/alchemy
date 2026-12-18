//! RigidSolver trait + Noop (x00e9 Phase 3 boundary / s-787 bit unification).
//!
//! Guarantees: object-safe [`RigidSolver`] step hook; [`NoopRigidSolver`];
//! single-source [`COMP_RIGID_BODY`] bit re-exported from [`crate::sim_arena::COMP_RIGID_BODY`].
//! Non-guarantees: concrete solver implementation details (see `avbd` / optional `rapier`).

#![forbid(unsafe_code)]

/// Component mask bit for rigid bodies, unified with [`crate::sim_arena::COMP_RIGID_BODY`] (`1 << 3`, s-787).
pub use crate::sim_arena::COMP_RIGID_BODY;

/// Ring 2 Step 2 rigid-body plug-in point.
///
/// **Stable contract (x00e9):** implementors own Work / sheet / collider
/// handles inside `Self` (ctor or setter injection). The trait surface is
/// `step(dt)` only ([`Self::step`]) — call-site face slices are **not** part
/// of this boundary. A later slice that needs shared borrow-at-call would
/// introduce a new trait / context type rather than silently widening this one.
pub trait RigidSolver {
    /// Advance rigid bodies for one tick (see trait contract above).
    ///
    /// [`NoopRigidSolver`] leaves the live Native XPBD path unchanged.
    /// Tick callers should use [`step2_rigid`] (canonical Ring 2 entry).
    fn step(&mut self, dt: f64);
}

/// Default Step 2 plug-in: no-op (host tick remains unwired / Native XPBD).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoopRigidSolver;

impl RigidSolver for NoopRigidSolver {
    fn step(&mut self, _dt: f64) {}
}

/// Canonical Ring 2 **Step 2** call-site entry (named hook for host wiring).
///
/// Forwards to [`RigidSolver::step`]. Prefer this over calling `step` directly
/// from the tick loop so the Step 2 seam stays searchable. `host-server` calls
/// this entry with `AvbdRigidSolver` by default (s-790 Phase B; optional `rapier` feature for comparison).
#[inline]
pub fn step2_rigid<S: RigidSolver + ?Sized>(solver: &mut S, dt: f64) {
    solver.step(dt);
}
