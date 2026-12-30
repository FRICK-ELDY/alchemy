//! Shared scene GPU pipelines, dynamic uniform pool, frame synchronization, and world draw pass.
//!
//! Guarantees: single dynamic-offset uniform pool per pass, Epoch Prev/Curr GPU interpolation,
//! and material / light / Dual-AST frame-start sync (`SceneGpu::sync_frame_start`) before `draw_world`.
//! Non-guarantees: swapchain lifecycle or XR compositor ownership (caller-supplied views).

mod draw_pass;
mod draw_prepare;
mod dual_ast_pipeline;
mod frame_sync;
mod init;
mod mirror;
mod primitives;
pub(crate) mod skinned;
mod skinned_sync;
mod toon_bind_group_cache;
mod toon_pipeline;
mod uniform_pool;

#[cfg(test)]
pub(crate) use draw_prepare::presence_outline_mode;
pub use init::SceneGpu;
pub use primitives::{create_depth_view, create_wgpu_for_window};
#[cfg(test)]
pub(super) use primitives::{unit_cube_mesh, unit_sphere_mesh};
#[cfg(test)]
pub(crate) use toon_bind_group_cache::{
    resolve_toon_bind_group_key, static_mesh_draw_base_color, ToonBindGroupCacheIndex,
};
#[cfg(all(test, feature = "headless-gpu-tests"))]
pub(crate) use toon_pipeline::{create_toon_pipelines, ToonPipelines};
#[cfg(test)]
pub(crate) use toon_pipeline::{
    toon_pipeline_variant_desc, toon_pipeline_variant_index, ALL_CULL_MODES, ALL_RENDER_MODES,
    TOON_PIPELINE_VARIANT_COUNT,
};
#[cfg(test)]
pub(crate) use uniform_pool::{
    align_uniform_stride, should_draw_toon_outline, sort_back_to_front_by_dist_sq,
    DrawUniformStaging,
};
