//! GPU Linear Blend Skinning, BlendShape morph evaluation, First-Person head mask, and
//! bounded bone palette pool (s-1150).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Pre-builds PBS + all 9 static `(RenderMode, CullMode)` lilToon + Outline skinned pipelines.
//! - Pre-allocates bounded bone palette & uniform staging pools (`MAX_SKINNED_AVATARS = 32`,
//!   `MAX_AVATAR_JOINTS = 256`) with zero steady-frame allocations and immediate release on leave,
//!   endpoint switch, or avatar replacement.
//! - Evaluates up to `MAX_ACTIVE_MORPH_TARGETS = 16` simultaneous BlendShapes via CSR sparse
//!   per-vertex deltas and masks local first-person head-descendant vertices fail-closed.
//!
//! Non-guarantees:
//! - Humanoid full-body IK solving (s-1151) or audio lip-sync evaluation (s-1152).
//! - Stencil multi-pass bangs, OIT, triangle-level transparency sorting, or Dual-AST skinning.

#![forbid(unsafe_code)]

mod draw;
mod mesh;
mod palette_pool;
mod params;
mod pipelines;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use mesh::build_sparse_morph_buffers;
pub use mesh::{upload_gpu_skinned_mesh, GpuSkinnedMesh};
#[cfg(test)]
pub use palette_pool::SkinnedPaletteCpuPool;
pub use palette_pool::{SkinnedPalettePool, SkinnedPaletteSlot};
#[cfg(test)]
pub use params::{
    compute_head_joint_mask, head_joint_mask_contains, sanitize_vertex_skin_weights,
    FirstPersonMode, GpuMorphDelta, SkinnedMeshVertex, MAX_ACTIVE_MORPH_TARGETS,
};
pub use params::{
    pack_active_morph_weights, resolve_submesh_first_person_visibility, AvatarViewMode,
    SkinParamsUniform, SKIN_FLAG_APPLY_HEAD_MASK, SKIN_FLAG_APPLY_MORPHS,
};
pub use pipelines::{create_skinned_pipelines, SkinnedPipelines};
#[cfg(test)]
pub use pipelines::{validate_skinned_wgsl, SHADER_SKINNED_PBS_WGSL, SHADER_SKINNED_TOON_WGSL};
