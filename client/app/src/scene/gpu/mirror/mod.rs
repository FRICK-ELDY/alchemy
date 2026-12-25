//! Phase-1 planar mirror reflection pass (`PlanarMirror` on `QuadMesh`).
//!
//! Guarantees:
//! - Evaluates at most one nearest visible front-facing mirror per camera eye (`AvatarsOnly`
//!   budget, bounded RTT resolution `64..=1024`, distance + frustum + backface culling).
//! - Separates mirror pass uniforms into a dedicated [`DrawUniformPool`] so mirror + main
//!   passes never race on GPU `write_buffer` offsets within one command encoder.
//! - Uses Householder reflection + wgpu `[0, 1]` oblique near-plane clipping + flipped cull
//!   mode + `Uniforms::with_mirror_winding(true)` so avatar normals and silhouettes stay exact.
//!
//! Non-guarantees:
//! - Full-world reflection layers, recursive mirror-in-mirror reflections, or > 1 active mirror
//!   per eye (Phase 2).

mod gpu;
mod math;
mod pass;

#[cfg(test)]
mod tests;

pub(in crate::scene::gpu) use gpu::MirrorGpu;
pub(in crate::scene::gpu) use math::{invert_cull_mode, MirrorCandidate};
