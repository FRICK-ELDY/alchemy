//! Standard Toon (lilToon core) and backface-extruded Outline render pipeline setup (R1-3 / s-1044).
//!
//! Guarantees:
//! - Pipelines share `@group(0)` (Uniforms + epoch_out) and `@group(2)` (FrameLights) with PBS.
//! - `@group(1)` BindGroupLayout exposes all 6 lilToon texture bindings (`0=base_color`,
//!   `3=matcap`, `4=normal`, `5=shadow_mask`, `6=emission`, `7=alpha_mask`), shared filtering
//!   sampler (`1`), and dynamic `MaterialToonUniform` buffer (`2`).
//! - Pre-allocated `toon_default_bg` binds 1×1 white / flat-normal fallbacks from [`GpuTextureCache`].
//!
//! Non-guarantees: material uniform updates, bind group cache eviction, or per-frame draw ordering.

use crate::material::{DefaultTextureKind, GpuTextureCache};
use crate::scene::MeshVertex;

pub(super) struct ToonPipelines {
    pub(super) toon_pipeline: wgpu::RenderPipeline,
    pub(super) toon_outline_pipeline: wgpu::RenderPipeline,
    pub(super) toon_material_bgl: wgpu::BindGroupLayout,
    pub(super) toon_default_bg: wgpu::BindGroup,
}

/// Borrowed texture views for all 6 Toon `@group(1)` texture slots (s-1044).
pub(super) struct ToonMaterialTextureViews<'a> {
    pub(super) base_color: &'a wgpu::TextureView,
    pub(super) matcap: &'a wgpu::TextureView,
    pub(super) normal: &'a wgpu::TextureView,
    pub(super) shadow_mask: &'a wgpu::TextureView,
    pub(super) emission: &'a wgpu::TextureView,
    pub(super) alpha_mask: &'a wgpu::TextureView,
}

#[inline]
fn fragment_texture_bgl_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// Build one `@group(1)` Toon bind group matching `shader_toon.wgsl` bindings `0..=7` (s-1044).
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
        ],
    })
}

pub(super) fn create_toon_pipelines(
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
            fragment_texture_bgl_entry(0),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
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
            fragment_texture_bgl_entry(3),
            fragment_texture_bgl_entry(4),
            fragment_texture_bgl_entry(5),
            fragment_texture_bgl_entry(6),
            fragment_texture_bgl_entry(7),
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

    let toon_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("toon-mesh-pipeline"),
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
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    let toon_outline_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("toon-outline-pipeline"),
        layout: Some(&toon_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &toon_shader,
            entry_point: Some("vs_outline"),
            buffers: std::slice::from_ref(&mesh_vertex_layout),
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &toon_shader,
            entry_point: Some("fs_outline"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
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
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    ToonPipelines {
        toon_pipeline,
        toon_outline_pipeline,
        toon_material_bgl,
        toon_default_bg,
    }
}
