//! XR session overlay bundle: controller render-model GPU upload/draw, lasers, 3D Gizmo,
//! and optional emulator solid hand proxies.
//!
//! Guarantees: textured controller submeshes share a single render pass per eye without
//! per-frame allocations; laser and Gizmo prepare/draw delegate to pre-allocated overlays.
//! Non-guarantees: Dash panel rendering (→ `SpatialLensGpu`) or OpenXR handle lifetimes.

use anyhow::Result;
use glam::Mat4;

use alchemy_client_core::gizmo::GizmoMeshData;

use crate::mesh::{CpuSubmesh, CpuTexturedMesh};

use super::gizmo::GizmoOverlay;
use super::laser::{LaserBeamOverlay, PreparedLaser};
use super::laser_geometry::{LaserBeamDraw, LASER_BEAM_SLOTS};
use super::pipelines::{
    begin_load_pass, create_flat_bgl, create_flat_pipeline, create_rgba_texture,
    upload_textured_mesh, write_uniforms, GpuMesh, OverlayUniforms, TexVertex, TEX_WGSL,
};
#[cfg(feature = "xr-emulator")]
use super::pipelines::{unit_proxy_box_submesh, upload_pos_mesh};

struct TexturedSubGpu {
    mesh: GpuMesh,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    factor: [f32; 4],
    node_index: usize,
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
}

pub struct GpuController {
    submeshes: Vec<TexturedSubGpu>,
}

/// Pipelines + laser geometry for XR overlays (Dash is SpatialLensGpu).
pub struct XrOverlays {
    device: wgpu::Device,
    queue: wgpu::Queue,
    tex_pipeline: wgpu::RenderPipeline,
    #[cfg(feature = "xr-emulator")]
    flat_pipeline: wgpu::RenderPipeline,
    tex_bgl: wgpu::BindGroupLayout,
    #[cfg(feature = "xr-emulator")]
    flat_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white_tex: wgpu::Texture,
    white_view: wgpu::TextureView,
    #[cfg(feature = "xr-emulator")]
    proxy_box_mesh: GpuMesh,
    laser: LaserBeamOverlay,
    gizmo: GizmoOverlay,
    /// Owned UBO/BG for in-flight `draw_solid` commands (cleared after submit).
    #[cfg(feature = "xr-emulator")]
    solid_keep: std::sync::Mutex<Vec<(wgpu::Buffer, wgpu::BindGroup)>>,
}

impl XrOverlays {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let device = device.clone();
        let queue = queue.clone();

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("xr-overlay-tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let flat_bgl = create_flat_bgl(&device);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("xr-overlay-samp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let tex_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("xr-overlay-tex"),
            source: wgpu::ShaderSource::Wgsl(TEX_WGSL.into()),
        });

        let tex_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("xr-overlay-tex-pl"),
            bind_group_layouts: &[&tex_bgl],
            push_constant_ranges: &[],
        });

        // Match SceneGpu (`Less`) — shared depth Load; LessEqual caused ash/SceneGpu mismatch.
        let depth_stencil = Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });

        let tex_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("xr-overlay-tex-pipe"),
            layout: Some(&tex_pl),
            vertex: wgpu::VertexState {
                module: &tex_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TexVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &tex_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let flat_pipeline = create_flat_pipeline(&device, &flat_bgl, format);
        #[cfg(feature = "xr-emulator")]
        let laser_flat_pipeline = flat_pipeline.clone();
        #[cfg(not(feature = "xr-emulator"))]
        let laser_flat_pipeline = flat_pipeline;

        let (white_tex, white_view) =
            create_rgba_texture(&device, &queue, &[255, 255, 255, 255], 1, 1);

        #[cfg(feature = "xr-emulator")]
        let proxy_box_mesh = upload_pos_mesh(&device, &unit_proxy_box_submesh())?;
        let laser = LaserBeamOverlay::from_flat_pipeline(
            &device,
            queue.clone(),
            &flat_bgl,
            laser_flat_pipeline,
        );
        let gizmo = GizmoOverlay::new(&device, &queue, format);

        Ok(Self {
            device,
            queue,
            tex_pipeline,
            #[cfg(feature = "xr-emulator")]
            flat_pipeline,
            tex_bgl,
            #[cfg(feature = "xr-emulator")]
            flat_bgl,
            sampler,
            white_tex,
            white_view,
            #[cfg(feature = "xr-emulator")]
            proxy_box_mesh,
            laser,
            gizmo,
            #[cfg(feature = "xr-emulator")]
            solid_keep: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// Drop ephemeral solid UBO/BG after the encoder that used them has been submitted.
    #[cfg(feature = "xr-emulator")]
    pub fn recycle_solid_scratch(&self) {
        if let Ok(mut slot) = self.solid_keep.lock() {
            slot.clear();
        }
    }

    pub fn upload_controller(&self, mesh: &CpuTexturedMesh) -> Result<GpuController> {
        let mut submeshes = Vec::with_capacity(mesh.submeshes.len());
        for sub in &mesh.submeshes {
            submeshes.push(self.upload_textured_sub(sub)?);
        }
        Ok(GpuController { submeshes })
    }

    fn upload_textured_sub(&self, sub: &CpuSubmesh) -> Result<TexturedSubGpu> {
        let mesh = upload_textured_mesh(&self.device, sub)?;
        let (tex, view) = match &sub.base_color {
            Some(img) => create_rgba_texture(
                &self.device,
                &self.queue,
                &img.pixels,
                img.width,
                img.height,
            ),
            None => (self.white_tex.clone(), self.white_view.clone()),
        };
        let uniform = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("xr-ctrl-ubo"),
            size: std::mem::size_of::<OverlayUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("xr-ctrl-bg"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Ok(TexturedSubGpu {
            mesh,
            uniform,
            bind_group,
            factor: sub.base_color_factor,
            node_index: sub.node_index,
            _texture: tex,
            _view: view,
        })
    }

    /// One pass for all controllers; caller supplies slices (no owned Vec) via `emit`.
    pub fn draw_controllers(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        mut emit: impl FnMut(&mut dyn FnMut(&GpuController, Mat4, &[Mat4], &[bool])),
    ) {
        let mut pass = begin_load_pass(encoder, color_view, depth_view, "xr-overlay-ctrl");
        pass.set_pipeline(&self.tex_pipeline);
        emit(&mut |gpu, root, worlds, visible| {
            for sub in &gpu.submeshes {
                if !visible.get(sub.node_index).copied().unwrap_or(false) {
                    continue;
                }
                let node_world = worlds
                    .get(sub.node_index)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                let mvp = view_proj * root * node_world;
                write_uniforms(&self.queue, &sub.uniform, mvp, sub.factor);
                pass.set_bind_group(0, &sub.bind_group, &[]);
                pass.set_vertex_buffer(0, sub.mesh.vbo.slice(..));
                pass.set_index_buffer(sub.mesh.ibo.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..sub.mesh.index_count, 0, 0..1);
            }
        });
    }

    /// Upload up to [`LASER_BEAM_SLOTS`] stage-space Bezier tubes **once** before the per-eye
    /// loop (s-554 / #556). Distinct GPU slots avoid submit-time VBO/UBO stomping when both
    /// hands draw a beam.
    pub fn prepare_lasers(
        &self,
        draws: &[Option<LaserBeamDraw>],
        radius: f32,
    ) -> [Option<PreparedLaser>; LASER_BEAM_SLOTS] {
        self.laser.prepare_many(draws, radius)
    }

    /// Draws one prepared laser slot for an eye's `view_proj` (s-554 / #556).
    ///
    /// Slot UBOs are rewritten per eye; curve VBOs stay from [`Self::prepare_lasers`].
    pub fn draw_prepared_laser(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        prepared: PreparedLaser,
    ) {
        self.laser
            .draw(encoder, color_view, depth_view, view_proj, prepared);
    }

    /// Upload 3D Gizmo mesh once per frame before per-eye [`Self::draw_gizmo`] calls (S14).
    pub fn prepare_gizmo(&mut self, mesh: &GizmoMeshData) -> bool {
        self.gizmo.prepare(&self.device, mesh)
    }

    /// Draw the prepared 3D Gizmo mesh for one eye (S14).
    pub fn draw_gizmo(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
    ) {
        self.gizmo.draw(encoder, color_view, depth_view, view_proj);
    }

    /// Flat-shaded proxy mesh (unit box). Used by XR emulator hand proxies.
    ///
    /// Each call creates a fresh uniform buffer so multiple solids in one encoder keep
    /// distinct transforms/colors. Call [`Self::recycle_solid_scratch`] after submit.
    #[cfg(feature = "xr-emulator")]
    pub fn draw_solid(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        model: Mat4,
        color: [f32; 4],
    ) {
        use wgpu::util::DeviceExt;
        let u = OverlayUniforms {
            mvp: (view_proj * model).to_cols_array_2d(),
            color,
        };
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("xr-overlay-solid-ubo"),
                contents: bytemuck::bytes_of(&u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("xr-overlay-solid-bg"),
            layout: &self.flat_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        {
            let mut pass = begin_load_pass(encoder, color_view, depth_view, "xr-overlay-solid");
            pass.set_pipeline(&self.flat_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.proxy_box_mesh.vbo.slice(..));
            pass.set_index_buffer(self.proxy_box_mesh.ibo.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.proxy_box_mesh.index_count, 0, 0..1);
        }
        if let Ok(mut slot) = self.solid_keep.lock() {
            slot.push((uniform, bg));
        }
    }
}
