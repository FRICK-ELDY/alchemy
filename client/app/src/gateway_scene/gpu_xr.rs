//! OpenXR stereo-eye GPU rendering for the client-local onboarding garden (`gateway_scene/`, s-995).
//!
//! Guarantees:
//! - Renders each stereo eye using `proj * view_stage * xr_garden_stage_transform()` so crystal,
//!   pedestal, islands, bridge scaffolds, and optional scenery share exact 3D stage positions
//!   across Left and Right eyes.
//! - Uses a stage-space-locked sky pipeline (`vs_sky_xr` / `fs_sky_xr`) driven by
//!   `(proj * view_stage).inverse()` so head pitch/yaw/roll never drags the dawn horizon.
//! - Zero per-frame heap allocations; reuses the pre-allocated uniform staging buffer and meshes.
//!
//! Non-guarantees:
//! - OpenXR swapchain acquire/release or session drop ordering (see `surface/xr/wgpu_session/`).

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use super::gpu::{GardenDrawUniform, GatewaySceneGpu};
use super::lifecycle::GardenFrameInput;
use super::scene::{fill_garden_objects, GardenShape, DAWN_SKY_CLEAR};
use super::scenery::GardenSceneryFrame;
use super::shaders::{FS_SKY_XR, VS_SKY_XR};
use super::xr_interaction::xr_garden_eye_view_proj;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct XrSkyUniform {
    inv_view_proj: [[f32; 4]; 4],
}

/// Pre-allocated GPU resources for the stage-fixed XR dawn sky pipeline.
pub(super) struct XrSkyGpu {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

impl XrSkyGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        shader: &wgpu::ShaderModule,
        sky_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let xr_sky_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gateway-xr-sky-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<XrSkyUniform>() as u64,
                    ),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gateway-xr-sky-layout"),
            bind_group_layouts: &[sky_bgl, &xr_sky_bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gateway-xr-sky-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(VS_SKY_XR),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(FS_SKY_XR),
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

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gateway-xr-sky-uniform"),
            size: std::mem::size_of::<XrSkyUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gateway-xr-sky-bg"),
            layout: &xr_sky_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        Self {
            pipeline,
            uniform_buffer,
            bg,
        }
    }
}

impl GatewaySceneGpu {
    /// Encode one OpenXR stereo eye pass of the stage-fixed onboarding garden.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_stereo_eye(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_stage: Mat4,
        proj: Mat4,
        aspect: f32,
        garden: GardenFrameInput,
        scenery: &GardenSceneryFrame<'_>,
        first_eye: bool,
    ) -> usize {
        let view_proj_stage = proj * view_stage;
        let inv_vp_stage = {
            let inv = view_proj_stage.inverse();
            if inv.is_finite() {
                inv
            } else {
                Mat4::IDENTITY
            }
        };
        let xr_sky_u = XrSkyUniform {
            inv_view_proj: inv_vp_stage.to_cols_array_2d(),
        };
        queue.write_buffer(
            &self.xr_sky.uniform_buffer,
            0,
            bytemuck::bytes_of(&xr_sky_u),
        );

        let garden_vp = xr_garden_eye_view_proj(view_stage, proj);
        self.scenery
            .sync_stereo_eye(queue, garden_vp, aspect, scenery, first_eye);

        // Rebuild mesh uniforms for this eye's exact stereo projection.
        self.last_state_key = None;
        fill_garden_objects(&mut self.objects, garden.visual);
        let stride = self.uniform_stride as usize;
        let u_size = std::mem::size_of::<GardenDrawUniform>();
        let max_slots = self.uniform_staging.len() / stride.max(1);
        if self.objects.len() > max_slots {
            self.objects.truncate(max_slots);
        }
        for (i, obj) in self.objects.iter().enumerate() {
            let uniform = GardenDrawUniform::from_object(garden_vp * obj.model_matrix(), obj);
            let start = i * stride;
            if let Some(dst) = self.uniform_staging.get_mut(start..start + u_size) {
                dst.copy_from_slice(bytemuck::bytes_of(&uniform));
            }
        }
        let upload_bytes = self
            .objects
            .len()
            .saturating_mul(stride)
            .min(self.uniform_staging.len());
        if upload_bytes > 0 {
            queue.write_buffer(
                &self.uniform_buffer,
                0,
                &self.uniform_staging[..upload_bytes],
            );
        }

        let clear = wgpu::Color {
            r: DAWN_SKY_CLEAR[0],
            g: DAWN_SKY_CLEAR[1],
            b: DAWN_SKY_CLEAR[2],
            a: DAWN_SKY_CLEAR[3],
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("gateway-garden-xr-eye-pass"),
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

        // 1. Stage-fixed dawn sky (horizon locked to stage space; no depth write).
        pass.set_pipeline(&self.xr_sky.pipeline);
        pass.set_bind_group(0, self.scenery.sky_bind_group(), &[]);
        pass.set_bind_group(1, &self.xr_sky.bg, &[]);
        pass.draw(0..3, 0..1);

        // 2. Optional distant silhouettes + bundled minimal simple-shape garden objects.
        pass.set_pipeline(&self.mesh_pipeline);
        let distant_draws = self.scenery.draw_distant(&mut pass, |shape| match shape {
            GardenShape::Cube => &self.cube,
            GardenShape::Octahedron => &self.octahedron,
            GardenShape::Cone => &self.cone,
            GardenShape::Sphere => &self.sphere,
        });
        for (i, obj) in self.objects.iter().enumerate() {
            let mesh = self.mesh_for(obj.shape);
            let dynamic_offset = self.uniform_stride * (i as u32);
            pass.set_bind_group(0, &self.uniform_bg, &[dynamic_offset]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
        }

        // 3. Optional dawn particles (0 draws in minimal mode; 1 instanced draw call when staged).
        let particle_draws = self.scenery.draw_particles(&mut pass);

        1 + distant_draws + self.objects.len() + particle_draws
    }
}
