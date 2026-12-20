//! Ring 3 epoch view — GPU interpolate, Hierarchy virtual scroll, Tape X-Ray.
//!
//! Guarantees: GPU path is appearance-only (no readback); Hierarchy walks
//! `euler_order` with O(1) collapse skips (x0094 Settings mount); X-Ray formats ReadinessMask / Prev /
//! Curr / depth / Morton for the selected `row_id`; SceneGpu binds interpolate
//! buffers from published faces (x0090) and draws mesh/box TRS from `out`
//! storage (x0091; full active pack).
//! Display α / PrevCurr / CPU pose cache are frozen once per display frame
//! ([`EpochViewState::begin_display_frame`]); Grab/GPU/color/eye share that snap (x0092).
//! Non-guarantees: WorldRoot Lens sync / Tear-Off; color on tape; topology-driven draw; TPS/Live camera.
//! Spatial Hierarchy/Inspector personal panels: see `spatial_lens` (x00ba–x00bd).

mod display;
mod gpu;
mod hierarchy;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub use display::{build_display_frame, build_display_frame_with_alpha};
pub use display::{DisplayFrame, EpochViewState};
#[cfg(test)]
pub use gpu::{aligned_row_ids, pack_aligned_gpu_faces};
pub use gpu::{
    create_interpolate_pipeline, fill_entity_pack_index, make_interp_bind_group, EpochGpuBuffers,
    GpuEpochRow, PACK_INDEX_MODEL_OVERRIDE,
};
pub use hierarchy::{
    clear_hierarchy_collapsed_rows, scrub_hierarchy_collapsed, scrub_xray_row,
    sync_topology_flat_roots,
};
