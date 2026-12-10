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
//! **> [`BAKE_POOL`] concurrent LOD1 panels** — round-robin steal; stolen boards may flicker
//! between bake plate and direct prims (not a hard capacity guarantee);
//! sharing one FontSystem / CPU pixel buffer across the two Tier2 atlases (future).

#![forbid(unsafe_code)]

use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use alchemy_ui_text::{Tier2DirtyRect, TIER2_ATLAS_SIZE};

use super::msdf::{bake_raster_atlas, bake_static_atlas, ATLAS_SIZE};
use super::prim::{GpuPanelHeader, GpuUiPrim};
use super::shaders::{instanced_prim_wgsl, lod1_plate_wgsl, mip_blit_wgsl};

pub const VS_PRIM: &str = "vs_prim_quad";
pub const FS_PRIM: &str = "fs_prim";
pub const VS_PLATE: &str = "vs_panel_plate";
pub const FS_LOD2: &str = "fs_lod2";
pub const FS_DEPTH: &str = "fs_depth_mask";
pub const VS_LOD1: &str = "vs_lod1_plate";
pub const FS_LOD1: &str = "fs_lod1";
pub const VS_MIP_BLIT: &str = "vs_fullscreen_blit";
pub const FS_MIP_BLIT: &str = "fs_mip_blit";

/// Logical frame uniform (mat4x4 + 4×u32). Dynamic-offset slots are 256B-aligned.
const FRAME_UNIFORM_SIZE: u64 = 80;
const FRAME_DYNAMIC_ALIGN: u64 = 256;
/// Prefer full prim rewrite when dirty runs exceed this (few large writes beat many tiny ones).
const MAX_PARTIAL_PRIM_RUNS: usize = 8;
/// Concurrent LOD1 bake RT slots. Beyond this, steal round-robins (flicker possible).
const BAKE_POOL: usize = 4;
const BAKE_MAX_EDGE: u32 = 512;
const BAKE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Max edge for 1:1 physical-pixel surface cache textures (#574).
const SURFACE_CACHE_MAX_EDGE: u32 = 4096;
/// Reject near-singular panel poses for bake (avoid NaN VP polluting the slot).
const BAKE_INV_DET_EPS: f32 = 1e-8;

/// Cache identity for an offscreen panel surface texture (#574).
///
/// Generic over content — `SpatialLensGpu` owns texture allocation, baking, and
/// compositing without knowing what UI lives inside the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceCacheKey {
    pub content_id: u64,
    pub epoch_a: u64,
    pub epoch_b: u64,
    pub width: u32,
    pub height: u32,
}

struct SurfaceCacheSlot {
    /// Keeps GPU allocation alive for views / bind groups.
    #[allow(dead_code)]
    texture: wgpu::Texture,
    sample_view: wgpu::TextureView,
    mip0_view: wgpu::TextureView,
    /// Dedicated bake buffers (isolated from main-pass upload buffers).
    bake_frame_buf: wgpu::Buffer,
    bake_panel_buf: wgpu::Buffer,
    bake_prim_buf: wgpu::Buffer,
    bake_prim_cap: u64,
    bake_bind_group: wgpu::BindGroup,
    /// Display bind group referencing main `frame_buf`, `panel_buf`, `sample_view`, `bake_samp`.
    display_bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    key: Option<SurfaceCacheKey>,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniforms {
    view_proj: [[f32; 4]; 4],
    /// Index into the GPU `panels` storage buffer (not draw-order index).
    panel_index: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

#[derive(Clone, Copy)]
struct PanelDraw {
    /// Storage-buffer panel index (stable across back-to-front reorder).
    storage_index: u32,
    lod_level: u32,
    prim_count: u32,
    /// World translation of the panel (column 3 of `world_matrix`).
    world_pos: [f32; 3],
    /// Assigned bake pool index when `lod_level == 1` and bake is valid.
    bake_slot: Option<u8>,
}

impl PanelDraw {
    /// True when this panel emits color (and therefore a depth shell).
    #[inline]
    fn draws_color(self) -> bool {
        if self.lod_level >= 2 {
            true
        } else if self.lod_level == 1 {
            self.bake_slot.is_some() || self.prim_count > 0
        } else {
            self.prim_count > 0
        }
    }
}

struct BakeSlot {
    /// Keeps GPU allocation alive for views / bind groups.
    #[allow(dead_code)]
    texture: wgpu::Texture,
    /// Full mip chain for LOD1 sampling.
    sample_view: wgpu::TextureView,
    /// Mip 0 render target.
    mip0_view: wgpu::TextureView,
    /// Per-mip views for downsample chain (len == mip_count).
    mip_views: Vec<wgpu::TextureView>,
    /// `mip_blit_bgs[i]` samples `mip_views[i]` when writing `mip_views[i+1]`.
    mip_blit_bgs: Vec<wgpu::BindGroup>,
    display_bind_group: wgpu::BindGroup,
    #[allow(dead_code)]
    size: u32,
    assigned: Option<u32>,
    valid: bool,
    needs_bake: bool,
}

/// Parse + validate instanced prim WGSL (x00f8 S1).
#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_instanced_prim_wgsl() -> Result<(), String> {
    validate_wgsl_entries(
        instanced_prim_wgsl(),
        &[VS_PRIM, FS_PRIM, VS_PLATE, FS_LOD2, FS_DEPTH],
    )
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_lod1_plate_wgsl() -> Result<(), String> {
    validate_wgsl_entries(lod1_plate_wgsl(), &[VS_LOD1, FS_LOD1])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_mip_blit_wgsl() -> Result<(), String> {
    validate_wgsl_entries(mip_blit_wgsl(), &[VS_MIP_BLIT, FS_MIP_BLIT])
}

/// What `upload` will transfer for the prim storage buffer (x00f8 S4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrimUploadPlan {
    /// Identical to last upload — no `write_buffer`.
    Skip,
    /// Length change, more than [`MAX_PARTIAL_PRIM_RUNS`] runs, or **strict
    /// majority** dirty (`dirty * 2 > n`) — rewrite `[0, len)`. Exactly half
    /// dirty stays Partial.
    Full,
    /// Contiguous dirty runs as `(start_index, count)`.
    Partial(Vec<(u32, u32)>),
}

/// Result of one `SpatialLensGpu::upload` (contract / tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UploadReport {
    pub headers_written: bool,
    pub prim_bytes_written: u64,
    pub prim_full_rewrite: bool,
}

/// Plan prim `write_buffer` ranges from previous vs next CPU copies.
pub fn plan_prim_upload(prev: &[GpuUiPrim], next: &[GpuUiPrim]) -> PrimUploadPlan {
    if prev == next {
        return PrimUploadPlan::Skip;
    }
    if prev.len() != next.len() {
        return PrimUploadPlan::Full;
    }
    let mut runs = Vec::new();
    let mut i = 0u32;
    let n = next.len() as u32;
    while i < n {
        if prev[i as usize] == next[i as usize] {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < n && prev[i as usize] != next[i as usize] {
            i += 1;
        }
        runs.push((start, i - start));
        if runs.len() > MAX_PARTIAL_PRIM_RUNS {
            return PrimUploadPlan::Full;
        }
    }
    if runs.is_empty() {
        return PrimUploadPlan::Skip;
    }
    let dirty: u32 = runs.iter().map(|(_, c)| *c).sum();
    // Strict majority dirty → one full write beats many / large partials.
    if dirty.saturating_mul(2) > n {
        PrimUploadPlan::Full
    } else {
        PrimUploadPlan::Partial(runs)
    }
}

/// Pure upload decision (no GPU). Returns the prim plan **and** matching report
/// so callers cannot diverge write vs accounting. `caps_rebuilt` forces header
/// write + prim Full when non-empty (new storage buffers are blank).
pub fn decide_upload(
    last_headers: &[GpuPanelHeader],
    last_prims: &[GpuUiPrim],
    headers: &[GpuPanelHeader],
    prims: &[GpuUiPrim],
    caps_rebuilt: bool,
) -> (UploadReport, PrimUploadPlan) {
    let mut report = UploadReport::default();
    let headers_changed = caps_rebuilt || last_headers != headers;
    if headers_changed && !headers.is_empty() {
        report.headers_written = true;
    }

    let plan = if caps_rebuilt {
        if prims.is_empty() {
            PrimUploadPlan::Skip
        } else {
            PrimUploadPlan::Full
        }
    } else {
        plan_prim_upload(last_prims, prims)
    };

    let prim_stride = std::mem::size_of::<GpuUiPrim>() as u64;
    match &plan {
        PrimUploadPlan::Skip => {}
        PrimUploadPlan::Full => {
            if !prims.is_empty() {
                report.prim_bytes_written = prim_stride * prims.len() as u64;
                report.prim_full_rewrite = true;
            }
        }
        PrimUploadPlan::Partial(runs) => {
            for &(_, count) in runs {
                report.prim_bytes_written += prim_stride * u64::from(count);
            }
        }
    }
    (report, plan)
}

fn validate_wgsl_entries(source: &str, entries: &[&str]) -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(source).map_err(|e| e.to_string())?;
    for name in entries {
        if !module.entry_points.iter().any(|ep| ep.name == *name) {
            return Err(format!("missing entry point {name}"));
        }
    }
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    );
    validator.validate(&module).map_err(|e| e.to_string())?;
    Ok(())
}

pub struct SpatialLensGpu {
    surface_format: wgpu::TextureFormat,
    color_pipeline: wgpu::RenderPipeline,
    /// Same shaders as color; RGBA8 target, no depth (LOD1 bake · x0104).
    bake_pipeline: wgpu::RenderPipeline,
    /// Same shaders as color; `surface_format` (sRGB-matched) target, no depth (#574).
    surface_bake_pipeline: wgpu::RenderPipeline,
    lod1_pipeline: wgpu::RenderPipeline,
    lod2_pipeline: wgpu::RenderPipeline,
    depth_pipeline: wgpu::RenderPipeline,
    mip_blit_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    lod1_bgl: wgpu::BindGroupLayout,
    mip_bgl: wgpu::BindGroupLayout,
    frame_buf: wgpu::Buffer,
    /// LOD1 bake-only frame UBO (never overwritten by display VP · x0104).
    bake_frame_buf: wgpu::Buffer,
    panel_buf: wgpu::Buffer,
    prim_buf: wgpu::Buffer,
    msdf_view: wgpu::TextureView,
    msdf_samp: wgpu::Sampler,
    raster_view: wgpu::TextureView,
    /// Boards Tier2 (KB / candidates / Context) — WGSL `@binding(6)`.
    tier2_tex: wgpu::Texture,
    tier2_view: wgpu::TextureView,
    /// Dash-only Tier2 — WGSL `@binding(7)` (issue #316 atlas split).
    tier2_dash_tex: wgpu::Texture,
    tier2_dash_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// Same atlas/panel/prim bindings as `bind_group`, but uniform = `bake_frame_buf`.
    bake_bind_group: wgpu::BindGroup,
    bake_samp: wgpu::Sampler,
    bake_slots: Vec<BakeSlot>,
    /// Round-robin index when steal is required (pool exhausted).
    bake_steal_cursor: usize,
    /// Last seen lod_level per storage index (bake enter detection).
    last_lod_by_storage: Vec<u32>,
    panel_cap: u64,
    prim_cap: u64,
    frame_slot_cap: u64,
    panels: Vec<PanelDraw>,
    /// Last uploaded headers (CPU mirror for dirty gate).
    last_headers: Vec<GpuPanelHeader>,
    /// Last uploaded prims (CPU mirror for dirty / partial gate).
    last_prims: Vec<GpuUiPrim>,
    /// Reused each `draw` (back-to-front indices into `panels`).
    draw_order: Vec<usize>,
    /// Reused each `draw` (256B-aligned frame UBO staging).
    frame_staging: Vec<u8>,
    /// Reused bake UBO staging (one slot per bake pool entry).
    bake_frame_staging: Vec<u8>,
    /// Reused each `draw_with_overrides` (per-storage view_proj · x00fa).
    vp_by_storage: Vec<Mat4>,
    /// Reused each `draw_with_overrides` (screen-space sort flags).
    screen_by_storage: Vec<bool>,
    /// Reused LOD1 panel indices (avoid per-frame alloc · x0104).
    lod1_scratch: Vec<usize>,
    /// Dirty-gated 1:1 sRGB-matched offscreen surface cache (Desktop Dash static layer · #574).
    surface_cache: Option<SurfaceCacheSlot>,
}

impl SpatialLensGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spatial-lens-instanced-prim"),
            source: wgpu::ShaderSource::Wgsl(instanced_prim_wgsl().into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spatial-lens-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spatial-lens-pl"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let color_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spatial-lens-instanced-color"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(VS_PRIM),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(FS_PRIM),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let lod2_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spatial-lens-lod2"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(VS_PLATE),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(FS_LOD2),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spatial-lens-depth-shell"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(VS_PLATE),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(FS_DEPTH),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let bake_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spatial-lens-lod1-bake"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(VS_PRIM),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(FS_PRIM),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: BAKE_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let surface_bake_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("spatial-lens-surface-cache-bake"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(VS_PRIM),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(FS_PRIM),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        let lod1_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spatial-lens-lod1-plate"),
            source: wgpu::ShaderSource::Wgsl(lod1_plate_wgsl().into()),
        });
        let lod1_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spatial-lens-lod1-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let lod1_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spatial-lens-lod1-pl"),
            bind_group_layouts: &[&lod1_bgl],
            push_constant_ranges: &[],
        });
        let lod1_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spatial-lens-lod1"),
            layout: Some(&lod1_pl),
            vertex: wgpu::VertexState {
                module: &lod1_shader,
                entry_point: Some(VS_LOD1),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &lod1_shader,
                entry_point: Some(FS_LOD1),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let mip_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spatial-lens-mip-blit"),
            source: wgpu::ShaderSource::Wgsl(mip_blit_wgsl().into()),
        });
        let mip_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spatial-lens-mip-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let mip_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spatial-lens-mip-pl"),
            bind_group_layouts: &[&mip_bgl],
            push_constant_ranges: &[],
        });
        let mip_blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spatial-lens-mip-blit"),
            layout: Some(&mip_pl),
            vertex: wgpu::VertexState {
                module: &mip_shader,
                entry_point: Some(VS_MIP_BLIT),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &mip_shader,
                entry_point: Some(FS_MIP_BLIT),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: BAKE_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let bake_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spatial-lens-bake-samp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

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
        };
        let bind_group = make_bind_group(
            device,
            &bind_group_layout,
            &frame_buf,
            &panel_buf,
            &prim_buf,
            atlas,
        );
        let bake_bind_group = make_bind_group(
            device,
            &bind_group_layout,
            &bake_frame_buf,
            &panel_buf,
            &prim_buf,
            atlas,
        );

        let mut gpu = Self {
            surface_format,
            color_pipeline,
            bake_pipeline,
            surface_bake_pipeline,
            lod1_pipeline,
            lod2_pipeline,
            depth_pipeline,
            mip_blit_pipeline,
            bind_group_layout,
            lod1_bgl,
            mip_bgl,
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
            bind_group,
            bake_bind_group,
            bake_samp,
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

    /// Upload panel headers + prims with dirty gate / partial prim runs (x00f8 S4).
    ///
    /// Unchanged buffers skip `write_buffer` (GPU transfer zero). Headers are
    /// **full-buffer only** (no Header partial runs) — head-lock pose usually
    /// changes every frame; world-fixed-only Header run-split is not in scope.
    /// Cap growth rebuilds GPU storage → forced full rewrite that frame.
    ///
    /// CPU mirrors (`last_*`) and `panels` update only when the corresponding
    /// buffer changed — identical Skip frames do **not** re-`extend` the mirrors
    /// (GPU gate does not claim zero CPU alloc on Skip; it avoids redundant copies).
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        headers: &[GpuPanelHeader],
        prims: &[GpuUiPrim],
    ) -> UploadReport {
        let caps_rebuilt = self.ensure_caps(device, headers.len() as u64, prims.len() as u64);
        if caps_rebuilt {
            // New GPU buffers are empty — ignore CPU mirror equality this frame.
            self.last_headers.clear();
            self.last_prims.clear();
        }

        let headers_changed = caps_rebuilt || self.last_headers.as_slice() != headers;
        let (report, plan) = decide_upload(
            &self.last_headers,
            &self.last_prims,
            headers,
            prims,
            caps_rebuilt,
        );

        if report.headers_written {
            queue.write_buffer(&self.panel_buf, 0, bytemuck::cast_slice(headers));
        }

        let prim_stride = std::mem::size_of::<GpuUiPrim>() as u64;
        match &plan {
            PrimUploadPlan::Skip => {}
            PrimUploadPlan::Full => {
                if !prims.is_empty() {
                    queue.write_buffer(&self.prim_buf, 0, bytemuck::cast_slice(prims));
                }
            }
            PrimUploadPlan::Partial(runs) => {
                for &(start, count) in runs {
                    let byte_off = prim_stride * u64::from(start);
                    let slice = &prims[start as usize..(start + count) as usize];
                    queue.write_buffer(&self.prim_buf, byte_off, bytemuck::cast_slice(slice));
                }
            }
        }

        let prims_dirty = !matches!(plan, PrimUploadPlan::Skip);

        // LOD1 bake dirty **before** overwriting last_headers (need old dimensions).
        // Policy: rebake on enter LOD1 or `dimensions` change only — NOT on prims_dirty
        // (DirectNumber freeze; avoids mid-distance hitch · x0104 review).
        if headers_changed {
            self.last_lod_by_storage
                .resize(headers.len().max(self.last_lod_by_storage.len()), 0);
            for (i, h) in headers.iter().enumerate() {
                let prev = self.last_lod_by_storage.get(i).copied().unwrap_or(0);
                let old_dims = self.last_headers.get(i).map(|old| old.dimensions);
                if lod1_should_rebake(prev, old_dims, h) {
                    self.mark_bake_dirty(i as u32);
                }
                if h.lod_level != 1 {
                    self.release_bake_for_panel(i as u32);
                }
                self.last_lod_by_storage[i] = h.lod_level;
            }
        }

        if headers_changed {
            self.last_headers.clear();
            self.last_headers.extend_from_slice(headers);
            self.panels.clear();
            self.panels.extend(headers.iter().enumerate().map(|(i, h)| {
                let t = h.world_matrix[3];
                PanelDraw {
                    storage_index: i as u32,
                    lod_level: h.lod_level,
                    prim_count: h.prim_count,
                    world_pos: [t[0], t[1], t[2]],
                    bake_slot: None,
                }
            }));
            self.sync_panel_bake_slots();
        }
        if prims_dirty {
            self.last_prims.clear();
            self.last_prims.extend_from_slice(prims);
        }
        report
    }

    fn mark_bake_dirty(&mut self, storage_index: u32) {
        for slot in &mut self.bake_slots {
            if slot.assigned == Some(storage_index) {
                slot.needs_bake = true;
                slot.valid = false;
                return;
            }
        }
        // No slot yet — allocate on draw; flag via unassigned needs handled in ensure_bake.
    }

    fn release_bake_for_panel(&mut self, storage_index: u32) {
        for slot in &mut self.bake_slots {
            if slot.assigned == Some(storage_index) {
                slot.assigned = None;
                slot.valid = false;
                slot.needs_bake = false;
            }
        }
    }

    fn sync_panel_bake_slots(&mut self) {
        for panel in &mut self.panels {
            panel.bake_slot = self
                .bake_slots
                .iter()
                .enumerate()
                .find(|(_, s)| s.assigned == Some(panel.storage_index) && s.valid)
                .map(|(i, _)| i as u8);
        }
    }

    /// Returns `true` when storage / frame buffers were reallocated (forces full rewrite).
    fn ensure_caps(&mut self, device: &wgpu::Device, panels: u64, prims: u64) -> bool {
        let panels = panels.max(1);
        let prims = prims.max(1);
        let mut rebuilt = false;
        if panels > self.panel_cap {
            self.panel_cap = panels.next_power_of_two();
            self.panel_buf = empty_storage(
                device,
                "spatial-lens-panels",
                self.panel_cap * std::mem::size_of::<GpuPanelHeader>() as u64,
            );
            rebuilt = true;
        }
        if prims > self.prim_cap {
            self.prim_cap = prims.next_power_of_two();
            self.prim_buf = empty_storage(
                device,
                "spatial-lens-prims",
                self.prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
            );
            rebuilt = true;
        }
        if panels > self.frame_slot_cap {
            self.frame_slot_cap = panels.next_power_of_two();
            self.frame_buf = empty_uniform(
                device,
                "spatial-lens-frame",
                self.frame_slot_cap * FRAME_DYNAMIC_ALIGN,
            );
            rebuilt = true;
        }
        if rebuilt {
            let atlas = AtlasBind {
                msdf_view: &self.msdf_view,
                msdf_samp: &self.msdf_samp,
                raster_view: &self.raster_view,
                tier2_view: &self.tier2_view,
                tier2_dash_view: &self.tier2_dash_view,
            };
            self.bind_group = make_bind_group(
                device,
                &self.bind_group_layout,
                &self.frame_buf,
                &self.panel_buf,
                &self.prim_buf,
                atlas,
            );
            self.bake_bind_group = make_bind_group(
                device,
                &self.bind_group_layout,
                &self.bake_frame_buf,
                &self.panel_buf,
                &self.prim_buf,
                atlas,
            );
            // LOD1 / surface cache display BGs reference frame/panel buffers.
            for i in 0..self.bake_slots.len() {
                self.rebuild_bake_display_bg(device, i);
            }
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.display_bind_group = make_lod1_bind_group(
                    device,
                    &self.lod1_bgl,
                    &self.frame_buf,
                    &self.panel_buf,
                    &slot.sample_view,
                    &self.bake_samp,
                );
            }
        }
        rebuilt
    }

    /// True when the offscreen surface cache already holds an up-to-date bake for `key` (#574).
    #[inline]
    pub fn surface_cache_matches(&self, key: SurfaceCacheKey) -> bool {
        surface_cache_slot_matches(
            self.surface_cache
                .as_ref()
                .and_then(|s| s.key.map(|k| (k, s.width, s.height))),
            key,
        )
    }

    /// Bake `prims` into the sRGB-matched offscreen surface cache if `key` is dirty (#574).
    ///
    /// Clean frames return `true` immediately without touching GPU buffers or render passes.
    /// The bake uses isolated storage/uniform buffers so main-pass `upload` never needs to
    /// copy or compare these prims on clean frames.
    /// Any failure or empty-prim input invalidates any previously cached key so stale frames
    /// can never be composited.
    pub fn ensure_surface_cache(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        header: &GpuPanelHeader,
        prims: &[GpuUiPrim],
        key: SurfaceCacheKey,
    ) -> bool {
        let Some((w, h)) = clamp_surface_cache_dims(key.width, key.height) else {
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.key = None;
            }
            return false;
        };
        if prims.is_empty() {
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.key = None;
            }
            return false;
        }
        if self.surface_cache_matches(key) {
            return true;
        }
        let prim_count = prims.len() as u64;

        let need_new_tex = self
            .surface_cache
            .as_ref()
            .is_none_or(|s| s.width != w || s.height != h);
        if need_new_tex {
            let slot = self.create_surface_cache_slot(device, w, h, prim_count.max(512));
            self.surface_cache = Some(slot);
        } else if let Some(slot) = self.surface_cache.as_mut() {
            if prim_count > slot.bake_prim_cap {
                slot.bake_prim_cap = prim_count.next_power_of_two();
                slot.bake_prim_buf = empty_storage(
                    device,
                    "spatial-lens-surface-cache-prims",
                    slot.bake_prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
                );
                let atlas = AtlasBind {
                    msdf_view: &self.msdf_view,
                    msdf_samp: &self.msdf_samp,
                    raster_view: &self.raster_view,
                    tier2_view: &self.tier2_view,
                    tier2_dash_view: &self.tier2_dash_view,
                };
                slot.bake_bind_group = make_bind_group(
                    device,
                    &self.bind_group_layout,
                    &slot.bake_frame_buf,
                    &slot.bake_panel_buf,
                    &slot.bake_prim_buf,
                    atlas,
                );
            }
        }

        let bake_header = GpuPanelHeader {
            world_matrix: Mat4::IDENTITY.to_cols_array_2d(),
            dimensions: header.dimensions,
            prim_start_index: 0,
            prim_count: prims.len() as u32,
            lod_level: 0,
            _pad: 0,
        };
        let Some(bake_vp) = bake_view_proj(&bake_header) else {
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.key = None;
            }
            return false;
        };
        let uniforms = FrameUniforms {
            view_proj: bake_vp.to_cols_array_2d(),
            panel_index: 0,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        };

        let Some(slot) = self.surface_cache.as_mut() else {
            return false;
        };
        queue.write_buffer(&slot.bake_panel_buf, 0, bytemuck::bytes_of(&bake_header));
        queue.write_buffer(&slot.bake_prim_buf, 0, bytemuck::cast_slice(prims));
        queue.write_buffer(&slot.bake_frame_buf, 0, bytemuck::bytes_of(&uniforms));

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spatial-lens-surface-cache-bake"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &slot.mip0_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.surface_bake_pipeline);
            pass.set_bind_group(0, &slot.bake_bind_group, &[0]);
            pass.draw(0..6, 0..prims.len() as u32);
        }
        slot.key = Some(key);
        true
    }

    fn create_surface_cache_slot(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        min_prim_cap: u64,
    ) -> SurfaceCacheSlot {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("spatial-lens-surface-cache"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.surface_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let sample_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mip0_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("spatial-lens-surface-cache-mip0"),
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let bake_prim_cap = min_prim_cap.max(1).next_power_of_two();
        let bake_frame_buf = empty_uniform(
            device,
            "spatial-lens-surface-cache-frame",
            FRAME_DYNAMIC_ALIGN,
        );
        let bake_panel_buf = empty_storage(
            device,
            "spatial-lens-surface-cache-panel",
            std::mem::size_of::<GpuPanelHeader>() as u64,
        );
        let bake_prim_buf = empty_storage(
            device,
            "spatial-lens-surface-cache-prims",
            bake_prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
        );
        let atlas = AtlasBind {
            msdf_view: &self.msdf_view,
            msdf_samp: &self.msdf_samp,
            raster_view: &self.raster_view,
            tier2_view: &self.tier2_view,
            tier2_dash_view: &self.tier2_dash_view,
        };
        let bake_bind_group = make_bind_group(
            device,
            &self.bind_group_layout,
            &bake_frame_buf,
            &bake_panel_buf,
            &bake_prim_buf,
            atlas,
        );
        let display_bind_group = make_lod1_bind_group(
            device,
            &self.lod1_bgl,
            &self.frame_buf,
            &self.panel_buf,
            &sample_view,
            &self.bake_samp,
        );
        SurfaceCacheSlot {
            texture,
            sample_view,
            mip0_view,
            bake_frame_buf,
            bake_panel_buf,
            bake_prim_buf,
            bake_prim_cap,
            bake_bind_group,
            display_bind_group,
            width,
            height,
            key: None,
        }
    }

    /// Upload Tier2 dirty patches (R8) from [`alchemy_ui_text::Tier2Atlas::take_dirty`].
    pub fn upload_tier2_dirty(
        &self,
        queue: &wgpu::Queue,
        dirty: &[Tier2DirtyRect],
        slot: Tier2GpuSlot,
    ) {
        let texture = match slot {
            Tier2GpuSlot::Boards => &self.tier2_tex,
            Tier2GpuSlot::Dash => &self.tier2_dash_tex,
        };
        for d in dirty {
            if d.w == 0 || d.h == 0 || d.bytes.len() < (d.w * d.h) as usize {
                continue;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: d.x,
                        y: d.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &d.bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(d.w),
                    rows_per_image: Some(d.h),
                },
                wgpu::Extent3d {
                    width: d.w,
                    height: d.h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    pub fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
    ) {
        self.draw_with_overrides(
            encoder,
            queue,
            color_view,
            depth_view,
            view,
            proj,
            &[],
            None,
        );
    }

    /// Same as [`Self::draw`], with per-panel `view_proj` overrides (Desktop screen-space · x00fa)
    /// and an optional offscreen surface-cache composite panel (`surface_cache_panel`, #574).
    ///
    /// `panel_view_proj` entries are `(storage_index, view_proj)`. Overridden panels sort as
    /// nearest so they composite above world Spatial Lens boards in the same pass.
    #[allow(clippy::too_many_arguments)] // mirrors `draw` + overrides slice; keep call sites flat
    pub fn draw_with_overrides(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
        panel_view_proj: &[(u32, Mat4)],
        surface_cache_panel: Option<u32>,
    ) {
        if self.panels.is_empty() {
            return;
        }

        self.draw_order.clear();
        self.draw_order.extend(0..self.panels.len());

        let default_vp = proj * view;
        let max_storage = self
            .panels
            .iter()
            .map(|p| p.storage_index as usize + 1)
            .max()
            .unwrap_or(0)
            .max(
                panel_view_proj
                    .iter()
                    .map(|(i, _)| *i as usize + 1)
                    .max()
                    .unwrap_or(0),
            );
        // Dense by storage_index — O(1) lookup; scratch reused (F2 dirty spirit · x00fa).
        self.vp_by_storage.clear();
        self.vp_by_storage.resize(max_storage, default_vp);
        self.screen_by_storage.clear();
        self.screen_by_storage.resize(max_storage, false);
        for &(idx, m) in panel_view_proj {
            let i = idx as usize;
            if i < self.vp_by_storage.len() {
                self.vp_by_storage[i] = m;
                self.screen_by_storage[i] = true;
            }
        }
        sort_back_to_front_view_z(
            view,
            &self.panels,
            &mut self.draw_order,
            &self.screen_by_storage,
        );

        // LOD1 bake passes before the composite pass (enter / dims dirty only · x0104).
        self.lod1_scratch.clear();
        for (i, p) in self.panels.iter().enumerate() {
            if p.lod_level == 1 && p.prim_count > 0 {
                self.lod1_scratch.push(i);
            }
        }
        // Index list copied so bake can mutably borrow self.
        let lod1_n = self.lod1_scratch.len();
        for j in 0..lod1_n {
            let pi = self.lod1_scratch[j];
            self.ensure_and_bake_panel(encoder, queue, pi);
        }
        self.sync_panel_bake_slots();

        let staging_len = self.panels.len() * FRAME_DYNAMIC_ALIGN as usize;
        self.frame_staging.resize(staging_len, 0);
        // Slots are densely 0..n-1; each write overwrites the used 80B — no full clear.
        for panel in &self.panels {
            let vp = self
                .vp_by_storage
                .get(panel.storage_index as usize)
                .copied()
                .unwrap_or(default_vp);
            let uniforms = FrameUniforms {
                view_proj: vp.to_cols_array_2d(),
                panel_index: panel.storage_index,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let off = panel.storage_index as usize * FRAME_DYNAMIC_ALIGN as usize;
            self.frame_staging[off..off + FRAME_UNIFORM_SIZE as usize]
                .copy_from_slice(bytemuck::bytes_of(&uniforms));
        }
        queue.write_buffer(&self.frame_buf, 0, &self.frame_staging);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("spatial-lens-panels"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        for &di in &self.draw_order {
            let panel = self.panels[di];
            let uses_surface_cache = surface_cache_panel == Some(panel.storage_index)
                && self.surface_cache.as_ref().is_some_and(|s| s.key.is_some());
            if !uses_surface_cache && !panel.draws_color() {
                // Empty LOD0: no color and no depth shell (avoid invisible world occluders).
                continue;
            }
            let dyn_off = panel.storage_index * (FRAME_DYNAMIC_ALIGN as u32);

            if uses_surface_cache {
                if let Some(slot) = &self.surface_cache {
                    pass.set_bind_group(0, &slot.display_bind_group, &[dyn_off]);
                    pass.set_pipeline(&self.lod1_pipeline);
                    pass.draw(0..6, 0..1);
                }
            } else if panel.lod_level >= 2 {
                pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                pass.set_pipeline(&self.lod2_pipeline);
                pass.draw(0..6, 0..1);
            } else if panel.lod_level == 1 {
                if let Some(slot_i) = panel.bake_slot {
                    let bg = &self.bake_slots[slot_i as usize].display_bind_group;
                    pass.set_bind_group(0, bg, &[dyn_off]);
                    pass.set_pipeline(&self.lod1_pipeline);
                    pass.draw(0..6, 0..1);
                } else if panel.prim_count > 0 {
                    // Bake failed to assign — fall back to direct prims.
                    pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                    pass.set_pipeline(&self.color_pipeline);
                    pass.draw(0..6, 0..panel.prim_count);
                } else {
                    continue;
                }
            } else {
                pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                pass.set_pipeline(&self.color_pipeline);
                pass.draw(0..6, 0..panel.prim_count);
            }

            // Seal this panel's depth before the next (nearer) panel's color. Does not buy
            // translucent FS Early-Z under BTF; it keeps the depth buffer consistent (§3.1).
            // Screen-space 2D overlays (Desktop Dash) composite last over the scene and need
            // no depth seal (#574).
            let is_screen = self
                .screen_by_storage
                .get(panel.storage_index as usize)
                .copied()
                .unwrap_or(false);
            if !is_screen {
                pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                pass.set_pipeline(&self.depth_pipeline);
                pass.draw(0..6, 0..1);
            }
        }
    }

    fn create_bake_slot(&self, device: &wgpu::Device, size: u32) -> BakeSlot {
        let size = size.max(1).next_power_of_two().clamp(1, BAKE_MAX_EDGE);
        let mip_count = size.ilog2() + 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("spatial-lens-lod1-bake"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: BAKE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let sample_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mip0_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("spatial-lens-bake-mip0"),
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let mut mip_views = Vec::with_capacity(mip_count as usize);
        for level in 0..mip_count {
            mip_views.push(texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("spatial-lens-bake-mip"),
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            }));
        }
        let mut mip_blit_bgs = Vec::with_capacity(mip_count.saturating_sub(1) as usize);
        for level in 0..mip_count.saturating_sub(1) {
            mip_blit_bgs.push(make_mip_bind_group(
                device,
                &self.mip_bgl,
                &mip_views[level as usize],
                &self.bake_samp,
            ));
        }
        let display_bind_group = make_lod1_bind_group(
            device,
            &self.lod1_bgl,
            &self.frame_buf,
            &self.panel_buf,
            &sample_view,
            &self.bake_samp,
        );
        BakeSlot {
            texture,
            sample_view,
            mip0_view,
            mip_views,
            mip_blit_bgs,
            display_bind_group,
            size,
            assigned: None,
            valid: false,
            needs_bake: false,
        }
    }

    fn rebuild_bake_display_bg(&mut self, device: &wgpu::Device, slot_i: usize) {
        let sample_view = self.bake_slots[slot_i].sample_view.clone();
        self.bake_slots[slot_i].display_bind_group = make_lod1_bind_group(
            device,
            &self.lod1_bgl,
            &self.frame_buf,
            &self.panel_buf,
            &sample_view,
            &self.bake_samp,
        );
    }

    fn alloc_bake_slot(&mut self, storage_index: u32) -> Option<usize> {
        for (i, slot) in self.bake_slots.iter_mut().enumerate() {
            if slot.assigned == Some(storage_index) {
                return Some(i);
            }
        }
        for (i, slot) in self.bake_slots.iter_mut().enumerate() {
            if slot.assigned.is_none() {
                slot.assigned = Some(storage_index);
                slot.valid = false;
                slot.needs_bake = true;
                return Some(i);
            }
        }
        // Pool exhausted: round-robin steal (avoid always thrashing slot 0).
        if self.bake_slots.is_empty() {
            return None;
        }
        let i = self.bake_steal_cursor % self.bake_slots.len();
        self.bake_steal_cursor = self.bake_steal_cursor.wrapping_add(1);
        let slot = &mut self.bake_slots[i];
        slot.assigned = Some(storage_index);
        slot.valid = false;
        slot.needs_bake = true;
        Some(i)
    }

    fn ensure_and_bake_panel(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        panel_i: usize,
    ) {
        let storage_index = self.panels[panel_i].storage_index;
        let header = match self.last_headers.get(storage_index as usize) {
            Some(h) => *h,
            None => return,
        };
        let Some(slot_i) = self.alloc_bake_slot(storage_index) else {
            return;
        };
        let needs = {
            let slot = &self.bake_slots[slot_i];
            !slot.valid || slot.needs_bake
        };
        if !needs {
            return;
        }
        let prim_count = header.prim_count;
        if prim_count == 0 {
            return;
        }

        // Dedicated bake UBO slot (= pool index), never the display frame_buf.
        let Some(bake_vp) = bake_view_proj(&header) else {
            // Singular / non-finite pose — keep needs_bake, skip encode (direct fallback).
            return;
        };
        let uniforms = FrameUniforms {
            view_proj: bake_vp.to_cols_array_2d(),
            panel_index: storage_index,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        };
        let dyn_off = bake_frame_dynamic_offset(slot_i);
        let off = dyn_off as usize;
        if self.bake_frame_staging.len() < off + FRAME_UNIFORM_SIZE as usize {
            self.bake_frame_staging
                .resize(BAKE_POOL * FRAME_DYNAMIC_ALIGN as usize, 0);
        }
        self.bake_frame_staging[off..off + FRAME_UNIFORM_SIZE as usize]
            .copy_from_slice(bytemuck::bytes_of(&uniforms));
        queue.write_buffer(
            &self.bake_frame_buf,
            off as u64,
            &self.bake_frame_staging[off..off + FRAME_UNIFORM_SIZE as usize],
        );
        {
            let mip0 = &self.bake_slots[slot_i].mip0_view;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spatial-lens-lod1-bake"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: mip0,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.bake_pipeline);
            pass.set_bind_group(0, &self.bake_bind_group, &[dyn_off]);
            pass.draw(0..6, 0..prim_count);
        }
        self.generate_bake_mips(encoder, slot_i);
        self.bake_slots[slot_i].valid = true;
        self.bake_slots[slot_i].needs_bake = false;
    }

    fn generate_bake_mips(&self, encoder: &mut wgpu::CommandEncoder, slot_i: usize) {
        let slot = &self.bake_slots[slot_i];
        for level in 1..slot.mip_views.len() {
            let bg = &slot.mip_blit_bgs[level - 1];
            let dst = &slot.mip_views[level];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spatial-lens-mip-blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.mip_blit_pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}

/// True when LOD1 content must be rebaked (enter or `dimensions` change).
///
/// Intentionally **ignores** prim-only dirty (DirectNumber freeze). Callers must not
/// OR this with `prims_dirty`.
#[inline]
fn lod1_should_rebake(
    prev_lod: u32,
    old_dimensions: Option<[f32; 4]>,
    new_header: &GpuPanelHeader,
) -> bool {
    if new_header.lod_level != 1 {
        return false;
    }
    let entered = prev_lod != 1;
    let dims_changed = old_dimensions.is_some_and(|d| d != new_header.dimensions);
    entered || dims_changed
}

/// Dynamic offset into `bake_frame_buf` for a pool slot (never `storage_index`).
#[inline]
fn bake_frame_dynamic_offset(slot_i: usize) -> u32 {
    (slot_i as u32) * (FRAME_DYNAMIC_ALIGN as u32)
}

/// Panel-local ortho × inverse world — bake pass `view_proj` (independent of camera).
///
/// Guarantees: `bake_vp * world * board_local` maps panel meters into NDC for the RT.
/// Must be written to `bake_frame_buf`, never display `frame_buf`.
/// Returns `None` when `world_matrix` is singular / non-finite (skip bake; no NaN write).
#[inline]
fn bake_view_proj(header: &GpuPanelHeader) -> Option<Mat4> {
    let world = Mat4::from_cols_array_2d(&header.world_matrix);
    if !world.is_finite() {
        return None;
    }
    let det = world.determinant();
    if !det.is_finite() || det.abs() < BAKE_INV_DET_EPS {
        return None;
    }
    let inv = world.inverse();
    if !inv.is_finite() {
        return None;
    }
    let w_m = header.dimensions[2].max(1e-4);
    let h_m = header.dimensions[3].max(1e-4);
    let ortho = Mat4::orthographic_rh(-0.5 * w_m, 0.5 * w_m, -0.5 * h_m, 0.5 * h_m, -1.0, 1.0);
    let vp = ortho * inv;
    if !vp.is_finite() {
        return None;
    }
    Some(vp)
}

/// View-space Z of a world point (camera looks down −Z; more negative = farther).
#[inline]
fn view_space_z(view: Mat4, world_pos: [f32; 3]) -> f32 {
    (view * Vec3::from_array(world_pos).extend(1.0)).z
}

/// Clamp surface cache dimensions to `[1, SURFACE_CACHE_MAX_EDGE]`; `0` in either axis is rejected.
#[inline]
fn clamp_surface_cache_dims(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    Some((
        width.min(SURFACE_CACHE_MAX_EDGE),
        height.min(SURFACE_CACHE_MAX_EDGE),
    ))
}

/// Pure cache-hit predicate for [`SpatialLensGpu::surface_cache_matches`] (unit-testable headless).
#[inline]
fn surface_cache_slot_matches(
    cached: Option<(SurfaceCacheKey, u32, u32)>,
    key: SurfaceCacheKey,
) -> bool {
    let Some((w, h)) = clamp_surface_cache_dims(key.width, key.height) else {
        return false;
    };
    cached.is_some_and(|(k, cw, ch)| k == key && cw == w && ch == h)
}

/// Sort `order` (indices into `panels`) back-to-front by view-space Z (far / more-negative first).
/// `screen_by_storage[storage_index]` marks Desktop screen-space panels (sort as nearest;
/// multiple screen-space panels sort explicitly by ascending `storage_index` so static → HUD).
fn sort_back_to_front_view_z(
    view: Mat4,
    panels: &[PanelDraw],
    order: &mut [usize],
    screen_by_storage: &[bool],
) {
    order.sort_by(|&a, &b| {
        let a_screen = screen_by_storage
            .get(panels[a].storage_index as usize)
            .copied()
            .unwrap_or(false);
        let b_screen = screen_by_storage
            .get(panels[b].storage_index as usize)
            .copied()
            .unwrap_or(false);
        match (a_screen, b_screen) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (true, true) => panels[a].storage_index.cmp(&panels[b].storage_index),
            (false, false) => {
                let za = view_space_z(view, panels[a].world_pos);
                let zb = view_space_z(view, panels[b].world_pos);
                za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
            }
        }
    });
}

fn upload_rgba_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    pixels: &[u8],
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(ATLAS_SIZE * 4),
            rows_per_image: Some(ATLAS_SIZE),
        },
        wgpu::Extent3d {
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_msdf_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::TextureView, wgpu::Sampler) {
    // Copy static glyphs, then stamp the official mark into the free quadrant (x0137).
    let mut pixels = bake_static_atlas().to_vec();
    if let Err(err) = super::brand::blit_brand_mark_into_atlas(&mut pixels) {
        eprintln!("spatial_lens: brand mark blit failed: {err}");
    }
    let view = upload_rgba_atlas(device, queue, "spatial-lens-msdf-atlas", &pixels);
    let samp = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("spatial-lens-msdf-samp"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    });
    (view, samp)
}

fn create_raster_atlas(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    upload_rgba_atlas(
        device,
        queue,
        "spatial-lens-raster-atlas",
        bake_raster_atlas(),
    )
}

/// Dash vs boards Tier2 atlas (CPU pack flags + GPU upload slot · issue #316).
///
/// | Variant | WGSL binding | Glyph flags |
/// |:---|:---|:---|
/// | [`Self::Boards`] | `@binding(6)` `tier2_atlas` | [`alchemy_ui_text::FLAG_TIER2_RASTER`] |
/// | [`Self::Dash`] | `@binding(7)` `tier2_dash_atlas` | boards flags \| [`alchemy_ui_text::FLAG_TIER2_DASH`] |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier2GpuSlot {
    /// KB / candidates / Context.
    Boards,
    /// Dash chrome+page.
    Dash,
}

impl Tier2GpuSlot {
    /// Extra bits OR'd onto Tier2Atlas-emitted [`alchemy_ui_text::FLAG_TIER2_RASTER`].
    #[inline]
    pub fn flags_or(self) -> u8 {
        match self {
            Self::Boards => 0,
            Self::Dash => alchemy_ui_text::FLAG_TIER2_DASH,
        }
    }
}

fn create_tier2_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: TIER2_ATLAS_SIZE,
            height: TIER2_ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // Clear to transparent coverage so unset texels do not flash.
    let zeros = vec![0u8; (TIER2_ATLAS_SIZE * TIER2_ATLAS_SIZE) as usize];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &zeros,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(TIER2_ATLAS_SIZE),
            rows_per_image: Some(TIER2_ATLAS_SIZE),
        },
        wgpu::Extent3d {
            width: TIER2_ATLAS_SIZE,
            height: TIER2_ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

#[derive(Clone, Copy)]
struct AtlasBind<'a> {
    msdf_view: &'a wgpu::TextureView,
    msdf_samp: &'a wgpu::Sampler,
    raster_view: &'a wgpu::TextureView,
    tier2_view: &'a wgpu::TextureView,
    tier2_dash_view: &'a wgpu::TextureView,
}

fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    panels: &wgpu::Buffer,
    prims: &wgpu::Buffer,
    atlas: AtlasBind<'_>,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("spatial-lens-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: frame,
                    offset: 0,
                    size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: panels.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: prims.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(atlas.msdf_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(atlas.msdf_samp),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(atlas.raster_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(atlas.tier2_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(atlas.tier2_dash_view),
            },
        ],
    })
}

fn make_lod1_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    panels: &wgpu::Buffer,
    bake: &wgpu::TextureView,
    samp: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("spatial-lens-lod1-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: frame,
                    offset: 0,
                    size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: panels.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(bake),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(samp),
            },
        ],
    })
}

fn make_mip_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    src: &wgpu::TextureView,
    samp: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("spatial-lens-mip-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(src),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(samp),
            },
        ],
    })
}

fn empty_storage(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(64),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn empty_uniform(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(FRAME_DYNAMIC_ALIGN),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instanced_prim_wgsl_naga_validates() {
        validate_instanced_prim_wgsl().expect("instanced_prim.wgsl must parse under naga");
    }

    #[test]
    fn lod1_and_mip_wgsl_naga_validate() {
        validate_lod1_plate_wgsl().expect("lod1_plate.wgsl must parse under naga");
        validate_mip_blit_wgsl().expect("mip_blit.wgsl must parse under naga");
    }

    #[test]
    fn bake_view_proj_maps_panel_center_to_ndc_origin() {
        // Panel at z=-5 facing +Z; board-local origin must land at NDC (0,0).
        let mut h = GpuPanelHeader::default();
        h.world_matrix = Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0)).to_cols_array_2d();
        h.dimensions = [420.0, 520.0, 0.84, 1.04];
        let vp = bake_view_proj(&h).expect("finite pose");
        let world = Mat4::from_cols_array_2d(&h.world_matrix);
        let clip = vp * world * Vec3::ZERO.extend(1.0);
        assert!(
            clip.x.abs() < 1e-4 && clip.y.abs() < 1e-4,
            "center clip={clip:?}"
        );
        // Corner of board local (+0.5w_m, +0.5h_m) → NDC (+1,+1) before perspective divide.
        let corner = vp * world * Vec3::new(0.42, 0.52, 0.0).extend(1.0);
        assert!((corner.x - 1.0).abs() < 1e-3 && (corner.y - 1.0).abs() < 1e-3);
    }

    #[test]
    fn bake_view_proj_rejects_singular_world() {
        let mut h = GpuPanelHeader::default();
        // Zero scale → singular.
        h.world_matrix = Mat4::from_scale(Vec3::ZERO).to_cols_array_2d();
        h.dimensions = [100.0, 100.0, 1.0, 1.0];
        assert!(bake_view_proj(&h).is_none());
        // NaN pose.
        h.world_matrix[0][0] = f32::NAN;
        assert!(bake_view_proj(&h).is_none());
    }

    #[test]
    fn bake_view_proj_ignores_camera_translation() {
        // Same panel geometry → same bake VP regardless of where a camera would be.
        let mut h = GpuPanelHeader::default();
        h.world_matrix = Mat4::from_translation(Vec3::new(1.0, 2.0, -3.0)).to_cols_array_2d();
        h.dimensions = [100.0, 100.0, 1.0, 1.0];
        let a = bake_view_proj(&h).expect("finite");
        let b = bake_view_proj(&h).expect("finite");
        assert_eq!(a, b);
        let clip = a * Mat4::from_cols_array_2d(&h.world_matrix) * Vec3::ZERO.extend(1.0);
        assert!(clip.x.abs() < 1e-4 && clip.y.abs() < 1e-4);
    }

    #[test]
    fn bake_frame_offset_uses_pool_slot_not_storage_index() {
        // bake_frame_buf is sized for BAKE_POOL slots; offsets must stay inside that,
        // independent of panel storage_index (display frame_buf is a different buffer).
        assert_eq!(BAKE_POOL, 4);
        let bake_bytes = BAKE_POOL * FRAME_DYNAMIC_ALIGN as usize;
        for slot_i in 0..BAKE_POOL {
            let off = bake_frame_dynamic_offset(slot_i) as usize;
            assert!(off + FRAME_UNIFORM_SIZE as usize <= bake_bytes);
        }
        // storage_index-style offset for a high panel index would miss the bake buffer.
        let storage_style = 99u32 * (FRAME_DYNAMIC_ALIGN as u32);
        assert!(
            (storage_style as usize) >= bake_bytes,
            "regression: using storage_index as bake offset would write past bake_frame_buf"
        );
        // Pool slot 0 must not collide with a high storage_index-style offset.
        assert_ne!(bake_frame_dynamic_offset(0), storage_style);
        assert_eq!(
            bake_frame_dynamic_offset(3),
            3 * (FRAME_DYNAMIC_ALIGN as u32)
        );
    }

    #[test]
    fn lod1_rebake_policy_enter_and_dims_only() {
        let mut h = GpuPanelHeader {
            lod_level: 1,
            dimensions: [100.0, 100.0, 1.0, 1.0],
            ..GpuPanelHeader::default()
        };
        // Enter LOD1 from 0.
        assert!(lod1_should_rebake(0, Some([100.0, 100.0, 1.0, 1.0]), &h));
        // Stay LOD1, same dims — no rebake (prims_dirty must not be OR'd here).
        assert!(!lod1_should_rebake(1, Some([100.0, 100.0, 1.0, 1.0]), &h));
        // Dimensions change while LOD1.
        assert!(lod1_should_rebake(1, Some([200.0, 100.0, 1.0, 1.0]), &h));
        // Leave / non-LOD1.
        h.lod_level = 0;
        assert!(!lod1_should_rebake(1, Some([100.0, 100.0, 1.0, 1.0]), &h));
        h.lod_level = 2;
        assert!(!lod1_should_rebake(1, Some([100.0, 100.0, 1.0, 1.0]), &h));
        // First header at LOD1 with no prior dims still counts as enter.
        h.lod_level = 1;
        assert!(lod1_should_rebake(0, None, &h));
        assert!(!lod1_should_rebake(1, None, &h)); // stay, no old dims → no dims_changed
    }

    #[test]
    fn plan_prim_upload_skips_identical() {
        let a = [GpuUiPrim::default(), GpuUiPrim::default()];
        assert_eq!(plan_prim_upload(&a, &a), PrimUploadPlan::Skip);
    }

    #[test]
    fn plan_prim_upload_partial_single_run() {
        let prev = [GpuUiPrim::default(); 4];
        let mut next = prev;
        next[1].color_rgba = 1;
        next[2].color_rgba = 2;
        assert_eq!(
            plan_prim_upload(&prev, &next),
            PrimUploadPlan::Partial(vec![(1, 2)])
        );
    }

    #[test]
    fn plan_prim_upload_full_on_len_change() {
        let prev = [GpuUiPrim::default(); 2];
        let next = [GpuUiPrim::default(); 3];
        assert_eq!(plan_prim_upload(&prev, &next), PrimUploadPlan::Full);
    }

    #[test]
    fn plan_prim_upload_full_when_majority_dirty() {
        let prev = [GpuUiPrim::default(); 4];
        let mut next = prev;
        for p in &mut next {
            p.color_rgba = 9;
        }
        assert_eq!(plan_prim_upload(&prev, &next), PrimUploadPlan::Full);
    }

    #[test]
    fn plan_prim_upload_half_dirty_stays_partial() {
        // dirty*2 == n → not strict majority → Partial.
        let prev = [GpuUiPrim::default(); 4];
        let mut next = prev;
        next[0].color_rgba = 1;
        next[1].color_rgba = 1;
        assert_eq!(
            plan_prim_upload(&prev, &next),
            PrimUploadPlan::Partial(vec![(0, 2)])
        );
    }

    #[test]
    fn plan_prim_upload_full_when_too_many_runs() {
        let n = (MAX_PARTIAL_PRIM_RUNS + 1) * 2;
        let prev = vec![GpuUiPrim::default(); n];
        let mut next = prev.clone();
        for i in 0..=MAX_PARTIAL_PRIM_RUNS {
            next[i * 2].color_rgba = 1;
        }
        assert_eq!(plan_prim_upload(&prev, &next), PrimUploadPlan::Full);
    }

    #[test]
    fn decide_upload_identical_is_zero_transfer() {
        let headers = [GpuPanelHeader::default()];
        let prims = [GpuUiPrim::default(); 3];
        let (report, plan) = decide_upload(&headers, &prims, &headers, &prims, false);
        assert_eq!(report, UploadReport::default());
        assert_eq!(plan, PrimUploadPlan::Skip);
        assert!(!report.headers_written);
        assert_eq!(report.prim_bytes_written, 0);
    }

    #[test]
    fn decide_upload_caps_rebuilt_forces_full() {
        let headers = [GpuPanelHeader::default()];
        let prims = [GpuUiPrim::default(); 2];
        // Even when CPU mirrors already match, rebuilt storage must rewrite.
        let (report, plan) = decide_upload(&headers, &prims, &headers, &prims, true);
        assert!(report.headers_written);
        assert!(report.prim_full_rewrite);
        assert_eq!(plan, PrimUploadPlan::Full);
        assert_eq!(
            report.prim_bytes_written,
            (std::mem::size_of::<GpuUiPrim>() * 2) as u64
        );
    }

    #[test]
    fn legacy_uber_sdf_artifact_gone() {
        assert!(
            !instanced_prim_wgsl().contains("fs_uber_sdf"),
            "instanced path must not keep uber entry"
        );
        assert!(
            !instanced_prim_wgsl().contains("vs_panel_quad"),
            "legacy vs_panel_quad must be deleted with uber_sdf"
        );
        let uber_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/spatial_lens/shaders/uber_sdf.wgsl");
        assert!(
            !uber_path.exists(),
            "DoD: uber_sdf.wgsl must be absent (found {})",
            uber_path.display()
        );
    }

    #[test]
    fn frame_uniforms_size_matches_buffer() {
        assert_eq!(
            std::mem::size_of::<FrameUniforms>() as u64,
            FRAME_UNIFORM_SIZE
        );
    }

    #[test]
    fn instanced_prim_mentions_contract() {
        assert!(instanced_prim_wgsl().contains("GpuUiPrim"));
        assert!(instanced_prim_wgsl().contains("GpuPanelHeader"));
        assert!(instanced_prim_wgsl().contains(VS_PRIM));
        assert!(instanced_prim_wgsl().contains(FS_PRIM));
        assert!(instanced_prim_wgsl().contains(VS_PLATE));
        assert!(instanced_prim_wgsl().contains(FS_LOD2));
        assert!(instanced_prim_wgsl().contains(FS_DEPTH));
        assert!(instanced_prim_wgsl().contains("sample_direct_number"));
        assert!(instanced_prim_wgsl().contains("digit_w_px"));
        assert!(instanced_prim_wgsl().contains("u64_div10"));
        assert!(instanced_prim_wgsl().contains("fwidth(d)"));
        assert!(
            instanced_prim_wgsl().contains("mix(0.94, 1.06, clamp(local_uv.y, 0.0, 1.0))"),
            "G0 vertical gradient must brighten toward board top (y-up)"
        );
        let lod2 = crate::spatial_lens::glass::lod2_wgsl_vec4_literal();
        assert!(
            instanced_prim_wgsl().contains(&lod2),
            "instanced LOD2 must match glass::LOD2_SHELL literal {lod2}"
        );
        let glow_stmt = crate::spatial_lens::glass::shell_glow_extent_wgsl_stmt();
        assert!(
            instanced_prim_wgsl().contains(&glow_stmt),
            "instanced soft-edge stmt must match glass::shell_glow_extent_wgsl_stmt `{glow_stmt}`"
        );
        assert!(instanced_prim_wgsl().contains("fn to_premul("));
        assert!(instanced_prim_wgsl().contains("fn over_premul("));
        assert!(
            instanced_prim_wgsl().contains("return to_premul(lod2)"),
            "LOD2 must return premul (not straight RGBA)"
        );
        assert!(instanced_prim_wgsl().contains("let fill_a = fill_g.a * inside;"));
        assert!(
            !instanced_prim_wgsl().contains("to_premul(c)"),
            "RoundedBox must not to_premul after coverage-scaled RGB"
        );
        assert!(instanced_prim_wgsl().contains("sample_msdf"));
        assert!(instanced_prim_wgsl().contains("msdf_atlas"));
        assert!(instanced_prim_wgsl().contains("raster_atlas"));
        assert!(instanced_prim_wgsl().contains("tier2_atlas"));
        assert!(instanced_prim_wgsl().contains("tier2_dash_atlas"));
        assert!(instanced_prim_wgsl().contains("sample_tier2"));
        assert!(instanced_prim_wgsl().contains("sample_tier2_dash"));
        assert!(instanced_prim_wgsl().contains("sample_glyph_rect"));
        assert!(instanced_prim_wgsl().contains("@binding(3)"));
        assert!(instanced_prim_wgsl().contains("@binding(4)"));
        assert!(instanced_prim_wgsl().contains("@binding(5)"));
        assert!(instanced_prim_wgsl().contains("@binding(6)"));
        assert!(instanced_prim_wgsl().contains("@binding(7)"));
        assert!(instanced_prim_wgsl().contains("kind == 1u"));
        assert!(
            instanced_prim_wgsl().contains("kind == 4u"),
            "ImageQuad brand mark path (x0137)"
        );
        assert!(instanced_prim_wgsl().contains("direct_number_code_uv"));
        assert!(instanced_prim_wgsl().contains("DIRECT_NUMBER_UV"));
        assert!(
            !instanced_prim_wgsl().contains("atlas_uv_for_slot"),
            "DirectNumber must use ATM2 tight UV, not CELL+/-PAD slot rect"
        );
        assert!(
            !instanced_prim_wgsl().contains("__DIRECT_NUMBER_UV_ARRAY__"),
            "UV marker must be replaced with bake metrics"
        );
        {
            use alchemy_ui_text::direct_number_code_uv;
            let uv0 = direct_number_code_uv(0);
            let lit = format!("{:.8}", uv0[0]);
            assert!(
                instanced_prim_wgsl().contains(&lit),
                "injected DirectNumber UV must match ATM2 digit 0"
            );
        }
        // No pixel-loop over prims (P5): fs_prim shades one prim_index only.
        let fs_prim = {
            let start = instanced_prim_wgsl()
                .find("fn fs_prim(")
                .expect("fs_prim fn");
            let rest = &instanced_prim_wgsl()[start..];
            let end = rest.find("\nfn ").unwrap_or(rest.len());
            &rest[..end]
        };
        assert!(
            !fs_prim.contains("prim_count") && !fs_prim.contains("loop {"),
            "fs_prim must not walk panel prims"
        );
        let sample_msdf_rect_fn = {
            let start = instanced_prim_wgsl()
                .find("fn sample_msdf_rect(")
                .expect("sample_msdf_rect fn");
            let rest = &instanced_prim_wgsl()[start..];
            let end = rest.find("\nfn ").unwrap_or(rest.len());
            &rest[..end]
        };
        assert!(
            sample_msdf_rect_fn.contains("vec2(local_uv.x, 1.0 - local_uv.y)"),
            "sample_msdf_rect must flip V for board y-up"
        );
        assert!(instanced_prim_wgsl().contains("textureSampleLevel"));
        assert!(
            !instanced_prim_wgsl().contains("textureSample(msdf_atlas"),
            "msdf must use textureSampleLevel, not textureSample"
        );
        let sample_msdf_fn = {
            let start = instanced_prim_wgsl()
                .find("fn sample_msdf(")
                .expect("sample_msdf fn");
            let rest = &instanced_prim_wgsl()[start..];
            let end = rest.find("\nfn ").unwrap_or(rest.len());
            &rest[..end]
        };
        assert!(
            !sample_msdf_fn.contains("fwidth("),
            "sample_msdf must not call fwidth (keep atlas AA contract; RoundedBox uses fwidth(d))"
        );
        use crate::spatial_lens::msdf::{
            atlas_aa_half_wgsl_const, atlas_ascii_base_wgsl_const, atlas_cell_wgsl_const,
            atlas_grid_wgsl_const, atlas_pad_wgsl_const, atlas_size_wgsl_const,
        };
        for lit in [
            atlas_size_wgsl_const(),
            atlas_cell_wgsl_const(),
            atlas_pad_wgsl_const(),
            atlas_grid_wgsl_const(),
            atlas_ascii_base_wgsl_const(),
            atlas_aa_half_wgsl_const(),
        ] {
            assert!(
                instanced_prim_wgsl().contains(&lit),
                "instanced_prim missing atlas contract literal `{lit}`"
            );
        }
    }

    #[test]
    fn empty_lod0_skips_color_and_depth() {
        let empty = PanelDraw {
            storage_index: 0,
            lod_level: 0,
            prim_count: 0,
            world_pos: [0.0; 3],
            bake_slot: None,
        };
        assert!(!empty.draws_color());
        let lod2 = PanelDraw {
            storage_index: 1,
            lod_level: 2,
            prim_count: 0,
            world_pos: [0.0; 3],
            bake_slot: None,
        };
        assert!(lod2.draws_color());
        let lod1_ready = PanelDraw {
            storage_index: 2,
            lod_level: 1,
            prim_count: 0,
            world_pos: [0.0; 3],
            bake_slot: Some(0),
        };
        assert!(lod1_ready.draws_color());
        let lod1_empty = PanelDraw {
            storage_index: 3,
            lod_level: 1,
            prim_count: 0,
            world_pos: [0.0; 3],
            bake_slot: None,
        };
        assert!(!lod1_empty.draws_color());
    }

    #[test]
    fn back_to_front_orders_far_first() {
        // Identity view: world Z == view Z; more negative = farther.
        let view = Mat4::IDENTITY;
        let panels = [
            PanelDraw {
                storage_index: 0,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -1.0], // near
                bake_slot: None,
            },
            PanelDraw {
                storage_index: 1,
                lod_level: 0,
                prim_count: 1,
                world_pos: [5.0, 0.0, -10.0], // far, offset on X (euclidean would still work;
                // view-Z is what we assert)
                bake_slot: None,
            },
            PanelDraw {
                storage_index: 2,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -4.0], // mid
                bake_slot: None,
            },
        ];
        let mut order = vec![0usize, 1, 2];
        sort_back_to_front_view_z(view, &panels, &mut order, &[]);
        assert_eq!(
            order,
            vec![1, 2, 0],
            "expected far(-10) → mid(-4) → near(-1) by view-space Z"
        );
        assert!(
            view_space_z(view, panels[order[0]].world_pos)
                < view_space_z(view, panels[order[1]].world_pos)
        );
        assert!(
            view_space_z(view, panels[order[1]].world_pos)
                < view_space_z(view, panels[order[2]].world_pos)
        );
    }

    #[test]
    fn screen_space_override_sorts_nearest() {
        let view = Mat4::IDENTITY;
        // Screen-space must draw last even when its world_pos is farther than the other panel.
        let panels = [
            PanelDraw {
                storage_index: 0,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -20.0],
                bake_slot: None,
            },
            PanelDraw {
                storage_index: 1,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -1.0],
                bake_slot: None,
            },
        ];
        let screen = [true, false];
        let mut order = vec![0usize, 1];
        sort_back_to_front_view_z(view, &panels, &mut order, &screen);
        assert_eq!(
            order,
            vec![1, 0],
            "screen-space draws after world even if world_pos is farther"
        );
    }

    #[test]
    fn screen_space_panels_sort_explicitly_by_storage_index() {
        let view = Mat4::IDENTITY;
        // Static layer (storage 1) must draw before HUD overlay (storage 2) even if world_pos differs.
        let panels = [
            PanelDraw {
                storage_index: 2,
                lod_level: 0,
                prim_count: 10,
                world_pos: [0.0, 0.0, -50.0],
                bake_slot: None,
            },
            PanelDraw {
                storage_index: 0,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -1.0],
                bake_slot: None,
            },
            PanelDraw {
                storage_index: 1,
                lod_level: 0,
                prim_count: 0,
                world_pos: [0.0, 0.0, -2.0],
                bake_slot: None,
            },
        ];
        let screen = [false, true, true];
        let mut order = vec![0usize, 1, 2];
        sort_back_to_front_view_z(view, &panels, &mut order, &screen);
        let storage_order: Vec<u32> = order.iter().map(|&i| panels[i].storage_index).collect();
        assert_eq!(
            storage_order,
            vec![0, 1, 2],
            "world (0) first, then screen panels in ascending storage_index (1 -> 2)"
        );
    }

    #[test]
    fn surface_cache_dims_and_key_matching_cover_boundaries() {
        assert_eq!(clamp_surface_cache_dims(0, 540), None);
        assert_eq!(clamp_surface_cache_dims(960, 0), None);
        assert_eq!(clamp_surface_cache_dims(960, 540), Some((960, 540)));
        assert_eq!(
            clamp_surface_cache_dims(8192, 5000),
            Some((SURFACE_CACHE_MAX_EDGE, SURFACE_CACHE_MAX_EDGE))
        );

        let key = SurfaceCacheKey {
            content_id: 1,
            epoch_a: 2,
            epoch_b: 3,
            width: 960,
            height: 540,
        };
        assert!(
            !surface_cache_slot_matches(None, key),
            "invalidated / empty cache never hits"
        );
        assert!(surface_cache_slot_matches(Some((key, 960, 540)), key));
        assert!(
            !surface_cache_slot_matches(Some((key, 1920, 1080)), key),
            "backing texture size mismatch must miss"
        );
        assert!(
            !surface_cache_slot_matches(
                Some((key, 960, 540)),
                SurfaceCacheKey { epoch_a: 99, ..key }
            ),
            "epoch change must miss"
        );
        let oversized = SurfaceCacheKey {
            width: 8192,
            height: 5000,
            ..key
        };
        assert!(surface_cache_slot_matches(
            Some((oversized, SURFACE_CACHE_MAX_EDGE, SURFACE_CACHE_MAX_EDGE)),
            oversized
        ));
        let zero_w = SurfaceCacheKey { width: 0, ..key };
        assert!(!surface_cache_slot_matches(Some((zero_w, 0, 540)), zero_w));
    }
}
