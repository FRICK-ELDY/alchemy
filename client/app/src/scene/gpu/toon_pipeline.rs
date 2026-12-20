//! Standard Toon (lilToon core) and backface-extruded Outline render pipeline setup (R1-3).
//!
//! Guarantees: pipelines share `@group(0)` (Uniforms + epoch_out) and `@group(2)` (FrameLights)
//! with the PBS pipeline, paired with a 1×1 white default Toon bind group.
//! Non-guarantees: material uniform updates or per-frame draw ordering.

use crate::scene::MeshVertex;

pub(super) struct ToonPipelines {
    pub(super) toon_pipeline: wgpu::RenderPipeline,
    pub(super) toon_outline_pipeline: wgpu::RenderPipeline,
    pub(super) toon_material_bgl: wgpu::BindGroupLayout,
    pub(super) toon_default_bg: wgpu::BindGroup,
}

pub(super) fn create_toon_pipelines(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    surface_format: wgpu::TextureFormat,
    draw_bgl: &wgpu::BindGroupLayout,
    frame_lights_bgl: &wgpu::BindGroupLayout,
    base_color_sampler: &wgpu::Sampler,
    toon_uniform_buffer: &wgpu::Buffer,
) -> ToonPipelines {
    let toon_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("world-toon-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../../shader_toon.wgsl").into()),
    });

    let toon_material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("material-toon-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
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
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    });

    let toon_white_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("toon-default-white-tex"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &toon_white_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[255, 255, 255, 255],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let toon_white_view = toon_white_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let toon_default_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("toon-default-bg"),
        layout: &toon_material_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&toon_white_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(base_color_sampler),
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
                resource: wgpu::BindingResource::TextureView(&toon_white_view),
            },
        ],
    });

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
