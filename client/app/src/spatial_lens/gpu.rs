//! Instanced Spatial Lens GPU (x00f8 S1–S4 / foundation F2).
//!
//! Guarantees: naga-valid WGSL; 1 prim = 1 quad; LOD0 / LOD2;
//! per panel **color then depth shell**; **view-space Z back-to-front** (premul α, §3.1);
//! upload headers/prims with **dirty gate** (unchanged → no `write_buffer`); prim
//! **partial runs** when few slots change (headers are full-write only); Skip frames
//! also skip CPU mirror re-`extend`; cached bind group; premul α without depth write
//! on color pass; Tier-1 Static MSDF atlas bind.
//!
//! Depth shell intent: seal panel depth for later world / opaque readers in the frame.
//! Classic “draw near first → skip far FS” Early-Z does **not** apply between translucent
//! panels here — BTF color order is required for correct α; shell still runs after each
//! panel so the depth buffer ends consistent.
//!
//! Non-guarantees: XR CompositionLayerQuad; multi-eye UBO split;
//! CPU layout/paint skip on clean frames (still host-driven until F4 `view`).

#![forbid(unsafe_code)]

use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use alchemy_ui_text::{Tier2DirtyRect, TIER2_ATLAS_SIZE};

use super::msdf::{bake_raster_atlas, bake_static_atlas, ATLAS_SIZE};
use super::prim::{GpuPanelHeader, GpuUiPrim};
use super::shaders::instanced_prim_wgsl;

pub const VS_PRIM: &str = "vs_prim_quad";
pub const FS_PRIM: &str = "fs_prim";
pub const VS_PLATE: &str = "vs_panel_plate";
pub const FS_LOD2: &str = "fs_lod2";
pub const FS_DEPTH: &str = "fs_depth_mask";

/// Logical frame uniform (mat4x4 + 4×u32). Dynamic-offset slots are 256B-aligned.
const FRAME_UNIFORM_SIZE: u64 = 80;
const FRAME_DYNAMIC_ALIGN: u64 = 256;
/// Prefer full prim rewrite when dirty runs exceed this (few large writes beat many tiny ones).
const MAX_PARTIAL_PRIM_RUNS: usize = 8;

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
}

impl PanelDraw {
    /// True when this panel emits color (and therefore a depth shell).
    #[inline]
    fn draws_color(self) -> bool {
        self.lod_level >= 2 || self.prim_count > 0
    }
}

/// Parse + validate instanced prim WGSL (x00f8 S1).
#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_instanced_prim_wgsl() -> Result<(), String> {
    validate_wgsl_entries(
        instanced_prim_wgsl(),
        &[VS_PRIM, FS_PRIM, VS_PLATE, FS_LOD2, FS_DEPTH],
    )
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
    color_pipeline: wgpu::RenderPipeline,
    lod2_pipeline: wgpu::RenderPipeline,
    depth_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    frame_buf: wgpu::Buffer,
    panel_buf: wgpu::Buffer,
    prim_buf: wgpu::Buffer,
    msdf_view: wgpu::TextureView,
    msdf_samp: wgpu::Sampler,
    raster_view: wgpu::TextureView,
    tier2_tex: wgpu::Texture,
    tier2_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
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
    /// Reused each `draw_with_overrides` (per-storage view_proj · x00fa).
    vp_by_storage: Vec<Mat4>,
    /// Reused each `draw_with_overrides` (screen-space sort flags).
    screen_by_storage: Vec<bool>,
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

        let frame_slot_cap = 4u64;
        let frame_buf = empty_uniform(
            device,
            "spatial-lens-frame",
            frame_slot_cap * FRAME_DYNAMIC_ALIGN,
        );

        let (msdf_view, msdf_samp) = create_msdf_atlas(device, queue);
        let raster_view = create_raster_atlas(device, queue);
        let (tier2_tex, tier2_view) = create_tier2_atlas(device, queue);

        let panel_cap = 4u64;
        let prim_cap = 256u64;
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
        let bind_group = make_bind_group(
            device,
            &bind_group_layout,
            &frame_buf,
            &panel_buf,
            &prim_buf,
            AtlasBind {
                msdf_view: &msdf_view,
                msdf_samp: &msdf_samp,
                raster_view: &raster_view,
                tier2_view: &tier2_view,
            },
        );

        Ok(Self {
            color_pipeline,
            lod2_pipeline,
            depth_pipeline,
            bind_group_layout,
            frame_buf,
            panel_buf,
            prim_buf,
            msdf_view,
            msdf_samp,
            raster_view,
            tier2_tex,
            tier2_view,
            bind_group,
            panel_cap,
            prim_cap,
            frame_slot_cap,
            panels: Vec::new(),
            last_headers: Vec::new(),
            last_prims: Vec::new(),
            draw_order: Vec::new(),
            frame_staging: Vec::new(),
            vp_by_storage: Vec::new(),
            screen_by_storage: Vec::new(),
        })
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
                }
            }));
        }
        if !matches!(plan, PrimUploadPlan::Skip) {
            self.last_prims.clear();
            self.last_prims.extend_from_slice(prims);
        }
        report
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
            self.bind_group = make_bind_group(
                device,
                &self.bind_group_layout,
                &self.frame_buf,
                &self.panel_buf,
                &self.prim_buf,
                AtlasBind {
                    msdf_view: &self.msdf_view,
                    msdf_samp: &self.msdf_samp,
                    raster_view: &self.raster_view,
                    tier2_view: &self.tier2_view,
                },
            );
        }
        rebuilt
    }

    /// Upload Tier2 dirty patches (R8) from [`alchemy_ui_text::Tier2Atlas::take_dirty`].
    pub fn upload_tier2_dirty(&self, queue: &wgpu::Queue, dirty: &[Tier2DirtyRect]) {
        for d in dirty {
            if d.w == 0 || d.h == 0 || d.bytes.len() < (d.w * d.h) as usize {
                continue;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.tier2_tex,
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
        self.draw_with_overrides(encoder, queue, color_view, depth_view, view, proj, &[]);
    }

    /// Same as [`Self::draw`], with per-panel `view_proj` overrides (Desktop screen-space · x00fa).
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
            if !panel.draws_color() {
                // Empty LOD0: no color and no depth shell (avoid invisible world occluders).
                continue;
            }
            let dyn_off = panel.storage_index * (FRAME_DYNAMIC_ALIGN as u32);
            pass.set_bind_group(0, &self.bind_group, &[dyn_off]);

            if panel.lod_level >= 2 {
                pass.set_pipeline(&self.lod2_pipeline);
                pass.draw(0..6, 0..1);
            } else {
                pass.set_pipeline(&self.color_pipeline);
                pass.draw(0..6, 0..panel.prim_count);
            }

            // Seal this panel's depth before the next (nearer) panel's color. Does not buy
            // translucent FS Early-Z under BTF; it keeps the depth buffer consistent (§3.1).
            pass.set_pipeline(&self.depth_pipeline);
            pass.draw(0..6, 0..1);
        }
    }
}

/// View-space Z of a world point (camera looks down −Z; more negative = farther).
#[inline]
fn view_space_z(view: Mat4, world_pos: [f32; 3]) -> f32 {
    (view * Vec3::from_array(world_pos).extend(1.0)).z
}

/// Sort `order` (indices into `panels`) back-to-front by view-space Z (far / more-negative first).
/// `screen_by_storage[storage_index]` marks Desktop screen-space panels (sort as nearest).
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
            _ => {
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
    let view = upload_rgba_atlas(
        device,
        queue,
        "spatial-lens-msdf-atlas",
        bake_static_atlas(),
    );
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

fn create_tier2_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("spatial-lens-tier2-atlas"),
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

struct AtlasBind<'a> {
    msdf_view: &'a wgpu::TextureView,
    msdf_samp: &'a wgpu::Sampler,
    raster_view: &'a wgpu::TextureView,
    tier2_view: &'a wgpu::TextureView,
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
        assert!(instanced_prim_wgsl().contains("sample_tier2"));
        assert!(instanced_prim_wgsl().contains("sample_glyph_rect"));
        assert!(instanced_prim_wgsl().contains("@binding(3)"));
        assert!(instanced_prim_wgsl().contains("@binding(4)"));
        assert!(instanced_prim_wgsl().contains("@binding(5)"));
        assert!(instanced_prim_wgsl().contains("kind == 1u"));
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
        };
        assert!(!empty.draws_color());
        let lod2 = PanelDraw {
            storage_index: 1,
            lod_level: 2,
            prim_count: 0,
            world_pos: [0.0; 3],
        };
        assert!(lod2.draws_color());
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
            },
            PanelDraw {
                storage_index: 1,
                lod_level: 0,
                prim_count: 1,
                world_pos: [5.0, 0.0, -10.0], // far, offset on X (euclidean would still work;
                                              // view-Z is what we assert)
            },
            PanelDraw {
                storage_index: 2,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -4.0], // mid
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
            },
            PanelDraw {
                storage_index: 1,
                lod_level: 0,
                prim_count: 1,
                world_pos: [0.0, 0.0, -1.0],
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
}
