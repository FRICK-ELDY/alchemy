//! `SpatialLensGpu` state ownership and initialization.
//!
//! Guarantees: initializes all render pipelines, atlases, storage/uniform buffers,
//! bind groups, and pre-allocated LOD1 bake slots so the first frame avoids stalls.
//! Non-guarantees: per-frame upload, surface caching, LOD1 baking, or draw ordering
//! (implemented in sibling modules).

use anyhow::Result;
use glam::Mat4;

use super::super::prim::{GpuPanelHeader, GpuUiPrim};
use super::atlas::{
    create_msdf_atlas, create_raster_atlas, create_thumbnail_atlas, create_tier2_atlas,
    empty_storage, empty_uniform, make_bind_group, AtlasBind,
};
use super::lod1_bake::{BAKE_MAX_EDGE, BAKE_POOL};
use super::pipeline_builders::{
    create_lod1_and_mip_pipelines, create_main_pipelines, BakeSlot, PanelDraw, SurfaceCacheSlot,
    FRAME_DYNAMIC_ALIGN,
};

pub struct SpatialLensGpu {
    pub(super) surface_format: wgpu::TextureFormat,
    pub(super) color_pipeline: wgpu::RenderPipeline,
    /// Same shaders as color; RGBA8 target, no depth (LOD1 bake · x0104).
    pub(super) bake_pipeline: wgpu::RenderPipeline,
    /// Same shaders as color; `surface_format` (sRGB-matched) target, no depth (#574).
    pub(super) surface_bake_pipeline: wgpu::RenderPipeline,
    pub(super) lod1_pipeline: wgpu::RenderPipeline,
    pub(super) lod2_pipeline: wgpu::RenderPipeline,
    pub(super) depth_pipeline: wgpu::RenderPipeline,
    pub(super) mip_blit_pipeline: wgpu::RenderPipeline,
    pub(super) bind_group_layout: wgpu::BindGroupLayout,
    pub(super) lod1_bgl: wgpu::BindGroupLayout,
    pub(super) mip_bgl: wgpu::BindGroupLayout,
    pub(super) frame_buf: wgpu::Buffer,
    /// LOD1 bake-only frame UBO (never overwritten by display VP · x0104).
    pub(super) bake_frame_buf: wgpu::Buffer,
    pub(super) panel_buf: wgpu::Buffer,
    pub(super) prim_buf: wgpu::Buffer,
    pub(super) msdf_view: wgpu::TextureView,
    pub(super) msdf_samp: wgpu::Sampler,
    pub(super) raster_view: wgpu::TextureView,
    /// Boards Tier2 (KB / candidates / Context) — WGSL `@binding(6)`.
    pub(super) tier2_tex: wgpu::Texture,
    pub(super) tier2_view: wgpu::TextureView,
    /// Dash-only Tier2 — WGSL `@binding(7)` (issue #316 atlas split).
    pub(super) tier2_dash_tex: wgpu::Texture,
    pub(super) tier2_dash_view: wgpu::TextureView,
    /// Dynamic RGBA8 catalog thumbnail atlas — WGSL `@binding(8)` (s-992).
    pub(super) thumbnail_tex: wgpu::Texture,
    pub(super) thumbnail_view: wgpu::TextureView,
    pub(super) bind_group: wgpu::BindGroup,
    /// Same atlas/panel/prim bindings as `bind_group`, but uniform = `bake_frame_buf`.
    pub(super) bake_bind_group: wgpu::BindGroup,
    pub(super) bake_samp: wgpu::Sampler,
    pub(super) bake_slots: Vec<BakeSlot>,
    /// Round-robin index when steal is required (pool exhausted).
    pub(super) bake_steal_cursor: usize,
    /// Last seen lod_level per storage index (bake enter detection).
    pub(super) last_lod_by_storage: Vec<u32>,
    pub(super) panel_cap: u64,
    pub(super) prim_cap: u64,
    pub(super) frame_slot_cap: u64,
    pub(super) panels: Vec<PanelDraw>,
    /// Last uploaded headers (CPU mirror for dirty gate).
    pub(super) last_headers: Vec<GpuPanelHeader>,
    /// Last uploaded prims (CPU mirror for dirty / partial gate).
    pub(super) last_prims: Vec<GpuUiPrim>,
    /// Reused each `draw` (back-to-front indices into `panels`).
    pub(super) draw_order: Vec<usize>,
    /// Reused each `draw` (256B-aligned frame UBO staging).
    pub(super) frame_staging: Vec<u8>,
    /// Reused bake UBO staging (one slot per bake pool entry).
    pub(super) bake_frame_staging: Vec<u8>,
    /// Reused each `draw_with_overrides` (per-storage view_proj · x00fa).
    pub(super) vp_by_storage: Vec<Mat4>,
    /// Reused each `draw_with_overrides` (screen-space sort flags).
    pub(super) screen_by_storage: Vec<bool>,
    /// Reused LOD1 panel indices (avoid per-frame alloc · x0104).
    pub(super) lod1_scratch: Vec<usize>,
    /// Dirty-gated 1:1 sRGB-matched offscreen surface cache (Desktop Dash static layer · #574).
    pub(super) surface_cache: Option<SurfaceCacheSlot>,
}

impl SpatialLensGpu {
    /// Borrow the shared Tier-1 static MSDF atlas texture view and sampler (s-913).
    pub fn msdf_atlas(&self) -> (&wgpu::TextureView, &wgpu::Sampler) {
        (&self.msdf_view, &self.msdf_samp)
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let main = create_main_pipelines(device, surface_format);
        let lod1_mip = create_lod1_and_mip_pipelines(device, surface_format);

        let frame_slot_cap = 16u64;
        let frame_buf = empty_uniform(
            device,
            "spatial-lens-frame",
            frame_slot_cap * FRAME_DYNAMIC_ALIGN,
        );
        let bake_frame_buf = empty_uniform(
            device,
            "spatial-lens-bake-frame",
            BAKE_POOL as u64 * FRAME_DYNAMIC_ALIGN,
        );

        let (msdf_view, msdf_samp) = create_msdf_atlas(device, queue);
        let raster_view = create_raster_atlas(device, queue);
        let (tier2_tex, tier2_view) =
            create_tier2_atlas(device, queue, "spatial-lens-tier2-boards-atlas");
        let (tier2_dash_tex, tier2_dash_view) =
            create_tier2_atlas(device, queue, "spatial-lens-tier2-dash-atlas");
        let (thumbnail_tex, thumbnail_view) = create_thumbnail_atlas(device, queue);

        let panel_cap = 16u64;
        let prim_cap = 2048u64;
        let panel_buf = empty_storage(
            device,
            "spatial-lens-panels",
            panel_cap * std::mem::size_of::<GpuPanelHeader>() as u64,
        );
        let prim_buf = empty_storage(
            device,
            "spatial-lens-prims",
            prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
        );
        let atlas = AtlasBind {
            msdf_view: &msdf_view,
            msdf_samp: &msdf_samp,
            raster_view: &raster_view,
            tier2_view: &tier2_view,
            tier2_dash_view: &tier2_dash_view,
            thumbnail_view: &thumbnail_view,
        };
        let bind_group = make_bind_group(
            device,
            &main.bind_group_layout,
            &frame_buf,
            &panel_buf,
            &prim_buf,
            atlas,
        );
        let bake_bind_group = make_bind_group(
            device,
            &main.bind_group_layout,
            &bake_frame_buf,
            &panel_buf,
            &prim_buf,
            atlas,
        );

        let mut gpu = Self {
            surface_format,
            color_pipeline: main.color_pipeline,
            bake_pipeline: main.bake_pipeline,
            surface_bake_pipeline: main.surface_bake_pipeline,
            lod1_pipeline: lod1_mip.lod1_pipeline,
            lod2_pipeline: main.lod2_pipeline,
            depth_pipeline: main.depth_pipeline,
            mip_blit_pipeline: lod1_mip.mip_blit_pipeline,
            bind_group_layout: main.bind_group_layout,
            lod1_bgl: lod1_mip.lod1_bgl,
            mip_bgl: lod1_mip.mip_bgl,
            frame_buf,
            bake_frame_buf,
            panel_buf,
            prim_buf,
            msdf_view,
            msdf_samp,
            raster_view,
            tier2_tex,
            tier2_view,
            tier2_dash_tex,
            tier2_dash_view,
            thumbnail_tex,
            thumbnail_view,
            bind_group,
            bake_bind_group,
            bake_samp: lod1_mip.bake_samp,
            bake_slots: Vec::new(),
            bake_steal_cursor: 0,
            last_lod_by_storage: Vec::new(),
            panel_cap,
            prim_cap,
            frame_slot_cap,
            panels: Vec::new(),
            last_headers: Vec::new(),
            last_prims: Vec::new(),
            draw_order: Vec::new(),
            frame_staging: Vec::new(),
            bake_frame_staging: vec![0u8; BAKE_POOL * FRAME_DYNAMIC_ALIGN as usize],
            vp_by_storage: Vec::new(),
            screen_by_storage: Vec::new(),
            lod1_scratch: Vec::new(),
            surface_cache: None,
        };
        // Pre-allocate bake pool at max edge so first LOD1 frame avoids stall.
        for _ in 0..BAKE_POOL {
            let slot = gpu.create_bake_slot(device, BAKE_MAX_EDGE);
            gpu.bake_slots.push(slot);
        }
        Ok(gpu)
    }
}
