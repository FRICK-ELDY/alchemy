//! RigidSolver — Ring 2 Step 2 rigid-body boundary (x00e9 / s-787 / s-790).
//!
//! Guarantees: object-safe [`RigidSolver`] trait + [`NoopRigidSolver`];
//! unified [`COMP_RIGID_BODY`] (`1 << 3`, re-exported from [`crate::sim_arena::COMP_RIGID_BODY`]);
//! [`AvbdRigidSolver`] (s-790 Phase B, pure `glam`, always compiled) implements the same trait;
//! optional `rapier` feature provides `RapierRigidSolver` (Phase A bridge) with all `rapier3d`
//! types kept private.
//! Non-guarantees: Scale / CCU KPI; replacing [`crate::xpbd`] for non-`RigidBody` legacy rows.
//!
//! # Ring 2 placement
//!
//! Tick loop calls **[`step2_rigid`]** (canonical Step 2 entry).
//! [`RigidSolver::step`] is the implementor surface only. `host-server` wires
//! [`AvbdRigidSolver`] by default at Ring 2 Step 2 for `RigidBody`-driven rows (s-790 Phase B;
//! optional `rapier` feature switches to `RapierRigidSolver` for comparison),
//! while legacy non-`RigidBody` rows remain on [`crate::xpbd::step`]. Stable contract:
//! state injected into `Self`; see [`RigidSolver`].

#![forbid(unsafe_code)]

mod avbd;
#[cfg(feature = "rapier")]
mod rapier;
mod solver;

pub use avbd::AvbdRigidSolver;
#[cfg(feature = "rapier")]
pub use rapier::RapierRigidSolver;
pub use solver::{step2_rigid, NoopRigidSolver, RigidSolver, COMP_RIGID_BODY};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_step_is_callable() {
        let mut noop = NoopRigidSolver;
        // Canonical tick entry (not RigidSolver::step directly).
        step2_rigid(&mut noop, 1.0 / 60.0);
    }

    #[test]
    fn comp_rigid_body_matches_sim_arena_bit() {
        assert_eq!(COMP_RIGID_BODY, crate::sim_arena::COMP_RIGID_BODY);
        assert_eq!(COMP_RIGID_BODY, 1 << 3);
    }

    #[test]
    fn dyn_rigid_solver_accepts_noop() {
        let mut boxed: Box<dyn RigidSolver> = Box::new(NoopRigidSolver);
        step2_rigid(boxed.as_mut(), 0.016);
    }

    #[test]
    fn avbd_solver_is_usable_as_dyn_rigid_solver() {
        let mut boxed: Box<dyn RigidSolver> = Box::new(AvbdRigidSolver::new());
        step2_rigid(boxed.as_mut(), 0.016);
    }
}
