//! Instanced Spatial Lens GPU (x00f8 S1–S4 / foundation F2 / x0104 F5.2).
//!
//! Guarantees: naga-valid WGSL; 1 prim = 1 quad; LOD0 / LOD1 bake / LOD2;
//! per panel **color then depth shell**; **view-space Z back-to-front** (premul α, §3.1);
//! upload headers/prims with **dirty gate** (unchanged → no `write_buffer`); prim
//! **partial runs** when few slots change (headers are full-write only); Skip frames
//! also skip CPU mirror re-`extend`; cached bind group; premul α without depth write
//! on color pass; Tier-1 Static MSDF atlas bind; LOD1 dirty-gated panel bake + mips.
//! Bake uniforms live in a **dedicated** `bake_frame_buf` so display `frame_buf` writes
//! cannot clobber bake `view_proj` before GPU execute (wgpu `write_buffer` is CPU-before-submit).
//!
//! Depth shell intent: seal panel depth for later world / opaque readers in the frame.
//! Classic “draw near first → skip far FS” Early-Z does **not** apply between translucent
//! panels here — BTF color order is required for correct α; shell still runs after each
//! panel so the depth buffer ends consistent.
//!
//! Non-guarantees: XR CompositionLayerQuad; multi-eye UBO split;
//! Context / KB / candidates still CPU-pack every draw (Dash clean-frame pack skip is in
//! [`crate::system_ui::dash_panel`] via [`crate::system_ui::DashPackKey`], issue #316);
//! **live DirectNumber while LOD1** — bake freezes on enter / panel `dimensions` change only
//! (stale numbers are correct; no per-frame rebake/mip hitch);
//! **> `BAKE_POOL` concurrent LOD1 panels** — round-robin steal; stolen boards may flicker
//! between bake plate and direct prims (not a hard capacity guarantee);
//! sharing one FontSystem / CPU pixel buffer across the two Tier2 atlases (future).

#![forbid(unsafe_code)]

mod atlas;
mod draw;
mod lod1_bake;
mod pipeline;
mod pipeline_builders;
mod surface_cache;
mod upload;
mod upload_plan;

#[cfg(test)]
mod color_pipeline_tests;
#[cfg(test)]
mod tests;

pub use atlas::Tier2GpuSlot;
pub use pipeline::SpatialLensGpu;
#[cfg(test)]
pub use pipeline_builders::{
    validate_instanced_prim_wgsl, validate_lod1_plate_wgsl, validate_mip_blit_wgsl, FS_DEPTH,
    FS_LOD2, FS_PRIM, VS_PLATE, VS_PRIM,
};
pub use surface_cache::SurfaceCacheKey;
#[cfg(test)]
pub use surface_cache::{
    clamp_surface_cache_dims, surface_cache_slot_matches, SURFACE_CACHE_MAX_EDGE,
};
#[cfg(test)]
pub use upload_plan::{decide_upload, plan_prim_upload, PrimUploadPlan, UploadReport};
