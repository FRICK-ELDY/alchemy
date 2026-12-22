//! Shared GPU uniform/slot types, WGSL entry constants, naga validation, and
//! render pipeline builders for `SpatialLensGpu`.
//!
//! Guarantees: every pipeline matches its WGSL shader entry points, target format,
//! premultiplied alpha blending, and depth-write contract.
//! Non-guarantees: dynamic buffer resizing or per-frame draw scheduling.

use bytemuck::{Pod, Zeroable};

use super::super::shaders::{instanced_prim_wgsl, lod1_plate_wgsl, mip_blit_wgsl};
use super::surface_cache::SurfaceCacheKey;

pub const VS_PRIM: &str = "vs_prim_quad";
pub const FS_PRIM: &str = "fs_prim";
pub const VS_PLATE: &str = "vs_panel_plate";
pub const FS_LOD2: &str = "fs_lod2";
pub const FS_DEPTH: &str = "fs_depth_mask";
const VS_LOD1: &str = "vs_lod1_plate";
const FS_LOD1: &str = "fs_lod1";
const VS_MIP_BLIT: &str = "vs_fullscreen_blit";
const FS_MIP_BLIT: &str = "fs_mip_blit";

/// Logical frame uniform (mat4x4 + 4×u32). Dynamic-offset slots are 256B-aligned.
pub(super) const FRAME_UNIFORM_SIZE: u64 = 80;
pub(super) const FRAME_DYNAMIC_ALIGN: u64 = 256;
pub(super) const BAKE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[repr(C, align(16))]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct FrameUniforms {
    pub(super) view_proj: [[f32; 4]; 4],
    /// Index into the GPU `panels` storage buffer (not draw-order index).
    pub(super) panel_index: u32,
    pub(super) _pad0: u32,
    pub(super) _pad1: u32,
    pub(super) _pad2: u32,
}

#[derive(Clone, Copy)]
pub(super) struct PanelDraw {
    /// Storage-buffer panel index (stable across back-to-front reorder).
    pub(super) storage_index: u32,
    pub(super) lod_level: u32,
    pub(super) prim_count: u32,
    /// World translation of the panel (column 3 of `world_matrix`).
    pub(super) world_pos: [f32; 3],
    /// Assigned bake pool index when `lod_level == 1` and bake is valid.
    pub(super) bake_slot: Option<u8>,
}

impl PanelDraw {
    /// True when this panel emits color (and therefore a depth shell).
    #[inline]
    pub(super) fn draws_color(self) -> bool {
        if self.lod_level >= 2 {
            true
        } else if self.lod_level == 1 {
            self.bake_slot.is_some() || self.prim_count > 0
        } else {
            self.prim_count > 0
        }
    }
}

pub(super) struct SurfaceCacheSlot {
    /// Keeps GPU allocation alive for views / bind groups.
    #[allow(dead_code)]
    pub(super) texture: wgpu::Texture,
    pub(super) sample_view: wgpu::TextureView,
    pub(super) mip0_view: wgpu::TextureView,
    /// Dedicated bake buffers (isolated from main-pass upload buffers).
    pub(super) bake_frame_buf: wgpu::Buffer,
    pub(super) bake_panel_buf: wgpu::Buffer,
    pub(super) bake_prim_buf: wgpu::Buffer,
    pub(super) bake_prim_cap: u64,
    pub(super) bake_bind_group: wgpu::BindGroup,
    /// Display bind group referencing main `frame_buf`, `panel_buf`, `sample_view`, `bake_samp`.
    pub(super) display_bind_group: wgpu::BindGroup,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) key: Option<SurfaceCacheKey>,
}

pub(super) struct BakeSlot {
    /// Keeps GPU allocation alive for views / bind groups.
    #[allow(dead_code)]
    pub(super) texture: wgpu::Texture,
    /// Full mip chain for LOD1 sampling.
    pub(super) sample_view: wgpu::TextureView,
    /// Mip 0 render target.
    pub(super) mip0_view: wgpu::TextureView,
    /// Per-mip views for downsample chain (len == mip_count).
    pub(super) mip_views: Vec<wgpu::TextureView>,
    /// `mip_blit_bgs[i]` samples `mip_views[i]` when writing `mip_views[i+1]`.
    pub(super) mip_blit_bgs: Vec<wgpu::BindGroup>,
    pub(super) display_bind_group: wgpu::BindGroup,
    #[allow(dead_code)]
    pub(super) size: u32,
    pub(super) assigned: Option<u32>,
    pub(super) valid: bool,
    pub(super) needs_bake: bool,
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

#[cfg_attr(not(test), allow(dead_code))]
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

pub(super) struct MainPipelines {
    pub(super) bind_group_layout: wgpu::BindGroupLayout,
    pub(super) color_pipeline: wgpu::RenderPipeline,
    pub(super) lod2_pipeline: wgpu::RenderPipeline,
    pub(super) depth_pipeline: wgpu::RenderPipeline,
    pub(super) bake_pipeline: wgpu::RenderPipeline,
    pub(super) surface_bake_pipeline: wgpu::RenderPipeline,
}

pub(super) struct Lod1MipPipelines {
    pub(super) lod1_bgl: wgpu::BindGroupLayout,
    pub(super) lod1_pipeline: wgpu::RenderPipeline,
    pub(super) mip_bgl: wgpu::BindGroupLayout,
    pub(super) mip_blit_pipeline: wgpu::RenderPipeline,
    pub(super) bake_samp: wgpu::Sampler,
}

fn depth_stencil_state(depth_write_enabled: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth32Float,
        depth_write_enabled,
        depth_compare: wgpu::CompareFunction::LessEqual,
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

fn sampled_d2_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
        },
        count: None,
    }
}

fn storage_ro_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn frame_uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn premul_target(format: wgpu::TextureFormat) -> [Option<wgpu::ColorTargetState>; 1] {
    [Some(wgpu::ColorTargetState {
        format,
        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    })]
}

struct PipelineSpec<'a> {
    label: &'a str,
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
    vs_entry: &'a str,
    fs_entry: &'a str,
    targets: &'a [Option<wgpu::ColorTargetState>],
    depth_stencil: Option<wgpu::DepthStencilState>,
}

fn build_pipeline(device: &wgpu::Device, spec: PipelineSpec<'_>) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.label),
        layout: Some(spec.layout),
        vertex: wgpu::VertexState {
            module: spec.shader,
            entry_point: Some(spec.vs_entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: spec.shader,
            entry_point: Some(spec.fs_entry),
            compilation_options: Default::default(),
            targets: spec.targets,
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: spec.depth_stencil,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

pub(super) fn create_main_pipelines(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
) -> MainPipelines {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("spatial-lens-instanced-prim"),
        source: wgpu::ShaderSource::Wgsl(instanced_prim_wgsl().into()),
    });

    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("spatial-lens-bgl"),
        entries: &[
            frame_uniform_entry(0),
            storage_ro_entry(1),
            storage_ro_entry(2),
            sampled_d2_entry(3),
            sampler_entry(4),
            sampled_d2_entry(5),
            sampled_d2_entry(6),
            sampled_d2_entry(7),
            sampled_d2_entry(8),
        ],
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("spatial-lens-pl"),
        bind_group_layouts: &[&bind_group_layout],
        push_constant_ranges: &[],
    });

    let surface_premul = premul_target(surface_format);
    let bake_premul = premul_target(BAKE_FORMAT);
    let depth_only = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: None,
        write_mask: wgpu::ColorWrites::empty(),
    })];

    let color_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-instanced-color",
            layout: &pipeline_layout,
            shader: &shader,
            vs_entry: VS_PRIM,
            fs_entry: FS_PRIM,
            targets: &surface_premul,
            depth_stencil: Some(depth_stencil_state(false)),
        },
    );
    let lod2_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-lod2",
            layout: &pipeline_layout,
            shader: &shader,
            vs_entry: VS_PLATE,
            fs_entry: FS_LOD2,
            targets: &surface_premul,
            depth_stencil: Some(depth_stencil_state(false)),
        },
    );
    let depth_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-depth-shell",
            layout: &pipeline_layout,
            shader: &shader,
            vs_entry: VS_PLATE,
            fs_entry: FS_DEPTH,
            targets: &depth_only,
            depth_stencil: Some(depth_stencil_state(true)),
        },
    );
    let bake_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-lod1-bake",
            layout: &pipeline_layout,
            shader: &shader,
            vs_entry: VS_PRIM,
            fs_entry: FS_PRIM,
            targets: &bake_premul,
            depth_stencil: None,
        },
    );
    let surface_bake_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-surface-cache-bake",
            layout: &pipeline_layout,
            shader: &shader,
            vs_entry: VS_PRIM,
            fs_entry: FS_PRIM,
            targets: &surface_premul,
            depth_stencil: None,
        },
    );

    MainPipelines {
        bind_group_layout,
        color_pipeline,
        lod2_pipeline,
        depth_pipeline,
        bake_pipeline,
        surface_bake_pipeline,
    }
}

pub(super) fn create_lod1_and_mip_pipelines(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
) -> Lod1MipPipelines {
    let lod1_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("spatial-lens-lod1-plate"),
        source: wgpu::ShaderSource::Wgsl(lod1_plate_wgsl().into()),
    });
    let lod1_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("spatial-lens-lod1-bgl"),
        entries: &[
            frame_uniform_entry(0),
            storage_ro_entry(1),
            sampled_d2_entry(2),
            sampler_entry(3),
        ],
    });
    let lod1_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("spatial-lens-lod1-pl"),
        bind_group_layouts: &[&lod1_bgl],
        push_constant_ranges: &[],
    });
    let surface_premul = premul_target(surface_format);
    let lod1_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-lod1",
            layout: &lod1_pl,
            shader: &lod1_shader,
            vs_entry: VS_LOD1,
            fs_entry: FS_LOD1,
            targets: &surface_premul,
            depth_stencil: Some(depth_stencil_state(false)),
        },
    );

    let mip_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("spatial-lens-mip-blit"),
        source: wgpu::ShaderSource::Wgsl(mip_blit_wgsl().into()),
    });
    let mip_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("spatial-lens-mip-bgl"),
        entries: &[sampled_d2_entry(0), sampler_entry(1)],
    });
    let mip_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("spatial-lens-mip-pl"),
        bind_group_layouts: &[&mip_bgl],
        push_constant_ranges: &[],
    });
    let mip_target = [Some(wgpu::ColorTargetState {
        format: BAKE_FORMAT,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })];
    let mip_blit_pipeline = build_pipeline(
        device,
        PipelineSpec {
            label: "spatial-lens-mip-blit",
            layout: &mip_pl,
            shader: &mip_shader,
            vs_entry: VS_MIP_BLIT,
            fs_entry: FS_MIP_BLIT,
            targets: &mip_target,
            depth_stencil: None,
        },
    );

    let bake_samp = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("spatial-lens-bake-samp"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });

    Lod1MipPipelines {
        lod1_bgl,
        lod1_pipeline,
        mip_bgl,
        mip_blit_pipeline,
        bake_samp,
    }
}
