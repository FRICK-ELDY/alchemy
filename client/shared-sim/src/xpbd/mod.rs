//! Native XPBD solver over EpochPrev / EpochCurr tapes.
//!
//! Guarantees: position-based constraints (no force blow-up); Grab via GRABBED bit;
//! sleeping / dirty bitsets for sparse work; finite gate on writes;
//! with `bounds: Some`, LBVH **rebuild on substep 0** then **refit** (x00d8);
//! hot-path sheet/scratch Vec reuse via [`crate::tape::EpochHotGrowCounter`] (x0106) — capacity-stable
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

mod constraints;
mod step;
mod world;

#[cfg(test)]
mod tests;

pub use constraints::{
    color_constraints, contact_constraints_from_lbvh_into, grab_constraint_rows_into,
    solve_distance_batches,
};
pub use step::step;
pub use world::{
    extract_dirty_deltas, predict_integrate, sync_prev_capacity, update_sleeping, TransformDelta,
    XpbdWorld,
};
