//! 64B cache-line-aligned sibling-pair Morton BVH2 + watertight AABB/triangle raycast +
//! narrow-phase primitives + capsule extrude.
//!
//! Guarantees:
//! - Pointer-free 1D spatial index backed by 64B-aligned sibling pairs
//!   ([`Bvh2NodePair`]: `32B` [`Bvh2Node`] × 2, `size_of == 64`, `align_of == 64` fixed by
//!   compile-time `const` asserts) and recursion-free fixed-stack iterative traversal.
//! - **O(n) rebuild** via `(morton, leaf_index)` AABB indexing (x00d8) with resident scratch
//!   reuse; **tick-local fail-closed refit** when topology is unchanged.
//! - **Watertight ray–AABB** (Ize 2013 `tmax` ULP guard + `±0.0` axis-parallel closed-interval
//!   containment) and **Watertight ray–triangle** (Woop–Benthin–Wald 2013 with `f64` fallback),
//!   fail-closed on non-finite inputs, zero-length direction, and negative `t_max`.
//! - Collider kinds limited to Sphere / Capsule / Box / Cone / Ray (+ StaticSDF Atom stub);
//!   readiness COLLIDER bit gates queries. SceneBudget entries ≤ 4096 (x00a2) is the host
//!   LBVH sizing ceiling; authority tick is 60 Hz / 16.6 ms with **1 rebuild + (substeps−1) refits**
//!   per tick.
//!
//! Non-guarantees:
//! - GPU ray tracing / `VK_KHR_ray_query`; concave mesh GJK/EPA / real-time deformable refit;
//!   CCD; asset-compiler SDF generation; cross-architecture bit-identical `f32` results;
//!   Karras parallel build; GlobalAlloc / full-heap zero; dynamic per-scene Morton bounds.
//!
//! Safety: `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

mod aabb;
mod bvh2_node;
mod cell;
mod extrude;
mod lbvh;
mod lbvh_overlap;
mod morton;
mod query;
mod watertight;

#[cfg(test)]
mod cone_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod watertight_tests;

pub use aabb::{collider_world_aabb, Aabb, SceneBounds, StaticSdfAtomRef};
pub use bvh2_node::{Bvh2Node, Bvh2NodePair};
pub use cell::{CellId, CELL_HYSTERESIS_M, CELL_SIZE_M};
pub use extrude::extrude_capsule;
pub use lbvh::FlatLbvh;
pub use lbvh_overlap::collect_overlap_pairs;
pub use morton::{morton_code30, radix_sort_morton, radix_sort_morton_with_scratch};
pub use query::{ray_aabb, ray_collider, raycast, RayHit};
pub use watertight::{ray_aabb_watertight, ray_triangle_watertight, TriangleHit, WatertightRay};
