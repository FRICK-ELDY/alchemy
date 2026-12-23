//! Pre-allocated wgpu pipelines and bounded chunk-upload buffers for optional garden scenery
//! (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Pre-allocates fixed-size GPU buffers at initialization for sky gradient uniforms, distant
//!   scenery uniforms (`MAX_DISTANT_OBJECTS`), and instanced particles (`MAX_PARTICLES`) — zero
//!   per-frame buffer reallocations.
//! - Applies chunked uploads strictly from [`GardenSceneryFrame`] without exceeding
//!   `MAX_SCENERY_UPLOAD_BYTES_PER_FRAME` on the scenery staging path (first-person camera motion
//!   in s-1027 re-projects up to `MAX_DISTANT_OBJECTS` already-staged uniforms immediately so
//!   silhouettes stay locked to the active view).
//! - Draws all active dawn particles in a single instanced draw call (0 draw calls when minimal
//!   static mode or particles are unavailable).
//!
//! Non-guarantees:
//! - Real-time backdrop blur or external texture/GLB uploads.

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use super::super::gpu::{GardenDrawUniform, GardenMeshBuffers};
use super::super::handoff::GardenGeneration;
use super::super::locomotion::GardenCameraCacheKey;
use super::super::scene::{GardenObject, GardenShape};
use super::super::shaders::{FS_PARTICLE, VS_PARTICLE};
use super::assets::{ParticleInstanceGpu, SkyGradientParams};
use super::frame::GardenSceneryFrame;
use super::quality::{
    GardenSceneryMode, MAX_DISTANT_OBJECTS, MAX_PARTICLES, MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
};
use super::staging::{
    DISTANT_OBJECT_GPU_STRIDE_BYTES, PARTICLE_GPU_STRIDE_BYTES, PARTICLE_PASS_UNIFORM_GPU_BYTES,
    SKY_UNIFORM_GPU_BYTES,
};

/// Compute the updated distant-scenery re-projection cursor when the viewport/focus key changes.
///
/// Only schedules a refresh when a previous `view_proj` key existed and previously uploaded
/// distant slots (`prev_distant_count > 0`) may hold stale matrices; the initial `None -> Some`
/// transition writes fresh matrices directly and does not trigger a redundant next-frame upload.
pub(super) fn next_distant_refresh_cursor<K: Copy + PartialEq>(
    last_vp_key: Option<K>,
    vp_key: K,
    prev_distant_count: usize,
    current_cursor: Option<usize>,
) -> Option<usize> {
    if last_vp_key != Some(vp_key) {
        if last_vp_key.is_some() && prev_distant_count > 0 {
            Some(0)
        } else {
            current_cursor
        }
    } else {
        current_cursor
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ParticlePassUniform {
    pub(super) view_proj: [[f32; 4]; 4],
    pub(super) time_sec: f32,
    pub(super) opacity_scale: f32,
    pub(super) inv_aspect: f32,
    pub(super) _pad1: f32,
}

/// GPU resources for optional sky gradient, distant scenery, and instanced dawn particles.
pub(crate) struct GardenSceneryGpu {
    pub(super) sky_uniform_buffer: wgpu::Buffer,
    sky_bg: wgpu::BindGroup,
    pub(super) last_sky_params: Option<SkyGradientParams>,
    pub(super) last_generation: Option<GardenGeneration>,

    pub(super) distant_uniform_buffer: wgpu::Buffer,
    pub(super) distant_uniform_stride: u32,
    distant_bg: wgpu::BindGroup,
    pub(super) distant_objects: [Option<GardenObject>; MAX_DISTANT_OBJECTS],
    pub(super) distant_count: usize,
    pub(super) last_distant_vp_key: Option<(u32, GardenCameraCacheKey)>,
    pub(super) distant_refresh_cursor: Option<usize>,

    particle_pipeline: wgpu::RenderPipeline,
    pub(super) particle_uniform_buffer: wgpu::Buffer,
    particle_bg: wgpu::BindGroup,
    pub(super) particle_instance_buffer: wgpu::Buffer,
    pub(super) particle_count: usize,
}

impl GardenSceneryGpu {
    /// Create sky bind group layout (binding 0: `SkyGradientParams` uniform).
    pub(crate) fn create_sky_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gateway-sky-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<SkyGradientParams>() as u64,
                    ),
                },
                count: None,
            }],
        })
    }

    /// Build all optional scenery GPU buffers and the instanced particle pipeline.
    pub(crate) fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        shader: &wgpu::ShaderModule,
        sky_bgl: &wgpu::BindGroupLayout,
        mesh_uniform_bgl: &wgpu::BindGroupLayout,
        uniform_stride: u32,
    ) -> Self {
        let sky_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gateway-sky-uniform"),
            size: std::mem::size_of::<SkyGradientParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sky_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gateway-sky-bg"),
            layout: sky_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: sky_uniform_buffer.as_entire_binding(),
            }],
        });

        let distant_bytes = u64::from(uniform_stride) * (MAX_DISTANT_OBJECTS as u64);
        let distant_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gateway-distant-uniforms"),
            size: distant_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let distant_bg =
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gateway-distant-bg"),
                layout: mesh_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &distant_uniform_buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<GardenDrawUniform>() as u64
                        ),
                    }),
                }],
            });

        let particle_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gateway-particle-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                        ParticlePassUniform,
                    >() as u64),
                },
                count: None,
            }],
        });
        let particle_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gateway-particle-layout"),
            bind_group_layouts: &[&particle_bgl],
            push_constant_ranges: &[],
        });

        let particle_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 2,
            },
        ];

        let particle_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gateway-particle-pipeline"),
            layout: Some(&particle_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(VS_PARTICLE),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ParticleInstanceGpu>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &particle_attrs,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(FS_PARTICLE),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let particle_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gateway-particle-uniform"),
            size: std::mem::size_of::<ParticlePassUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let particle_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gateway-particle-bg"),
            layout: &particle_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: particle_uniform_buffer.as_entire_binding(),
            }],
        });

        let particle_instance_bytes =
            (std::mem::size_of::<ParticleInstanceGpu>() * MAX_PARTICLES) as u64;
        let particle_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gateway-particle-instances"),
            size: particle_instance_bytes,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            sky_uniform_buffer,
            sky_bg,
            last_sky_params: None,
            last_generation: None,
            distant_uniform_buffer,
            distant_uniform_stride: uniform_stride,
            distant_bg,
            distant_objects: [None; MAX_DISTANT_OBJECTS],
            distant_count: 0,
            last_distant_vp_key: None,
            distant_refresh_cursor: None,
            particle_pipeline,
            particle_uniform_buffer,
            particle_bg,
            particle_instance_buffer,
            particle_count: 0,
        }
    }

    /// Clear transient GPU scenery state without reallocating buffers (handoff / minimal switch).
    pub(crate) fn release_transient_resources(&mut self) {
        self.last_sky_params = None;
        self.last_generation = None;
        self.distant_objects = [None; MAX_DISTANT_OBJECTS];
        self.distant_count = 0;
        self.last_distant_vp_key = None;
        self.distant_refresh_cursor = None;
        self.particle_count = 0;
    }

    /// Sky uniform bind group used by the dawn sky render pipeline.
    #[inline]
    pub(crate) fn sky_bind_group(&self) -> &wgpu::BindGroup {
        &self.sky_bg
    }

    /// Apply chunked GPU uploads for this frame.
    pub(crate) fn sync_frame(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        aspect: f32,
        camera_key: GardenCameraCacheKey,
        scenery: &GardenSceneryFrame<'_>,
    ) {
        if scenery.reset_gpu_scenery
            || scenery.mode == GardenSceneryMode::MinimalStatic
            || self.last_generation != Some(scenery.generation)
        {
            self.distant_objects = [None; MAX_DISTANT_OBJECTS];
            self.distant_count = 0;
            self.last_distant_vp_key = None;
            self.distant_refresh_cursor = None;
            self.particle_count = 0;
            self.last_generation = Some(scenery.generation);
        }

        let mut bytes_written_this_frame = 0usize;

        if self.last_sky_params != Some(scenery.sky) {
            queue.write_buffer(
                &self.sky_uniform_buffer,
                0,
                bytemuck::bytes_of(&scenery.sky),
            );
            self.last_sky_params = Some(scenery.sky);
            bytes_written_this_frame =
                bytes_written_this_frame.saturating_add(SKY_UNIFORM_GPU_BYTES);
        }

        if scenery.mode == GardenSceneryMode::MinimalStatic {
            return;
        }

        let vp_key = (aspect.to_bits(), camera_key);
        let stride = self.distant_uniform_stride as usize;

        let prev_distant_count = self.distant_count;
        let upload_start = scenery.distant_upload_start;
        let mut upload_end = upload_start;

        if !scenery.distant_upload.is_empty() {
            for (offset, obj) in scenery.distant_upload.iter().enumerate() {
                let slot = upload_start + offset;
                if slot >= MAX_DISTANT_OBJECTS {
                    break;
                }
                self.distant_objects[slot] = Some(*obj);
                let uniform = GardenDrawUniform::from_object(view_proj * obj.model_matrix(), obj);
                queue.write_buffer(
                    &self.distant_uniform_buffer,
                    (slot * stride) as u64,
                    bytemuck::bytes_of(&uniform),
                );
                upload_end = slot + 1;
                bytes_written_this_frame =
                    bytes_written_this_frame.saturating_add(DISTANT_OBJECT_GPU_STRIDE_BYTES);
            }
        }
        self.distant_count = scenery.distant_draw_count.min(MAX_DISTANT_OBJECTS);

        if !scenery.particles_upload.is_empty() {
            let start = scenery.particles_upload_start.min(MAX_PARTICLES);
            let avail = MAX_PARTICLES.saturating_sub(start);
            let count = scenery.particles_upload.len().min(avail);
            if count > 0 {
                let byte_offset = (start * PARTICLE_GPU_STRIDE_BYTES) as u64;
                queue.write_buffer(
                    &self.particle_instance_buffer,
                    byte_offset,
                    bytemuck::cast_slice(&scenery.particles_upload[..count]),
                );
                bytes_written_this_frame =
                    bytes_written_this_frame.saturating_add(count * PARTICLE_GPU_STRIDE_BYTES);
            }
        }
        self.particle_count = scenery.particle_draw_count.min(MAX_PARTICLES);

        if self.particle_count > 0 {
            let safe_aspect = if aspect.is_finite() && aspect > 0.05 {
                aspect.clamp(0.25, 8.0)
            } else {
                16.0 / 9.0
            };
            let pu = ParticlePassUniform {
                view_proj: view_proj.to_cols_array_2d(),
                time_sec: scenery.time_sec,
                opacity_scale: 1.0,
                inv_aspect: 1.0 / safe_aspect,
                _pad1: 0.0,
            };
            queue.write_buffer(&self.particle_uniform_buffer, 0, bytemuck::bytes_of(&pu));
            bytes_written_this_frame =
                bytes_written_this_frame.saturating_add(PARTICLE_PASS_UNIFORM_GPU_BYTES);
        }

        debug_assert!(
            bytes_written_this_frame <= MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
            "scenery sync_frame exceeded per-frame upload ceiling: {} > {}",
            bytes_written_this_frame,
            MAX_SCENERY_UPLOAD_BYTES_PER_FRAME
        );

        let vp_changed = self.last_distant_vp_key != Some(vp_key);
        let full_first_person_refresh =
            camera_key.is_first_person() && vp_changed && self.distant_count > 0;
        self.distant_refresh_cursor = if full_first_person_refresh {
            Some(0)
        } else {
            next_distant_refresh_cursor(
                self.last_distant_vp_key,
                vp_key,
                prev_distant_count,
                self.distant_refresh_cursor,
            )
        };
        self.last_distant_vp_key = Some(vp_key);

        // Re-project staged distant silhouettes on camera/viewport change (all slots immediately
        // during first-person walking/look so none lag behind; chunked within upload budget in
        // fixed Welcome overview). Skips slots already written above this frame.
        if let Some(mut cursor) = self.distant_refresh_cursor {
            let mut remaining_slots = if full_first_person_refresh {
                self.distant_count
            } else {
                let remaining_bytes =
                    MAX_SCENERY_UPLOAD_BYTES_PER_FRAME.saturating_sub(bytes_written_this_frame);
                remaining_bytes / DISTANT_OBJECT_GPU_STRIDE_BYTES
            };
            while cursor < self.distant_count && remaining_slots > 0 {
                let already_written = cursor >= upload_start && cursor < upload_end;
                if !already_written {
                    if let Some(obj) = self.distant_objects[cursor] {
                        let uniform =
                            GardenDrawUniform::from_object(view_proj * obj.model_matrix(), &obj);
                        queue.write_buffer(
                            &self.distant_uniform_buffer,
                            (cursor * stride) as u64,
                            bytemuck::bytes_of(&uniform),
                        );
                        remaining_slots -= 1;
                    }
                }
                cursor += 1;
            }
            self.distant_refresh_cursor = if cursor < self.distant_count {
                Some(cursor)
            } else {
                None
            };
        }
    }

    /// Encode distant scenery mesh draws using the shared garden mesh pipeline.
    pub(crate) fn draw_distant<'a, F>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        mesh_for: F,
    ) -> usize
    where
        F: Fn(GardenShape) -> &'a GardenMeshBuffers,
    {
        let mut drawn = 0usize;
        for i in 0..self.distant_count {
            let Some(obj) = self.distant_objects[i] else {
                continue;
            };
            let mesh = mesh_for(obj.shape);
            let dynamic_offset = self.distant_uniform_stride * (i as u32);
            pass.set_bind_group(0, &self.distant_bg, &[dynamic_offset]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            drawn += 1;
        }
        drawn
    }

    /// Encode all active dawn particles in a single instanced draw call (0 draws when empty).
    pub(crate) fn draw_particles<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) -> usize {
        if self.particle_count == 0 {
            return 0;
        }
        pass.set_pipeline(&self.particle_pipeline);
        pass.set_bind_group(0, &self.particle_bg, &[]);
        pass.set_vertex_buffer(0, self.particle_instance_buffer.slice(..));
        pass.draw(0..6, 0..self.particle_count as u32);
        1
    }
}
