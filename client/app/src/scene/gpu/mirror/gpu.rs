//! GPU offscreen RTT, projective mirror surface pipeline, and isolated mirror uniform pool.
//!
//! Guarantees:
//! - Reallocates the mirror RTT (color + Depth32Float) only when requested dimensions change.
//! - Uses a dedicated [`DrawUniformPool`] so mirror draws never overwrite main-pass uniforms.
//! - Shares `surface_format` with `SceneGpu` pipelines to avoid double tone-mapping / gamma drift.

use crate::scene::MeshVertex;

use super::super::primitives::create_depth_view;
use super::super::uniform_pool::DrawUniformPool;

/// WGSL source for the planar mirror surface shader (`vs_main` + `fs_main`).
pub(super) const SHADER_MIRROR_SURFACE_WGSL: &str =
    include_str!("../../../shader_mirror_surface.wgsl");

/// Initial slot capacity for the mirror-only dynamic uniform pool (`AvatarsOnly` stays small).
const INITIAL_MIRROR_UNIFORM_CAPACITY: usize = 64;

/// Default viewport assumption before callers invoke `SceneGpu::set_render_target_size`.
const DEFAULT_VIEWPORT_DIMS: (u32, u32) = (1024, 1024);

pub(super) struct MirrorRtt {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) color_view: wgpu::TextureView,
    pub(super) depth_view: wgpu::TextureView,
    pub(super) surface_bg: wgpu::BindGroup,
}

/// GPU state owned by [`crate::scene::SceneGpu`] for Phase-1 planar mirror rendering.
pub(in crate::scene::gpu) struct MirrorGpu {
    pub(in crate::scene::gpu) surface_pipeline: wgpu::RenderPipeline,
    surface_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    rtt: Option<MirrorRtt>,
    /// Isolated dynamic uniform pool for the reflection pass (never aliases main `draw_uniforms`).
    pub(in crate::scene::gpu) draw_uniforms: DrawUniformPool,
    /// Latest active render-target pixel dimensions used to scale mirror RTT resolution.
    pub(in crate::scene::gpu) viewport_dims: (u32, u32),
}

impl MirrorGpu {
    pub(in crate::scene::gpu) fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        draw_bgl: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("planar-mirror-surface-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_MIRROR_SURFACE_WGSL.into()),
        });

        let surface_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("planar-mirror-surface-bgl"),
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
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("planar-mirror-surface-pipeline-layout"),
            bind_group_layouts: &[draw_bgl, &surface_bgl],
            push_constant_ranges: &[],
        });

        let vertex_attrs = wgpu::vertex_attr_array![
            0 => Float32x3,
            1 => Float32x3,
            2 => Float32x4,
            3 => Float32x2,
        ];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vertex_attrs,
        };

        let surface_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("planar-mirror-surface-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[vertex_layout],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // Active mirrors are only selected when the camera is strictly on the +Y front
                // side (`signed_dist > MIRROR_MIN_FRONT_DIST_M`); back-face views fall back to the
                // regular `QuadMesh` material pass.
                cull_mode: Some(wgpu::Face::Back),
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

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("planar-mirror-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let draw_uniforms =
            DrawUniformPool::new(device, draw_bgl, epoch_out, INITIAL_MIRROR_UNIFORM_CAPACITY);

        Self {
            surface_pipeline,
            surface_bgl,
            sampler,
            rtt: None,
            draw_uniforms,
            viewport_dims: DEFAULT_VIEWPORT_DIMS,
        }
    }

    pub(in crate::scene::gpu) fn rebuild_draw_bind_group(
        &mut self,
        device: &wgpu::Device,
        draw_bgl: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        self.draw_uniforms
            .rebuild_bind_group(device, draw_bgl, epoch_out);
    }

    /// Ensure the offscreen RTT exists at `(width, height)`, reallocating only on size change.
    pub(in crate::scene::gpu) fn ensure_rtt(
        &mut self,
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) {
        let w = width.max(1);
        let h = height.max(1);
        if self
            .rtt
            .as_ref()
            .is_some_and(|r| r.width == w && r.height == h)
        {
            return;
        }
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("planar-mirror-rtt-color"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: surface_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = create_depth_view(device, w, h);
        let surface_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("planar-mirror-surface-bg"),
            layout: &self.surface_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.rtt = Some(MirrorRtt {
            width: w,
            height: h,
            color_view,
            depth_view,
            surface_bg,
        });
    }

    /// Release the offscreen mirror RTT (color + depth, up to ~8 MiB VRAM) on room leave /
    /// empty-shell reset.
    pub(in crate::scene::gpu) fn release_rtt(&mut self) {
        self.rtt = None;
    }

    #[inline]
    pub(in crate::scene::gpu) fn rtt_targets(
        &self,
    ) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.rtt.as_ref().map(|r| (&r.color_view, &r.depth_view))
    }

    #[inline]
    pub(in crate::scene::gpu) fn surface_bind_group(&self) -> Option<&wgpu::BindGroup> {
        self.rtt.as_ref().map(|r| &r.surface_bg)
    }
}
