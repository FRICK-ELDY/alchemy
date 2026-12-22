//! wgpu pipeline and fail-safe fallback renderer for `gateway_scene` (s-981).
//!
//! Guarantees:
//! - Uploads bundled simple-shape vertex/index buffers once at initialization (zero per-frame
//!   heap allocations or external asset loads).
//! - Validates WGSL via `wgpu::naga` before pipeline creation and falls back cleanly to
//!   `GatewaySceneRenderer::Fallback` if initialization fails, so the clear background + menu
//!   always remain usable.
//! - Encodes 0 draw calls when `should_render_garden(visibility)` is `false`.
//!
//! Non-guarantees:
//! - Dynamic mesh updates, PBR textures, or XR multi-view rendering.

#![forbid(unsafe_code)]

use anyhow::{anyhow, Result};
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::mesh::{
    unit_cone_cpu_mesh, unit_cube_cpu_mesh, unit_octahedron_cpu_mesh, unit_sphere_cpu_mesh, CpuMesh,
};

use super::handoff::{GardenGeneration, GardenLifecyclePhase};
use super::lifecycle::{should_render_garden, GardenFrameInput, GardenRenderOutcome};
use super::scene::{
    build_minimal_garden_objects, fill_garden_objects, garden_view_proj, GardenObject, GardenShape,
    DAWN_SKY_CLEAR, MAX_GARDEN_OBJECTS,
};
use super::shaders::{validate_garden_wgsl, FS_MESH, FS_SKY, GARDEN_WGSL, VS_MESH, VS_SKY};
use super::state::GardenVisualCacheKey;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GardenVertex {
    position: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GardenDrawUniform {
    mvp: [[f32; 4]; 4],
    normal_mat: [[f32; 4]; 4],
    base_color: [f32; 4],
    emissive: [f32; 4],
}

struct GardenMeshBuffers {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
}

impl GardenMeshBuffers {
    fn from_cpu_mesh(device: &wgpu::Device, label: &str, mesh: &CpuMesh) -> Result<Self> {
        if mesh.positions.is_empty() || mesh.indices.is_empty() {
            return Err(anyhow!("garden bundled mesh `{label}` is empty"));
        }
        if mesh.positions.len() != mesh.normals.len() {
            return Err(anyhow!(
                "garden bundled mesh `{label}` position/normal length mismatch"
            ));
        }
        let verts: Vec<GardenVertex> = mesh
            .positions
            .iter()
            .zip(mesh.normals.iter())
            .map(|(&position, &normal)| GardenVertex { position, normal })
            .collect();
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        Ok(Self {
            vertex_buffer,
            index_buffer,
            index_count: mesh.indices.len() as u32,
        })
    }
}

/// GPU pipelines and pre-uploaded simple-shape buffers for the minimal onboarding garden.
pub struct GatewaySceneGpu {
    sky_pipeline: wgpu::RenderPipeline,
    mesh_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_stride: u32,
    uniform_bg: wgpu::BindGroup,
    uniform_staging: Vec<u8>,
    last_state_key: Option<(GardenGeneration, u32, u32, u32, GardenVisualCacheKey)>,
    cube: GardenMeshBuffers,
    octahedron: GardenMeshBuffers,
    cone: GardenMeshBuffers,
    sphere: GardenMeshBuffers,
    objects: Vec<GardenObject>,
}

impl GatewaySceneGpu {
    /// Initialize all garden pipelines and upload bundled simple shapes.
    ///
    /// Wraps wgpu resource creation in a `Validation` error scope so device-side validation
    /// errors return `Err` and degrade cleanly to fallback instead of hitting uncaptured error.
    pub async fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Result<Self> {
        validate_garden_wgsl().map_err(|err| anyhow!("gateway_scene WGSL invalid: {err}"))?;

        let objects = build_minimal_garden_objects();
        if objects.is_empty() {
            return Err(anyhow!("gateway_scene has no objects"));
        }

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let built = Self::build_resources(device, surface_format, objects);
        let validation_err = device.pop_error_scope().await;
        if let Some(err) = validation_err {
            return Err(anyhow!("gateway_scene wgpu validation failed: {err}"));
        }
        built
    }

    fn build_resources(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        objects: Vec<GardenObject>,
    ) -> Result<Self> {
        let cube = GardenMeshBuffers::from_cpu_mesh(device, "garden-cube", &unit_cube_cpu_mesh())?;
        let octahedron = GardenMeshBuffers::from_cpu_mesh(
            device,
            "garden-octahedron",
            &unit_octahedron_cpu_mesh(),
        )?;
        let cone =
            GardenMeshBuffers::from_cpu_mesh(device, "garden-cone", &unit_cone_cpu_mesh(12))?;
        let sphere =
            GardenMeshBuffers::from_cpu_mesh(device, "garden-sphere", &unit_sphere_cpu_mesh(12))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gateway-scene-wgsl"),
            source: wgpu::ShaderSource::Wgsl(GARDEN_WGSL.into()),
        });

        let sky_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gateway-sky-layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gateway-sky-pipeline"),
            layout: Some(&sky_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(VS_SKY),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(FS_SKY),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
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
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gateway-mesh-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<GardenDrawUniform>() as u64,
                    ),
                },
                count: None,
            }],
        });

        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gateway-mesh-layout"),
            bind_group_layouts: &[&uniform_bgl],
            push_constant_ranges: &[],
        });

        let vertex_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
        ];

        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gateway-mesh-pipeline"),
            layout: Some(&mesh_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(VS_MESH),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GardenVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attrs,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(FS_MESH),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // Inverted cone for floating island spire uses negative Y scale, so disable
                // backface culling for the tiny static garden meshes.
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

        let align = device.limits().min_uniform_buffer_offset_alignment.max(1);
        let raw_size = std::mem::size_of::<GardenDrawUniform>() as u32;
        let uniform_stride = raw_size.div_ceil(align) * align;
        let slot_capacity = MAX_GARDEN_OBJECTS.max(objects.len());
        let total_bytes = u64::from(uniform_stride) * (slot_capacity as u64);

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gateway-mesh-uniforms"),
            size: total_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let uniform_bg =
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gateway-mesh-bg"),
                layout: &uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform_buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<GardenDrawUniform>() as u64
                        ),
                    }),
                }],
            });

        let uniform_staging = vec![0u8; total_bytes as usize];

        Ok(Self {
            sky_pipeline,
            mesh_pipeline,
            uniform_buffer,
            uniform_stride,
            uniform_bg,
            uniform_staging,
            last_state_key: None,
            cube,
            octahedron,
            cone,
            sphere,
            objects,
        })
    }

    /// Clear per-session uniform cache and transient object list without reallocating capacity (s-984).
    pub(super) fn release_transient_resources(&mut self) {
        self.last_state_key = None;
        self.uniform_staging.fill(0);
        self.objects.clear();
    }

    fn mesh_for(&self, shape: GardenShape) -> &GardenMeshBuffers {
        match shape {
            GardenShape::Cube => &self.cube,
            GardenShape::Octahedron => &self.octahedron,
            GardenShape::Cone => &self.cone,
            GardenShape::Sphere => &self.sphere,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        aspect: f32,
        garden: GardenFrameInput,
    ) -> usize {
        let state_key = (
            garden.generation,
            aspect.to_bits(),
            garden.focus_ndc_offset[0].to_bits(),
            garden.focus_ndc_offset[1].to_bits(),
            garden.visual.cache_key(),
        );
        if self.last_state_key != Some(state_key) {
            fill_garden_objects(&mut self.objects, garden.visual);
            let (_view, _proj, view_proj) = garden_view_proj(aspect, garden.focus_ndc_offset);
            let stride = self.uniform_stride as usize;
            let u_size = std::mem::size_of::<GardenDrawUniform>();
            let max_slots = self.uniform_staging.len() / stride.max(1);
            if self.objects.len() > max_slots {
                self.objects.truncate(max_slots);
            }
            for (i, obj) in self.objects.iter().enumerate() {
                let mvp = view_proj * obj.model_matrix();
                let uniform = GardenDrawUniform {
                    mvp: mvp.to_cols_array_2d(),
                    normal_mat: obj.normal_matrix().to_cols_array_2d(),
                    base_color: [obj.base_color[0], obj.base_color[1], obj.base_color[2], 1.0],
                    emissive: [obj.emissive[0], obj.emissive[1], obj.emissive[2], 0.0],
                };
                let start = i * stride;
                if let Some(dst) = self.uniform_staging.get_mut(start..start + u_size) {
                    dst.copy_from_slice(bytemuck::bytes_of(&uniform));
                }
            }
            queue.write_buffer(&self.uniform_buffer, 0, &self.uniform_staging);
            self.last_state_key = Some(state_key);
        }

        let clear = wgpu::Color {
            r: DAWN_SKY_CLEAR[0],
            g: DAWN_SKY_CLEAR[1],
            b: DAWN_SKY_CLEAR[2],
            a: DAWN_SKY_CLEAR[3],
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("gateway-garden-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        // 1. Dawn sky full-screen triangle (no depth write).
        pass.set_pipeline(&self.sky_pipeline);
        pass.draw(0..3, 0..1);

        // 2. Bundled simple-shape garden objects.
        pass.set_pipeline(&self.mesh_pipeline);
        for (i, obj) in self.objects.iter().enumerate() {
            let mesh = self.mesh_for(obj.shape);
            let dynamic_offset = self.uniform_stride * (i as u32);
            pass.set_bind_group(0, &self.uniform_bg, &[dynamic_offset]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
        }

        1 + self.objects.len()
    }
}

enum RendererInner {
    Ready(Box<GatewaySceneGpu>),
    Fallback,
}

/// Fail-safe Desktop wrapper around [`GatewaySceneGpu`].
///
/// Guarantees that initialization errors degrade cleanly to `Fallback` so the application keeps
/// rendering the lightweight clear background + Dash menu.
pub struct GatewaySceneRenderer {
    inner: RendererInner,
}

impl GatewaySceneRenderer {
    /// Attempt to initialize [`GatewaySceneGpu`], falling back cleanly on error.
    pub async fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        Self::from_init_result(GatewaySceneGpu::new(device, surface_format).await)
    }

    /// Construct from an explicit initialization result (used by unit tests to verify fallback).
    pub fn from_init_result(result: Result<GatewaySceneGpu>) -> Self {
        match result {
            Ok(gpu) => Self {
                inner: RendererInner::Ready(Box::new(gpu)),
            },
            Err(err) => {
                log::warn!(
                    "gateway_scene init failed; falling back to clear background + menu: {err:#}"
                );
                Self {
                    inner: RendererInner::Fallback,
                }
            }
        }
    }

    /// True when the garden GPU pipelines are ready; false when degraded to fallback.
    #[inline]
    pub fn is_ready(&self) -> bool {
        matches!(self.inner, RendererInner::Ready(_))
    }

    /// Clear transient GPU uniform cache on room entry / Leave / Logout handoff (s-984).
    pub fn release_transient_resources(&mut self) {
        if let RendererInner::Ready(gpu) = &mut self.inner {
            gpu.release_transient_resources();
        }
    }

    /// Drop GPU pipelines and buffers permanently on application exit (s-984).
    pub fn shutdown(&mut self) {
        self.inner = RendererInner::Fallback;
    }

    /// Render the garden iff `garden.phase` is `Active`, `garden.visibility` allows it, and GPU is ready.
    pub fn render_if_visible(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        aspect: f32,
        garden: GardenFrameInput,
    ) -> GardenRenderOutcome {
        if garden.phase != GardenLifecyclePhase::Active || !should_render_garden(garden.visibility)
        {
            return GardenRenderOutcome::SkippedHidden;
        }
        match &mut self.inner {
            RendererInner::Ready(gpu) => {
                let draw_calls = gpu.draw(queue, encoder, color_view, depth_view, aspect, garden);
                GardenRenderOutcome::Drawn { draw_calls }
            }
            RendererInner::Fallback => GardenRenderOutcome::FallbackBackground,
        }
    }
}
