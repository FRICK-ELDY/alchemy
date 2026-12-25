//! Flat Morton LBVH + narrow-phase primitives + raycast / capsule extrude.
//!
//! Guarantees: pointer-free 1D spatial index; **O(n) rebuild** via `(morton, leaf_index)`
//! AABB indexing (x00d8); **tick-local refit** when topology is unchanged; collider kinds
//! limited to Sphere / Capsule / Box / Ray (+ StaticSDF Atom stub); readiness COLLIDER bit
//! gates queries. SceneBudget entries ≤ 4096 (x00a2) is the host LBVH sizing ceiling;
//! authority tick is 60 Hz / 16.6 ms with **1 rebuild + (substeps−1) refits** per tick.
//! Build target < 0.2 ms @ thousands is aspirational; wall-clock is measured by
//! `#[ignore]` timing tests, not CI SLA.
//! Non-guarantees: concave mesh GJK/EPA; asset-compiler SDF generation; exact OBB;
//! Morton order freshness across ticks (depends on per-tick rebuild); Karras parallel build;
//! GlobalAlloc / full-heap zero; LBVH `nodes`/radix/level scratch grows (x0106
//! `hot_grows` counts overlap-pair scratch only — not rebuild buffers);
//! dynamic per-scene Morton bounds (default `SceneBounds` spans `±MAX_GRAB_HIT_DISTANCE` = ±10 km,
//! so 10-bit Morton cells are ~19.5 m wide and dense clusters near the origin fall back to
//! `leaf_index` tie-break while exact leaf AABBs keep collision queries accurate).
//!
//! Safety: `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

mod aabb;
mod cell;
mod lbvh;
mod morton;
mod query;

#[cfg(test)]
mod cone_tests;
#[cfg(test)]
mod tests;

pub use aabb::{collider_world_aabb, Aabb, SceneBounds, StaticSdfAtomRef};
pub use cell::{CellId, CELL_HYSTERESIS_M, CELL_SIZE_M};
pub use lbvh::{collect_overlap_pairs, FlatLbvh, LbvhNode};
pub use morton::{morton_code30, radix_sort_morton, radix_sort_morton_with_scratch};
pub use query::{extrude_capsule, ray_aabb, ray_collider, raycast, RayHit};
