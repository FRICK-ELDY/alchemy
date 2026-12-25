//! Standard Toon (lilToon core) static `(RenderMode, CullMode)` pipeline table and
//! backface-extruded Outline pipelines (R1-3 / s-1044 / s-1046).
//!
//! Guarantees:
//! - Pipelines share `@group(0)` (Uniforms + epoch_out) and `@group(2)` (FrameLights) with PBS.
//! - `@group(1)` BindGroupLayout exposes all 7 lilToon texture bindings (`0=base_color`,
//!   `3=matcap`, `4=normal`, `5=shadow_mask`, `6=emission`, `7=alpha_mask`,
//!   `8=outline_width_mask`), shared filtering sampler (`1`), and dynamic `MaterialToonUniform`
//!   buffer (`2`).
//! - Pre-builds all 9 static `(RenderMode, CullMode)` Toon variants (`Opaque`/`Cutout`/`Transparent`
//!   × `Back`/`Front`/`Off`) plus opaque and transparent Outline pipelines at startup (zero
//!   per-frame pipeline recreation).
//! - Pre-allocated `toon_default_bg` binds 1×1 white / flat-normal fallbacks from [`GpuTextureCache`].
//!
//! Non-guarantees: material uniform updates, bind group cache eviction, or per-frame draw ordering.

use alchemy_shared_sim::{LilToonCullMode, LilToonRenderMode};

use crate::material::{DefaultTextureKind, GpuTextureCache, ToonPipelineVariant};
use crate::scene::MeshVertex;

/// Total static Toon pipeline variants: `3 RenderMode × 3 CullMode = 9` (s-1046).
pub(crate) const TOON_PIPELINE_VARIANT_COUNT: usize = 9;

/// All 3 `LilToonRenderMode` values in canonical variant table order.
pub(crate) const ALL_RENDER_MODES: [LilToonRenderMode; 3] = [
    LilToonRenderMode::Opaque,
    LilToonRenderMode::Cutout,
    LilToonRenderMode::Transparent,
];

/// All 3 `LilToonCullMode` values in canonical variant table order.
pub(crate) const ALL_CULL_MODES: [LilToonCullMode; 3] = [
    LilToonCullMode::Back,
    LilToonCullMode::Front,
    LilToonCullMode::Off,
];

/// GPU-independent descriptor for one `(RenderMode, CullMode)` Toon pipeline variant (s-1046).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ToonPipelineVariantDesc {
    pub render_mode: LilToonRenderMode,
    pub cull_mode: LilToonCullMode,
    pub blend: wgpu::BlendState,
    pub depth_write_enabled: bool,
    pub wgpu_cull_mode: Option<wgpu::Face>,
}

/// Map `(RenderMode, CullMode)` into its deterministic `0..9` static pipeline table index (s-1046).
#[inline]
#[must_use]
pub(crate) const fn toon_pipeline_variant_index(variant: ToonPipelineVariant) -> usize {
    (variant.render_mode.as_u32() as usize) * 3 + (variant.cull_mode.as_u32() as usize)
}

/// Build the GPU-independent wgpu state spec for `(render_mode, cull_mode)` (s-1046).
#[inline]
#[must_use]
pub(crate) const fn toon_pipeline_variant_desc(
    render_mode: LilToonRenderMode,
    cull_mode: LilToonCullMode,
) -> ToonPipelineVariantDesc {
    let (blend, depth_write_enabled) = match render_mode {
        LilToonRenderMode::Opaque | LilToonRenderMode::Cutout => (wgpu::BlendState::REPLACE, true),
        LilToonRenderMode::Transparent => (wgpu::BlendState::ALPHA_BLENDING, false),
    };
    let wgpu_cull_mode = match cull_mode {
        LilToonCullMode::Back => Some(wgpu::Face::Back),
        LilToonCullMode::Front => Some(wgpu::Face::Front),
        LilToonCullMode::Off => None,
    };
    ToonPipelineVariantDesc {
        render_mode,
        cull_mode,
        blend,
        depth_write_enabled,
        wgpu_cull_mode,
    }
}

pub(crate) struct ToonPipelines {
    pub(crate) toon_pipelines: [wgpu::RenderPipeline; TOON_PIPELINE_VARIANT_COUNT],
    pub(crate) toon_outline_pipeline: wgpu::RenderPipeline,
    pub(crate) toon_outline_transparent_pipeline: wgpu::RenderPipeline,
    pub(crate) toon_material_bgl: wgpu::BindGroupLayout,
    pub(crate) toon_default_bg: wgpu::BindGroup,
}

/// Borrowed texture views for all 7 Toon `@group(1)` texture slots (s-1044 / s-1046).
pub(super) struct ToonMaterialTextureViews<'a> {
    pub(super) base_color: &'a wgpu::TextureView,
    pub(super) matcap: &'a wgpu::TextureView,
    pub(super) normal: &'a wgpu::TextureView,
    pub(super) shadow_mask: &'a wgpu::TextureView,
    pub(super) emission: &'a wgpu::TextureView,
    pub(super) alpha_mask: &'a wgpu::TextureView,
    pub(super) outline_width_mask: &'a wgpu::TextureView,
}

#[inline]
fn texture_bgl_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// Build one `@group(1)` Toon bind group matching `shader_toon.wgsl` bindings `0..=8` (s-1044 / s-1046).
pub(super) fn create_toon_material_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    toon_uniform_buffer: &wgpu::Buffer,
    views: ToonMaterialTextureViews<'_>,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(views.base_color),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: toon_uniform_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<
                        crate::material::MaterialToonUniform,
                    >() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(views.matcap),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(views.normal),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(views.shadow_mask),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(views.emission),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(views.alpha_mask),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(views.outline_width_mask),
            },
        ],
    })
}

fn build_outline_pipeline(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
    toon_pipeline_layout: &wgpu::PipelineLayout,
    toon_shader: &wgpu::ShaderModule,
    mesh_vertex_layout: &wgpu::VertexBufferLayout<'_>,
    transparent: bool,
) -> wgpu::RenderPipeline {
    let (blend, depth_write_enabled, label) = if transparent {
        (
            wgpu::BlendState::ALPHA_BLENDING,
            false,
            "toon-outline-transparent-pipeline",
        )
    } else {
        (wgpu::BlendState::REPLACE, true, "toon-outline-pipeline")
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(toon_pipeline_layout),
        vertex: wgpu::VertexState {
            module: toon_shader,
            entry_point: Some("vs_outline"),
            buffers: std::slice::from_ref(mesh_vertex_layout),
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: toon_shader,
            entry_point: Some("fs_outline"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Front),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

pub(crate) fn create_toon_pipelines(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
    draw_bgl: &wgpu::BindGroupLayout,
    frame_lights_bgl: &wgpu::BindGroupLayout,
    base_color_sampler: &wgpu::Sampler,
    toon_uniform_buffer: &wgpu::Buffer,
    texture_cache: &GpuTextureCache,
) -> ToonPipelines {
    let toon_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("world-toon-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../../shader_toon.wgsl").into()),
    });

    let toon_material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("material-toon-bgl"),
        entries: &[
            texture_bgl_entry(0, wgpu::ShaderStages::FRAGMENT),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                        crate::material::MaterialToonUniform,
                    >() as u64),
                },
                count: None,
            },
            texture_bgl_entry(3, wgpu::ShaderStages::FRAGMENT),
            texture_bgl_entry(4, wgpu::ShaderStages::FRAGMENT),
            texture_bgl_entry(5, wgpu::ShaderStages::FRAGMENT),
            texture_bgl_entry(6, wgpu::ShaderStages::FRAGMENT),
            texture_bgl_entry(7, wgpu::ShaderStages::FRAGMENT),
            texture_bgl_entry(8, wgpu::ShaderStages::VERTEX_FRAGMENT),
        ],
    });

    let default_white_srgb = texture_cache.default_view(DefaultTextureKind::WhiteSrgb);
    let default_white_linear = texture_cache.default_view(DefaultTextureKind::WhiteLinear);
    let default_flat_normal = texture_cache.default_view(DefaultTextureKind::FlatNormal);
    let toon_default_bg = create_toon_material_bind_group(
        device,
        &toon_material_bgl,
        base_color_sampler,
        toon_uniform_buffer,
        ToonMaterialTextureViews {
            base_color: default_white_srgb,
            matcap: default_white_srgb,
            normal: default_flat_normal,
            shadow_mask: default_white_linear,
            emission: default_white_srgb,
            alpha_mask: default_white_linear,
            outline_width_mask: default_white_linear,
        },
        "toon-default-bg",
    );

    let toon_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("toon-pipeline-layout"),
        bind_group_layouts: &[draw_bgl, &toon_material_bgl, frame_lights_bgl],
        push_constant_ranges: &[],
    });

    let mesh_vertex_attrs = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x4,
        3 => Float32x2,
    ];
    let mesh_vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<MeshVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &mesh_vertex_attrs,
    };

    let toon_pipelines = std::array::from_fn(|idx| {
        let render_mode = ALL_RENDER_MODES[idx / 3];
        let cull_mode = ALL_CULL_MODES[idx % 3];
        let desc = toon_pipeline_variant_desc(render_mode, cull_mode);
        let label = format!("toon-mesh-pipeline-{render_mode:?}-{cull_mode:?}");
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&label),
            layout: Some(&toon_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &toon_shader,
                entry_point: Some("vs_main"),
                buffers: std::slice::from_ref(&mesh_vertex_layout),
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &toon_shader,
                entry_point: Some("fs_toon"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(desc.blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: desc.wgpu_cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: desc.depth_write_enabled,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    });

    let toon_outline_pipeline = build_outline_pipeline(
        device,
        surface_format,
        &toon_pipeline_layout,
        &toon_shader,
        &mesh_vertex_layout,
        false,
    );
    let toon_outline_transparent_pipeline = build_outline_pipeline(
        device,
        surface_format,
        &toon_pipeline_layout,
        &toon_shader,
        &mesh_vertex_layout,
        true,
    );

    ToonPipelines {
        toon_pipelines,
        toon_outline_pipeline,
        toon_outline_transparent_pipeline,
        toon_material_bgl,
        toon_default_bg,
    }
}
