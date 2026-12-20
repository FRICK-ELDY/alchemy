//! XPBD substep orchestration: predict → broadphase/contacts → color → solve → sleep.

use crate::tape::XpbdConstraintRow;
use crate::topology::FlatTopology;

use super::constraints::{
    color_constraints, contact_constraints_from_lbvh_into, grab_constraint_rows_into,
    solve_distance_batches,
};
use super::world::{predict_integrate, update_sleeping, XpbdWorld};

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
