use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_shared_sim::demo::DEMO_MESH_ENTITY_ID as MESH_ENTITY_ID;
use anyhow::{Context, Result};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::mesh::CpuMesh;

use super::*;

#[derive(Default)]
struct MeshLodCache {
    pass_gen: u64,
    entries: HashMap<u32, (crate::asset_decode_budget::MeshLodLevel, u64)>,
}

struct GpuPrimitiveMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrimitiveMeshSlot {
    Cube,
    Sphere(usize),
    Quad,
}

pub struct SceneGpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub pipeline: wgpu::RenderPipeline,
    /// Surface / swapchain format used when this SceneGpu's pipelines were built.
    pub surface_format: wgpu::TextureFormat,
    /// blake3 → GPU mesh cache (multi-GLB; #354).
    world_meshes: HashMap<String, GpuWorldMesh>,
    /// Per-entity distance LOD hysteresis state with pass-generation pruning (S16 / S23).
    mesh_lod_state: MeshLodCache,
    /// MainHub / Leave: skip world GLB draw.
    empty_shell: bool,
    /// Pre-uploaded unit XZ quad (`[-0.5, +0.5]`, `y = 0`, normal `+Y`) for `QuadMesh` (s-812).
    quad_vertex_buffer: wgpu::Buffer,
    quad_index_buffer: wgpu::Buffer,
    quad_index_count: u32,
    box_vertex_buffer: wgpu::Buffer,
    box_index_buffer: wgpu::Buffer,
    box_index_count: u32,
    /// Pre-uploaded unit UV spheres (`radius = 0.5`) indexed by `SPHERE_MESH_SEGMENT_COUNTS` preset (s-772).
    sphere_meshes: [GpuPrimitiveMesh; alchemy_shared_sim::SPHERE_MESH_SEGMENT_COUNTS.len()],
    /// Dynamic-offset uniform slot pool shared by floor, meshes, boxes, and remotes (S23).
    draw_uniforms: DrawUniformPool,
    /// Reusable per-frame pose & draw-list cache populated once per frame in `sync_epoch_gpu` (S23).
    draw_cache: DrawFrameCache,
    shared: Arc<SharedState>,
    last_pose_log: Instant,
    /// Prev/Curr/Out storage + params for appearance-only interpolate (x0090/x0091).
    epoch_buffers: crate::sync::epoch_view::EpochGpuBuffers,
    epoch_interp_pipeline: wgpu::ComputePipeline,
    epoch_interp_bg: wgpu::BindGroup,
    /// Render bind layout (uniform + epoch_out storage).
    draw_bgl: wgpu::BindGroupLayout,
    /// Material bind layout (@group(1): baseColor texture + sampler; R0-2).
    material_bgl: wgpu::BindGroupLayout,
    /// Shared linear sampler for world baseColor textures (R0-2).
    base_color_sampler: wgpu::Sampler,
    /// 1×1 white sRGB fallback bind group for untextured meshes / floor / boxes (R0-2).
    default_white_bg: wgpu::BindGroup,
    /// Per-entity dynamic-offset PBS & Toon material uniform table (S18).
    material_table: crate::material::MaterialTableGpu,
    /// Standard Toon (lilToon core) pipeline & backface-extruded Outline pipeline (R1-3).
    /// Shares `@group(0)` and `@group(2)` (`FrameLights`) with the PBS `pipeline`.
    toon_pipeline: wgpu::RenderPipeline,
    toon_outline_pipeline: wgpu::RenderPipeline,
    #[allow(dead_code)]
    // P2-2: 未結線 — retained layout; per-draw Toon uses material_table dynamic offsets
    toon_material_bgl: wgpu::BindGroupLayout,
    /// Default Toon bind group (1x1 white baseColor + MatCap + dynamic Toon uniform buffer).
    toon_default_bg: wgpu::BindGroup,
    /// Unified `@group(2)` FrameLights GPU buffers & bind group (R1-1).
    frame_lights_gpu: crate::lighting::FrameLightsGpu,
    /// `entity_id` → index in last `epoch_out` pack (full active; x0091).
    epoch_entity_pack: HashMap<u32, u32>,
    /// Reusable per-frame buffer for active SoftLease co-editing presence outlines (S10 / S23).
    coedit_presence_buf: HashMap<u32, crate::sync::soft_lease_hint::CoeditPresenceKind>,
}

impl SceneGpu {
    pub fn from_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        mesh: &CpuMesh,
        shared: Arc<SharedState>,
    ) -> Result<Self> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform-epoch-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<Uniforms>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material-base-color-bgl"),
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
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                            crate::material::MaterialPbsUniform,
                        >()
                            as u64),
                    },
                    count: None,
                },
            ],
        });

        let material_table = crate::material::MaterialTableGpu::new(&device, &queue);

        let base_color_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("world-base-color-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let default_white_bg = create_srgb_texture_bind_group(
            &device,
            &queue,
            &material_bgl,
            &base_color_sampler,
            &material_table.pbs_buffer,
            1,
            1,
            &[255, 255, 255, 255],
            "default-white-base-color",
        )
        .expect("1x1 white fallback texture must always fit device limits");

        let initial_lights = crate::lighting::FrameLightsPacker::new_default();
        let frame_lights_gpu =
            crate::lighting::FrameLightsGpu::new(&device, &queue, &initial_lights);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout, &material_bgl, &frame_lights_gpu.bgl],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<MeshVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3,
                        1 => Float32x3,
                        2 => Float32x4,
                        3 => Float32x2,
                    ],
                }],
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

        // Standard Toon (lilToon core) + backface-extruded Outline pipelines (R1-3).
        // Shares `@group(0)` (Uniforms + epoch_out) and `@group(2)` (FrameLights) with PBS.
        let toon_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world-toon-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shader_toon.wgsl").into()),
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
                        >()
                            as u64),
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
                    resource: wgpu::BindingResource::Sampler(&base_color_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &material_table.toon_buffer,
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
            bind_group_layouts: &[
                &bind_group_layout,
                &toon_material_bgl,
                &frame_lights_gpu.bgl,
            ],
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

        let toon_outline_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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

        // Boot / Leave empty shell: no world GLB until Manifest remount upserts (#354).
        let empty_shell = mesh.indices.is_empty();
        let mut world_meshes = HashMap::new();
        if !empty_shell {
            // Non-empty boot mesh (tests / rare): treat as anonymous key so draw can fall back.
            let (vertex_buffer, index_buffer, index_count) = world_mesh_buffers(&device, mesh);
            let base_color_bg = mesh.base_color.as_ref().and_then(|img| {
                create_srgb_texture_bind_group(
                    &device,
                    &queue,
                    &material_bgl,
                    &base_color_sampler,
                    &material_table.pbs_buffer,
                    img.width,
                    img.height,
                    &img.pixels,
                    "world-mesh-base-color",
                )
            });
            world_meshes.insert(
                String::new(),
                GpuWorldMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count,
                    radius: mesh.radius.max(1e-3),
                    base_color_bg,
                    has_source_base_color: mesh.base_color.is_some(),
                },
            );
        }

        let quad_n = crate::mesh::DEFAULT_NORMAL;
        // +U = +X, +V = +Z, N = +Y → cross(N, T) = -Z = -V → handedness w = -1.0.
        let quad_t = [1.0, 0.0, 0.0, -1.0];
        let quad_verts = [
            MeshVertex {
                position: [-0.5, 0.0, -0.5],
                normal: quad_n,
                tangent: quad_t,
                uv0: [0.0, 0.0],
            },
            MeshVertex {
                position: [0.5, 0.0, -0.5],
                normal: quad_n,
                tangent: quad_t,
                uv0: [1.0, 0.0],
            },
            MeshVertex {
                position: [0.5, 0.0, 0.5],
                normal: quad_n,
                tangent: quad_t,
                uv0: [1.0, 1.0],
            },
            MeshVertex {
                position: [-0.5, 0.0, 0.5],
                normal: quad_n,
                tangent: quad_t,
                uv0: [0.0, 1.0],
            },
        ];
        // CCW when viewed from +Y so geometric normal aligns with `quad_n = +Y`.
        let quad_indices: [u32; 6] = [0, 3, 2, 0, 2, 1];
        let quad_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("quad-vertices"),
            contents: bytemuck::cast_slice(&quad_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let quad_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("quad-indices"),
            contents: bytemuck::cast_slice(&quad_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        const EPOCH_GPU_INITIAL_CAPACITY: u32 = 64;
        let (epoch_interp_pipeline, epoch_interp_bgl) =
            crate::sync::epoch_view::create_interpolate_pipeline(&device);
        let epoch_buffers =
            crate::sync::epoch_view::EpochGpuBuffers::new(&device, EPOCH_GPU_INITIAL_CAPACITY);
        let epoch_interp_bg = crate::sync::epoch_view::make_interp_bind_group(
            &device,
            &epoch_interp_bgl,
            &epoch_buffers,
        );

        let (box_verts, box_indices) = unit_cube_mesh();
        let box_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("box-vertices"),
            contents: bytemuck::cast_slice(&box_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let box_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("box-indices"),
            contents: bytemuck::cast_slice(&box_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let sphere_meshes = alchemy_shared_sim::SPHERE_MESH_SEGMENT_COUNTS.map(|segments| {
            let (verts, indices) = unit_sphere_mesh(segments);
            let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sphere-vertices"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sphere-indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            GpuPrimitiveMesh {
                vertex_buffer,
                index_buffer,
                index_count: indices.len() as u32,
            }
        });

        let draw_uniforms = DrawUniformPool::new(
            &device,
            &bind_group_layout,
            &epoch_buffers.out,
            INITIAL_DRAW_UNIFORM_CAPACITY,
        );

        Ok(Self {
            device,
            queue,
            pipeline,
            surface_format,
            world_meshes,
            mesh_lod_state: MeshLodCache::default(),
            empty_shell,
            quad_vertex_buffer,
            quad_index_buffer,
            quad_index_count: quad_indices.len() as u32,
            box_vertex_buffer,
            box_index_buffer,
            box_index_count: box_indices.len() as u32,
            sphere_meshes,
            draw_uniforms,
            draw_cache: DrawFrameCache::default(),
            shared,
            last_pose_log: Instant::now(),
            epoch_buffers,
            epoch_interp_pipeline,
            epoch_interp_bg,
            draw_bgl: bind_group_layout,
            material_bgl,
            base_color_sampler,
            default_white_bg,
            material_table,
            toon_pipeline,
            toon_outline_pipeline,
            toon_material_bgl,
            toon_default_bg,
            frame_lights_gpu,
            epoch_entity_pack: HashMap::new(),
            coedit_presence_buf: HashMap::new(),
        })
    }

    /// Apply cumulative pending remount snapshot (multi-GLB upsert / Leave empty shell; #354).
    ///
    /// Re-uploads only blake3s missing from the GPU cache (or after retain removed them).
    /// Placeholder→Ready for the same hex still re-uploads because remount clears that key
    /// via pending replace on upsert (same CpuMesh slot overwritten → we compare radius+index
    /// count as a cheap dirty check is insufficient; always replace existing keys when the
    /// pending snapshot lists them after an epoch bump that changed that entry).
    pub fn apply_world_mesh_state(&mut self, state: &PendingWorldMeshState) {
        if state.empty_shell {
            self.world_meshes.clear();
            self.mesh_lod_state.entries.clear();
            self.empty_shell = true;
            log::info!("SceneGpu world meshes cleared (empty shell)");
            return;
        }
        self.empty_shell = false;
        // Drop GPU entries no longer in the pending snapshot.
        self.world_meshes
            .retain(|blake3, _| state.meshes.contains_key(blake3));
        if state.meshes.is_empty() {
            self.mesh_lod_state.entries.clear();
        }
        for (blake3, mesh) in &state.meshes {
            // Skip re-upload when GPU already has this key with matching index_count+radius
            // (same successful remount polled again by a second surface / recreate).
            if let Some(existing) = self.world_meshes.get(blake3) {
                let radius = mesh.radius.max(1e-3);
                if existing.index_count == mesh.indices.len() as u32
                    && (existing.radius - radius).abs() < 1e-6
                    && existing.has_source_base_color == mesh.base_color.is_some()
                {
                    continue;
                }
            }
            let (vertex_buffer, index_buffer, index_count) = world_mesh_buffers(&self.device, mesh);
            let base_color_bg = mesh.base_color.as_ref().and_then(|img| {
                create_srgb_texture_bind_group(
                    &self.device,
                    &self.queue,
                    &self.material_bgl,
                    &self.base_color_sampler,
                    &self.material_table.pbs_buffer,
                    img.width,
                    img.height,
                    &img.pixels,
                    "world-mesh-base-color",
                )
            });
            self.world_meshes.insert(
                blake3.clone(),
                GpuWorldMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count,
                    radius: mesh.radius.max(1e-3),
                    base_color_bg,
                    has_source_base_color: mesh.base_color.is_some(),
                },
            );
            log::info!(
                "SceneGpu world mesh upsert: blake3={} indices={index_count} radius={:.3}",
                &blake3[..8.min(blake3.len())],
                mesh.radius.max(1e-3)
            );
        }
    }

    pub fn coin_pose(&self) -> EntityPose {
        let mesh_id = self.shared.mesh_entity_id();
        let id = if mesh_id == 0 {
            MESH_ENTITY_ID
        } else {
            mesh_id
        };
        self.shared
            .world
            .lock()
            .ok()
            .and_then(|w| w.entities.get(&id).copied())
            .unwrap_or_default()
    }

    /// Display-frame eye at `local_user_root` (x0092; delegates to [`SharedState::user_root_pose`]).
    pub fn user_root_pose(&self) -> EntityPose {
        self.shared.user_root_pose()
    }

    pub fn look(&self) -> CameraLook {
        self.shared.look.lock().ok().map(|g| *g).unwrap_or_default()
    }

    pub fn maybe_log_pose(&mut self) {
        let coin = self.coin_pose();
        let user = self.user_root_pose();
        if self.last_pose_log.elapsed() >= Duration::from_secs(1) {
            log::info!(
                "poses: coin=({:.3},{:.3},{:.3}) user_root=({:.3},{:.3},{:.3})",
                coin.x,
                coin.y,
                coin.z,
                user.x,
                user.y,
                user.z
            );
            self.last_pose_log = Instant::now();
        }
    }

    /// Desktop camera at display eye (or third-person offset) with client-local yaw/pitch.
    ///
    /// `eye` must already be feet-pivoted via [`crate::scene::desktop_display_eye`] (s-699).
    /// [`DesktopPov::ThirdPerson`] moves only the render camera (s-700); Grab/Intent stay on `eye`.
    pub fn desktop_view_proj(
        eye: EntityPose,
        look: CameraLook,
        aspect: f32,
        pov: DesktopPov,
    ) -> (Mat4, Mat4) {
        let yaw = look.yaw;
        let pitch = look.pitch.clamp(-1.54, 1.54);
        let forward = Vec3::new(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        )
        .normalize();
        let anchor = Vec3::new(eye.x, eye.y, eye.z);
        let cam = desktop_camera_position(anchor, look, pov);
        let view = Mat4::look_at_rh(cam, cam + forward, Vec3::Y);
        // Standard-Z depth (near=0.05, far=10_000.0). Non-guarantee: Reversed-Z is not yet
        // adopted, so adjacent distant geometry (>1 km) may exhibit depth quantization / Z-fighting.
        let proj = Mat4::perspective_rh(70.0_f32.to_radians(), aspect, 0.05, 10_000.0);
        (view, proj)
    }

    /// Upload Prev/Curr (full active), dispatch interpolate, refresh entity→pack map.
    ///
    /// Call **once per displayed frame** (Desktop once; XR once before the eye loop) —
    /// not inside per-eye [`Self::draw_world`]. Draw reads `epoch_out` (x0091).
    ///
    /// CPU pose cache (Grab/color) and GPU compute both apply the same frozen α —
    /// intentional dual path (no readback). Future MDI / CPU-only draw may drop compute.
    pub fn sync_epoch_gpu(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.refresh_draw_pose_cache();
        // Reuse frame-start freeze (Grab/color); only begin here if nothing froze yet.
        let Some(frame) = self.shared.epoch.display_frame_snapshot() else {
            return;
        };
        let n = frame.curr_rows.len() as u32;
        if n > self.epoch_buffers.capacity {
            let new_cap = n.next_power_of_two().max(64);
            self.epoch_buffers =
                crate::sync::epoch_view::EpochGpuBuffers::new(&self.device, new_cap);
            let layout = self.epoch_interp_pipeline.get_bind_group_layout(0);
            self.epoch_interp_bg = crate::sync::epoch_view::make_interp_bind_group(
                &self.device,
                &layout,
                &self.epoch_buffers,
            );
            self.rebuild_draw_bind_groups();
        }
        crate::sync::epoch_view::fill_entity_pack_index(
            &mut self.epoch_entity_pack,
            &frame.faces.curr,
            &frame.curr_rows,
        );
        self.epoch_buffers.upload_faces(
            &self.queue,
            &frame.prev_rows,
            &frame.curr_rows,
            frame.alpha,
        );
        if n == 0 {
            return;
        }
        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("epoch-interpolate"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.epoch_interp_pipeline);
            cpass.set_bind_group(0, &self.epoch_interp_bg, &[]);
            cpass.dispatch_workgroups(n.div_ceil(64), 1, 1);
        }
    }

    /// Snapshot world poses once per frame into reusable scratch buffers so [`Self::draw_world`]
    /// never locks `shared.world` or allocates per-eye `Vec`s (S23).
    fn refresh_draw_pose_cache(&mut self) {
        self.draw_cache.mesh_poses.clear();
        self.draw_cache.static_mesh_poses.clear();
        self.draw_cache.box_poses.clear();
        self.draw_cache.remote_poses.clear();

        let listed = self.shared.scene_meshes();
        let box_defs = self.shared.box_defs_snapshot();
        let local_root = self.shared.local_user_root();

        if let Ok(w) = self.shared.world.lock() {
            if listed.is_empty() {
                let mid = self.shared.mesh_entity_id();
                let id = if mid != 0 { mid } else { MESH_ENTITY_ID };
                if let Some(&pose) = w.entities.get(&id) {
                    self.draw_cache.mesh_poses.push((id, String::new(), pose));
                }
            } else {
                for (id, blake3) in listed {
                    if let Some(&pose) = w.entities.get(&id) {
                        self.draw_cache.mesh_poses.push((id, blake3, pose));
                    }
                }
            }

            for (&id, &pose) in &w.entities {
                if let Some(blake3) = box_defs.static_meshes.get(&id) {
                    self.draw_cache
                        .static_mesh_poses
                        .push((id, Arc::clone(blake3), pose));
                } else if let Some(shape) = box_defs.draw_shape(id) {
                    self.draw_cache.box_poses.push((id, pose, shape));
                }
                if is_user_root_entity(id)
                    && (local_root == LOCAL_USER_ROOT_UNSET || id != local_root)
                {
                    self.draw_cache.remote_poses.push((id, pose));
                }
            }
        }
    }

    fn rebuild_draw_bind_groups(&mut self) {
        self.draw_uniforms.rebuild_bind_group(
            &self.device,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );
    }

    /// Resolve draw uniforms: epoch pack when mirrored, else CPU `EntityPose` model.
    #[allow(clippy::too_many_arguments)] // draw path packs epoch/owned flags with TRS
    fn draw_uniforms_for(
        &self,
        view_proj: Mat4,
        camera_pos: Vec3,
        entity_id: u32,
        pose: EntityPose,
        pred_override: bool,
        scale_mul: Vec3,
        extra_rot: glam::Quat,
        color: [f32; 4],
    ) -> Uniforms {
        let encode_srgb = !self.surface_format.is_srgb();
        // Local prediction override (x00ab Grab or x00e6 PendingLocalOps) must win over
        // Epoch `out[pack]` (which ignores CPU TRS). Flag comes from `display_pose_for_draw`.
        if pred_override {
            let model = Mat4::from_scale_rotation_translation(
                pose.scale() * scale_mul,
                pose.rotation() * extra_rot,
                pose.position(),
            );
            return Uniforms::with_model(view_proj, model, color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos);
        }
        if let Some(&pack) = self.epoch_entity_pack.get(&entity_id) {
            Uniforms::with_epoch(view_proj, pack, scale_mul, extra_rot, color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos)
        } else {
            let model = Mat4::from_scale_rotation_translation(
                pose.scale() * scale_mul,
                pose.rotation() * extra_rot,
                pose.position(),
            );
            Uniforms::with_model(view_proj, model, color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos)
        }
    }

    /// Apply Per-Entity Material / Light parameters from the frozen per-frame [`FrameViewPair`]
    /// to GPU buffers (S7 / S18).
    ///
    /// Material table rebuild & upload is skipped when the scene generation is unchanged.
    /// Updates GPU uniform/storage buffers via `queue.write_buffer` only (no PSO rebuild).
    pub fn apply_frame_material_light(&mut self, frame: &crate::spatial_lens::FrameViewPair) {
        self.apply_frame_material_light_with_overlay(frame, None, None);
    }

    /// Same as [`Self::apply_frame_material_light`], also folding uncommitted `pending` / `draft`
    /// material edits for 0-latency local preview (S18).
    pub fn apply_frame_material_light_with_overlay(
        &mut self,
        frame: &crate::spatial_lens::FrameViewPair,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) {
        let ov_guard = self.shared.volatile_visual_overrides.lock().ok();
        let emissive_ov = ov_guard
            .as_deref()
            .map(|ov| (ov.emissive_rev, &ov.material_emissive));
        let light_ov = ov_guard.as_deref().map(|ov| &ov.light_intensity);

        self.material_table.upload_if_dirty_with_overrides(
            &self.queue,
            &frame.scene,
            pending,
            draft,
            emissive_ov,
        );

        let mut lights = crate::lighting::FrameLightsPacker::new_default();
        lights.pack_from_frame_with_overrides(frame, light_ov);
        self.frame_lights_gpu.upload(&self.queue, &lights);
    }

    /// Render the world into `color_view` / `depth_view`.
    ///
    /// # Precondition
    /// Callers must call [`Self::sync_epoch_gpu`] once per displayed frame before calling
    /// [`Self::draw_world`] (Desktop once; XR once before the eye loop) so `draw_cache` and
    /// `epoch_buffers` hold the current frame's frozen pose snapshot.
    #[allow(clippy::too_many_arguments)] // render pass bundling; highlight is Desktop-only pad
    pub fn draw_world(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
        load_op: wgpu::LoadOp<wgpu::Color>,
        // Desktop aim / held Grab highlight (entity id), if any.
        highlight_entity: Option<u32>,
    ) {
        let view_proj = proj * view;
        let view_det = view.determinant();
        let camera_pos = if view_det.is_finite() && view_det.abs() > 1e-12 {
            view.inverse().col(3).truncate()
        } else {
            Vec3::ZERO
        };

        let local_actor_id = self.shared.local_actor_id();
        if let Ok(mut hints) = self.shared.soft_lease_hints.lock() {
            hints.fill_active_presence(
                std::time::Instant::now(),
                local_actor_id,
                &mut self.coedit_presence_buf,
            );
        } else {
            self.coedit_presence_buf.clear();
        }

        // Phase 1 (before render pass): pack all uniforms into the dynamic-offset pool with zero
        // fixed 16-slot cap and zero `shared.world.lock()` inside `draw_world` (S23).
        self.draw_uniforms.begin_pass();
        self.draw_cache.mesh_draws.clear();
        self.draw_cache.static_mesh_draws.clear();
        self.draw_cache.pbs_box_draws.clear();
        self.draw_cache.toon_box_draws.clear();
        self.draw_cache.remote_draws.clear();

        self.mesh_lod_state.pass_gen = self.mesh_lod_state.pass_gen.wrapping_add(1);
        let pass_gen = self.mesh_lod_state.pass_gen;

        if !self.empty_shell {
            let mesh_tilt = glam::Quat::from_rotation_x(0.25);

            for (pose_idx, &(id, ref blake3, wire)) in self.draw_cache.mesh_poses.iter().enumerate()
            {
                let Some(gpu_mesh) = self.world_meshes.get(blake3.as_str()) else {
                    continue;
                };
                if gpu_mesh.index_count == 0 {
                    continue;
                }
                let (display, pred_override) = self.shared.display_pose_for_draw(id, wire);
                if !display.is_draw_safe() {
                    continue;
                }
                let dist_m = Vec3::new(display.x, display.y, display.z).distance(camera_pos);
                let entry = self.mesh_lod_state.entries.entry(id).or_default();
                let lod = crate::asset_decode_budget::select_mesh_lod(dist_m, entry.0);
                *entry = (lod, pass_gen);
                let use_proxy_box = lod == crate::asset_decode_budget::MeshLodLevel::ProxyBox;
                let visual_scale = if use_proxy_box {
                    alchemy_shared_sim::PHYS_BALL_RADIUS * 1.9
                } else {
                    (alchemy_shared_sim::PHYS_BALL_RADIUS * 0.95 / gpu_mesh.radius.max(1e-3))
                        .clamp(0.02, 4.0)
                };
                let scale_mul = Vec3::splat(visual_scale);
                if !scale_mul_draw_safe(scale_mul) {
                    continue;
                }
                let mesh_color = if !use_proxy_box && gpu_mesh.base_color_bg.is_some() {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    let height_t = (display.y / 5.0).clamp(0.0, 1.0);
                    [
                        (0.95 * height_t + 0.15).min(1.0),
                        (0.75 * (1.0 - height_t) + 0.25).min(1.0),
                        0.2,
                        1.0,
                    ]
                };
                let presence_mode =
                    presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
                let mesh_uniforms = self
                    .draw_uniforms_for(
                        view_proj,
                        camera_pos,
                        id,
                        display,
                        pred_override,
                        scale_mul,
                        mesh_tilt,
                        mesh_color,
                    )
                    .with_presence_outline(presence_mode);
                let Some(uniform_offset) = self.draw_uniforms.push(&mesh_uniforms) else {
                    break;
                };
                let (entity_is_toon, mat_offset) = self.material_table.resolve_entity_offset(id);
                self.draw_cache.mesh_draws.push(PreparedMeshDraw {
                    pose_idx,
                    uniform_offset,
                    entity_is_toon,
                    mat_offset,
                    use_proxy_box,
                    presence_mode,
                });
            }
        }

        // s-814: Component-authored `StaticMesh` + `MeshRenderer` + `Material` draws.
        // Kept outside `if !self.empty_shell` (like `box_poses`; `leave_room_local` clears
        // `box_defs`) so StaticMesh-only rooms still render loading placeholders before the
        // first GLB download finishes. Uses exact entity Transform (no legacy coin tilt or
        // auto-scale) and white uniform base when a GLB baseColorTexture is bound.
        for (pose_idx, &(id, ref blake3, wire)) in
            self.draw_cache.static_mesh_poses.iter().enumerate()
        {
            let (display, pred_override) = self.shared.display_pose_for_draw(id, wire);
            if !display.is_draw_safe() {
                continue;
            }
            let gpu_mesh = (!self.empty_shell)
                .then(|| self.world_meshes.get(blake3.as_ref()))
                .flatten()
                .filter(|m| m.index_count > 0);
            let dist_m = Vec3::new(display.x, display.y, display.z).distance(camera_pos);
            let entry = self.mesh_lod_state.entries.entry(id).or_default();
            let lod = crate::asset_decode_budget::select_mesh_lod(dist_m, entry.0);
            *entry = (lod, pass_gen);
            let use_proxy_box =
                gpu_mesh.is_none() || lod == crate::asset_decode_budget::MeshLodLevel::ProxyBox;
            let (entity_is_toon, mat_offset) = self.material_table.resolve_entity_offset(id);
            let has_base_color_tex = gpu_mesh.is_some_and(|m| m.base_color_bg.is_some());
            // Toon binds `toon_default_bg` (white 1x1) rather than `gpu_mesh.base_color_bg`,
            // so preserve `wire.color()` for Toon materials even when the GLB has a texture.
            let mut color = if !use_proxy_box && !entity_is_toon && has_base_color_tex {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                wire.color()
            };
            let highlighted =
                highlight_entity.is_some_and(|h| self.shared.grab_highlight_matches_drawn(h, id));
            if highlighted {
                color = [
                    (color[0] * 0.35 + 0.65).min(1.0),
                    (color[1] * 0.35 + 0.65).min(1.0),
                    (color[2] * 0.35 + 0.65).min(1.0),
                    1.0,
                ];
            }
            let presence_mode = presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
            let mesh_uniforms = self
                .draw_uniforms_for(
                    view_proj,
                    camera_pos,
                    id,
                    display,
                    pred_override,
                    Vec3::ONE,
                    glam::Quat::IDENTITY,
                    color,
                )
                .with_presence_outline(presence_mode);
            let Some(uniform_offset) = self.draw_uniforms.push(&mesh_uniforms) else {
                break;
            };
            self.draw_cache.static_mesh_draws.push(PreparedMeshDraw {
                pose_idx,
                uniform_offset,
                entity_is_toon,
                mat_offset,
                use_proxy_box,
                presence_mode,
            });
        }
        self.mesh_lod_state
            .entries
            .retain(|_, (_, gen)| *gen == pass_gen);

        let identity_rot = glam::Quat::IDENTITY;
        for &(id, wire, shape) in &self.draw_cache.box_poses {
            let (scale_mul, mesh_slot) = match shape {
                ProceduralDrawShape::Box { half_extents } => (
                    Vec3::new(
                        half_extents[0] * 2.0,
                        half_extents[1] * 2.0,
                        half_extents[2] * 2.0,
                    ),
                    PrimitiveMeshSlot::Cube,
                ),
                ProceduralDrawShape::Sphere { radius, segments } => {
                    let Some(preset_idx) =
                        alchemy_shared_sim::sphere_preset_index_for_segments(segments)
                    else {
                        continue;
                    };
                    (
                        Vec3::splat(radius * 2.0),
                        PrimitiveMeshSlot::Sphere(preset_idx),
                    )
                }
                ProceduralDrawShape::Quad { width, depth } => {
                    (Vec3::new(width, 1.0, depth), PrimitiveMeshSlot::Quad)
                }
            };
            let (display, pred_override) = self.shared.display_pose_for_draw(id, wire);
            if !display.is_draw_safe() || !scale_mul_draw_safe(scale_mul) {
                continue;
            }
            let mut color = wire.color();
            // s-736: Grab aim highlights ObjectRoot; MeshRenderer draw is often a descendant.
            let highlighted =
                highlight_entity.is_some_and(|h| self.shared.grab_highlight_matches_drawn(h, id));
            if highlighted {
                color = [
                    (color[0] * 0.35 + 0.65).min(1.0),
                    (color[1] * 0.35 + 0.65).min(1.0),
                    (color[2] * 0.35 + 0.65).min(1.0),
                    1.0,
                ];
            }
            let presence_mode = presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
            let box_uniforms = self
                .draw_uniforms_for(
                    view_proj,
                    camera_pos,
                    id,
                    display,
                    pred_override,
                    scale_mul,
                    identity_rot,
                    color,
                )
                .with_presence_outline(presence_mode);
            let Some(uniform_offset) = self.draw_uniforms.push(&box_uniforms) else {
                break;
            };
            let (entity_is_toon, mat_offset) = self.material_table.resolve_entity_offset(id);
            if entity_is_toon {
                self.draw_cache.toon_box_draws.push((
                    uniform_offset,
                    mat_offset,
                    presence_mode,
                    mesh_slot,
                ));
            } else {
                self.draw_cache.pbs_box_draws.push((
                    uniform_offset,
                    mat_offset,
                    presence_mode,
                    mesh_slot,
                ));
            }
        }

        // Personal-space fade (x0152): the viewer is the display-frame eye of local user_root.
        let eye = self.shared.user_root_pose().position();
        for &(id, pose) in &self.draw_cache.remote_poses {
            let scale_mul = Vec3::splat(REMOTE_ROOT_HALF_EXTENT * 2.0);
            let (display, pred_override) = self.shared.display_pose_for_draw(id, pose);
            if !display.is_draw_safe() || !scale_mul_draw_safe(scale_mul) {
                continue;
            }
            let opacity = self
                .shared
                .avatar_opacity(id, (display.position() - eye).length());
            if opacity <= 0.0 {
                continue;
            }
            let box_uniforms = self
                .draw_uniforms_for(
                    view_proj,
                    camera_pos,
                    id,
                    display,
                    pred_override,
                    scale_mul,
                    identity_rot,
                    display.color(),
                )
                .with_opacity(opacity);
            let Some(uniform_offset) = self.draw_uniforms.push(&box_uniforms) else {
                break;
            };
            self.draw_cache.remote_draws.push(uniform_offset);
        }

        // Single batched upload (auto-growing GPU buffer when slot_count > capacity).
        self.draw_uniforms.upload(
            &self.device,
            &self.queue,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );

        // Phase 2: render pass reading the single dynamic-offset uniform bind group.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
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
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(2, &self.frame_lights_gpu.bind_group, &[]);

            if !self.empty_shell {
                for draw in &self.draw_cache.mesh_draws {
                    let (_, ref blake3, _) = self.draw_cache.mesh_poses[draw.pose_idx];
                    let Some(gpu_mesh) = self.world_meshes.get(blake3.as_str()) else {
                        continue;
                    };
                    pass.set_pipeline(if draw.entity_is_toon {
                        &self.toon_pipeline
                    } else {
                        &self.pipeline
                    });
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                    pass.set_bind_group(
                        1,
                        if draw.entity_is_toon {
                            &self.toon_default_bg
                        } else if draw.use_proxy_box {
                            &self.default_white_bg
                        } else {
                            gpu_mesh
                                .base_color_bg
                                .as_ref()
                                .unwrap_or(&self.default_white_bg)
                        },
                        &[draw.mat_offset],
                    );
                    let draw_index_count = if draw.use_proxy_box {
                        pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            self.box_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        self.box_index_count
                    } else {
                        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            gpu_mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        gpu_mesh.index_count
                    };
                    pass.draw_indexed(0..draw_index_count, 0, 0..1);
                    if draw.entity_is_toon || draw.presence_mode > 0.5 {
                        let outline_offset = if draw.entity_is_toon {
                            draw.mat_offset
                        } else {
                            0
                        };
                        pass.set_bind_group(1, &self.toon_default_bg, &[outline_offset]);
                        pass.set_pipeline(&self.toon_outline_pipeline);
                        pass.draw_indexed(0..draw_index_count, 0, 0..1);
                    }
                }
            }

            // s-814: Render resolved `StaticMesh` draws outside `if !self.empty_shell` so
            // loading placeholder boxes remain visible while GLB downloads are in flight.
            for draw in &self.draw_cache.static_mesh_draws {
                let (_, ref blake3, _) = self.draw_cache.static_mesh_poses[draw.pose_idx];
                let gpu_mesh = (!self.empty_shell && !draw.use_proxy_box)
                    .then(|| self.world_meshes.get(blake3.as_ref()))
                    .flatten()
                    .filter(|m| m.index_count > 0);
                let use_box = gpu_mesh.is_none();
                pass.set_pipeline(if draw.entity_is_toon {
                    &self.toon_pipeline
                } else {
                    &self.pipeline
                });
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                pass.set_bind_group(
                    1,
                    if draw.entity_is_toon {
                        &self.toon_default_bg
                    } else if let Some(gm) = gpu_mesh {
                        gm.base_color_bg.as_ref().unwrap_or(&self.default_white_bg)
                    } else {
                        &self.default_white_bg
                    },
                    &[draw.mat_offset],
                );
                let draw_index_count = if use_box {
                    pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        self.box_index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    self.box_index_count
                } else if let Some(gm) = gpu_mesh {
                    pass.set_vertex_buffer(0, gm.vertex_buffer.slice(..));
                    pass.set_index_buffer(gm.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    gm.index_count
                } else {
                    continue;
                };
                pass.draw_indexed(0..draw_index_count, 0, 0..1);
                if draw.entity_is_toon || draw.presence_mode > 0.5 {
                    let outline_offset = if draw.entity_is_toon {
                        draw.mat_offset
                    } else {
                        0
                    };
                    pass.set_bind_group(1, &self.toon_default_bg, &[outline_offset]);
                    pass.set_pipeline(&self.toon_outline_pipeline);
                    pass.draw_indexed(0..draw_index_count, 0, 0..1);
                }
            }

            let bind_primitive = |pass: &mut wgpu::RenderPass<'_>,
                                  bound: &mut Option<PrimitiveMeshSlot>,
                                  slot: PrimitiveMeshSlot|
             -> u32 {
                let index_count = match slot {
                    PrimitiveMeshSlot::Cube => self.box_index_count,
                    PrimitiveMeshSlot::Sphere(idx) => self.sphere_meshes[idx].index_count,
                    PrimitiveMeshSlot::Quad => self.quad_index_count,
                };
                if *bound != Some(slot) {
                    match slot {
                        PrimitiveMeshSlot::Cube => {
                            pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                self.box_index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                        }
                        PrimitiveMeshSlot::Sphere(idx) => {
                            let mesh = &self.sphere_meshes[idx];
                            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                mesh.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                        }
                        PrimitiveMeshSlot::Quad => {
                            pass.set_vertex_buffer(0, self.quad_vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                self.quad_index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                        }
                    }
                    *bound = Some(slot);
                }
                index_count
            };
            let mut bound_primitive: Option<PrimitiveMeshSlot> = None;

            if !self.draw_cache.pbs_box_draws.is_empty() {
                pass.set_pipeline(&self.pipeline);
                for &(uniform_offset, mat_offset, _, slot) in &self.draw_cache.pbs_box_draws {
                    let index_count = bind_primitive(&mut pass, &mut bound_primitive, slot);
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.set_bind_group(1, &self.default_white_bg, &[mat_offset]);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                }
                let mut outline_bound = false;
                for &(uniform_offset, _, presence_mode, slot) in &self.draw_cache.pbs_box_draws {
                    if presence_mode > 0.5 {
                        if !outline_bound {
                            pass.set_pipeline(&self.toon_outline_pipeline);
                            pass.set_bind_group(1, &self.toon_default_bg, &[0]);
                            outline_bound = true;
                        }
                        let index_count = bind_primitive(&mut pass, &mut bound_primitive, slot);
                        pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                        pass.draw_indexed(0..index_count, 0, 0..1);
                    }
                }
            }
            if !self.draw_cache.toon_box_draws.is_empty() {
                pass.set_pipeline(&self.toon_pipeline);
                for &(uniform_offset, mat_offset, _, slot) in &self.draw_cache.toon_box_draws {
                    let index_count = bind_primitive(&mut pass, &mut bound_primitive, slot);
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.set_bind_group(1, &self.toon_default_bg, &[mat_offset]);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                }
                pass.set_pipeline(&self.toon_outline_pipeline);
                for &(uniform_offset, mat_offset, _, slot) in &self.draw_cache.toon_box_draws {
                    let index_count = bind_primitive(&mut pass, &mut bound_primitive, slot);
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.set_bind_group(1, &self.toon_default_bg, &[mat_offset]);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                }
            }
            if !self.draw_cache.remote_draws.is_empty() {
                let index_count =
                    bind_primitive(&mut pass, &mut bound_primitive, PrimitiveMeshSlot::Cube);
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(1, &self.default_white_bg, &[0]);
                for &uniform_offset in &self.draw_cache.remote_draws {
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                }
            }
        }
    }
}

/// Map co-editing SoftLease presence classification into `Uniforms::opacity[2]` (S10).
#[inline]
pub(crate) fn presence_outline_mode(
    kind: Option<crate::sync::soft_lease_hint::CoeditPresenceKind>,
) -> f32 {
    match kind {
        None => 0.0,
        Some(crate::sync::soft_lease_hint::CoeditPresenceKind::SelfEditing) => 1.0,
        Some(crate::sync::soft_lease_hint::CoeditPresenceKind::PeerEditing) => 2.0,
    }
}

pub(super) fn default_eye_pose() -> EntityPose {
    EntityPose {
        x: 0.0,
        y: DEFAULT_EYE_Y,
        z: 6.0,
        ..Default::default()
    }
}

/// Map local user_root id + wire + optional display freeze → FPS eye TRS (x0092).
///
/// Pure helper so unset / lerp / wire-fallback are unit-tested without constructing
/// full [`SharedState`]. Callers must not treat `wire` alone as view authority when a
/// freeze row exists.
pub(super) fn resolve_user_root_display_pose(
    local_id: u32,
    wire: EntityPose,
    frame: Option<&crate::sync::epoch_view::DisplayFrame>,
) -> EntityPose {
    if local_id == LOCAL_USER_ROOT_UNSET {
        return wire;
    }
    frame
        .and_then(|f| f.pose_for_entity(local_id))
        .map(|out| entity_pose_from_gpu_row(out, wire))
        .unwrap_or(wire)
}

/// Wire `Entity.holder` value corresponding to a `user_root` entity id, or `None` when unset / out of range (#558).
pub fn entity_holder_for_user_root(user_root_entity_id: u32) -> Option<u32> {
    if user_root_entity_id == LOCAL_USER_ROOT_UNSET
        || user_root_entity_id < alchemy_protocol::USER_ROOT_ENTITY_FIRST
    {
        return None;
    }
    let slot = user_root_entity_id - alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    if slot >= alchemy_protocol::USER_ROOT_SLOTS_MAX as u32 {
        return None;
    }
    Some(alchemy_protocol::entity_holder_from_slot(slot as u8))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum PendingLocalReconcileAction {
    None,
    Clear(u32),
    Push(u32, crate::sync::owned_prediction::PredictionPose),
}

pub(super) fn queue_grab_release_commit_into(
    q: &mut Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>,
    entity_id: u32,
    start_xyz: [f64; 3],
    end_xyz: [f64; 3],
) {
    use crate::spatial_lens::inspector_edit::{
        has_dirty_pos_delta, GrabReleasePosCommit, GRAB_RELEASE_COMMIT_EPS_M,
    };
    if !has_dirty_pos_delta(start_xyz, end_xyz, GRAB_RELEASE_COMMIT_EPS_M) {
        return;
    }
    if let Some(pos) = q.iter().position(|r| r.entity_id == entity_id) {
        if has_dirty_pos_delta(q[pos].start_xyz, end_xyz, GRAB_RELEASE_COMMIT_EPS_M) {
            q[pos].end_xyz = end_xyz;
        } else {
            q.remove(pos);
        }
        return;
    }
    const MAX_PENDING_GRAB_COMMITS: usize = 16;
    if q.len() >= MAX_PENDING_GRAB_COMMITS {
        q.remove(0);
    }
    q.push(GrabReleasePosCommit {
        entity_id,
        start_xyz,
        end_xyz,
    });
}

pub(super) fn drain_grab_release_commits_except_in(
    q: &mut Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>,
    active_grab_entity_id: u32,
) -> Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit> {
    if q.is_empty() {
        return Vec::new();
    }
    if active_grab_entity_id == 0 {
        return std::mem::take(q);
    }
    let mut ready = Vec::new();
    let mut keep = Vec::new();
    for item in q.drain(..) {
        if item.entity_id == active_grab_entity_id {
            keep.push(item);
        } else {
            ready.push(item);
        }
    }
    *q = keep;
    ready
}

pub(super) fn resolve_local_acked_intent_seq(
    acked_intent_seq: &[u64],
    cached_room_ack: u64,
    local_holder: Option<u32>,
) -> Option<u64> {
    let holder = local_holder?;
    let slot = alchemy_protocol::entity_holder_slot(holder)?;
    if acked_intent_seq.is_empty() {
        (cached_room_ack != ACKED_INTENT_SEQ_UNSET).then_some(cached_room_ack)
    } else {
        acked_intent_seq.get(usize::from(slot)).copied()
    }
}

pub(super) fn reconcile_held_step(
    owned: &mut crate::sync::owned_prediction::OwnedPrediction,
    authority: &std::collections::HashMap<u32, crate::sync::epoch_mirror::KinematicPose>,
    entity_holders: &std::collections::HashMap<u32, u32>,
    local_holder: Option<u32>,
    frame_tick: Option<u64>,
    acked_intent_seq: Option<u64>,
) -> PendingLocalReconcileAction {
    let Some(id) = owned.held_entity else {
        return PendingLocalReconcileAction::None;
    };
    let Some(p) = authority.get(&id).copied() else {
        owned.force_reject();
        return PendingLocalReconcileAction::Clear(id);
    };
    let auth = crate::sync::owned_prediction::PredictionPose::xyz_quat(
        p.x, p.y, p.z, p.qx, p.qy, p.qz, p.qw,
    );
    let wire_holder = entity_holders.get(&id).copied();
    match owned.reconcile_held_with_holder_and_ack(
        auth,
        wire_holder,
        local_holder,
        frame_tick,
        acked_intent_seq,
    ) {
        Some((_, crate::sync::owned_prediction::ReconcileMode::Snap)) => {
            PendingLocalReconcileAction::Clear(id)
        }
        Some((pose, _)) => PendingLocalReconcileAction::Push(id, pose),
        None => PendingLocalReconcileAction::None,
    }
}

pub(super) fn apply_pending_local_reconcile_action(
    pending_local: &crate::sync::pending_local_ops::PendingLocalGate,
    action: PendingLocalReconcileAction,
) {
    match action {
        PendingLocalReconcileAction::None => {}
        PendingLocalReconcileAction::Clear(id) => pending_local.clear(id),
        PendingLocalReconcileAction::Push(id, pose) => pending_local.push_pose(id, pose),
    }
}

/// Hit only when cached anchor id still equals current `local_user_root`.
pub(super) fn eye_cache_hit(
    cached: Option<(u32, EntityPose)>,
    current_id: u32,
) -> Option<EntityPose> {
    match cached {
        Some((id, pose)) if id == current_id => Some(pose),
        _ => None,
    }
}

/// Display TRS from frozen GPU row + wire color channels (x0091 / x0092 eye).
pub(super) fn entity_pose_from_gpu_row(
    out: &crate::sync::epoch_view::GpuEpochRow,
    wire: EntityPose,
) -> EntityPose {
    EntityPose {
        x: out.pos[0],
        y: out.pos[1],
        z: out.pos[2],
        qx: out.rot[0],
        qy: out.rot[1],
        qz: out.rot[2],
        qw: out.rot[3],
        sx: out.scale[0],
        sy: out.scale[1],
        sz: out.scale[2],
        r: wire.r,
        g: wire.g,
        b: wire.b,
        a: wire.a,
    }
}

/// Align `size` up to `alignment` (power of two, minimum 1).
#[inline]
pub(crate) fn align_uniform_stride(raw_size: usize, min_alignment: usize) -> u32 {
    let align = min_alignment.max(1);
    let rem = raw_size % align;
    let aligned = if rem == 0 {
        raw_size
    } else {
        raw_size + (align - rem)
    };
    aligned as u32
}

/// Pure CPU staging buffer for dynamic-offset [`Uniforms`] packing (testable without GPU; S23).
pub(crate) struct DrawUniformStaging {
    staging: Vec<u8>,
    stride: u32,
    slot_count: usize,
    max_slots: usize,
}

impl DrawUniformStaging {
    #[cfg(test)]
    pub(crate) fn new(min_alignment: usize, initial_capacity: usize) -> Self {
        Self::with_max_slots(min_alignment, initial_capacity, MAX_DRAW_UNIFORM_CAPACITY)
    }

    pub(crate) fn with_max_slots(
        min_alignment: usize,
        initial_capacity: usize,
        max_slots: usize,
    ) -> Self {
        let stride = align_uniform_stride(std::mem::size_of::<Uniforms>(), min_alignment);
        let max_slots = max_slots.clamp(1, MAX_DRAW_UNIFORM_CAPACITY);
        let init = initial_capacity.min(max_slots);
        Self {
            staging: Vec::with_capacity(init.saturating_mul(stride as usize)),
            stride,
            slot_count: 0,
            max_slots,
        }
    }

    #[inline]
    pub(crate) fn begin_pass(&mut self) {
        self.staging.clear();
        self.slot_count = 0;
    }

    /// Append one [`Uniforms`] block and return its dynamic byte offset, or `None` if capped.
    #[inline]
    pub(crate) fn push(&mut self, uniforms: &Uniforms) -> Option<u32> {
        if self.slot_count >= self.max_slots {
            return None;
        }
        let slot_idx = self.slot_count;
        let offset = (slot_idx as u32).checked_mul(self.stride)?;
        let bytes = bytemuck::bytes_of(uniforms);
        self.staging.extend_from_slice(bytes);
        let pad = (self.stride as usize).saturating_sub(bytes.len());
        if pad > 0 {
            self.staging.resize(self.staging.len() + pad, 0);
        }
        self.slot_count += 1;
        Some(offset)
    }

    #[inline]
    pub(crate) fn slot_count(&self) -> usize {
        self.slot_count
    }

    #[inline]
    pub(crate) fn stride(&self) -> u32 {
        self.stride
    }

    #[inline]
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.staging
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn byte_capacity(&self) -> usize {
        self.staging.capacity()
    }
}

/// Single dynamic-offset uniform buffer + bind group shared across all draws in a pass (S23).
struct DrawUniformPool {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    staging: DrawUniformStaging,
    capacity: usize,
}

impl DrawUniformPool {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
        initial_capacity: usize,
    ) -> Self {
        let limits = device.limits();
        let min_align = limits.min_uniform_buffer_offset_alignment.max(256) as usize;
        let stride = align_uniform_stride(std::mem::size_of::<Uniforms>(), min_align);
        let max_by_device = (limits.max_buffer_size / u64::from(stride))
            .min(MAX_DRAW_UNIFORM_CAPACITY as u64) as usize;
        let max_slots = max_by_device.max(1);
        let cap = initial_capacity.clamp(1, max_slots);
        let staging = DrawUniformStaging::with_max_slots(min_align, cap, max_slots);
        let buffer = Self::create_buffer(device, cap, staging.stride());
        let bind_group =
            make_draw_bind_group(device, layout, &buffer, epoch_out, "draw-uniforms-pool-bg");
        Self {
            buffer,
            bind_group,
            staging,
            capacity: cap,
        }
    }

    fn create_buffer(device: &wgpu::Device, capacity: usize, stride: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw-uniforms-pool"),
            size: (capacity as u64) * u64::from(stride),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn rebuild_bind_group(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        self.bind_group = make_draw_bind_group(
            device,
            layout,
            &self.buffer,
            epoch_out,
            "draw-uniforms-pool-bg",
        );
    }

    #[inline]
    fn begin_pass(&mut self) {
        self.staging.begin_pass();
    }

    #[inline]
    fn push(&mut self, uniforms: &Uniforms) -> Option<u32> {
        self.staging.push(uniforms)
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        let needed = self.staging.slot_count();
        if needed == 0 {
            return;
        }
        if needed > self.capacity {
            let new_cap = needed.next_power_of_two().min(self.staging.max_slots);
            self.buffer = Self::create_buffer(device, new_cap, self.staging.stride());
            self.capacity = new_cap;
            self.rebuild_bind_group(device, layout, epoch_out);
        }
        queue.write_buffer(&self.buffer, 0, self.staging.bytes());
    }
}

struct PreparedMeshDraw {
    pose_idx: usize,
    uniform_offset: u32,
    entity_is_toon: bool,
    mat_offset: u32,
    use_proxy_box: bool,
    presence_mode: f32,
}

#[derive(Default)]
struct DrawFrameCache {
    mesh_poses: Vec<(u32, String, EntityPose)>,
    static_mesh_poses: Vec<(u32, Arc<str>, EntityPose)>,
    box_poses: Vec<(u32, EntityPose, ProceduralDrawShape)>,
    remote_poses: Vec<(u32, EntityPose)>,
    mesh_draws: Vec<PreparedMeshDraw>,
    static_mesh_draws: Vec<PreparedMeshDraw>,
    pbs_box_draws: Vec<(u32, u32, f32, PrimitiveMeshSlot)>,
    toon_box_draws: Vec<(u32, u32, f32, PrimitiveMeshSlot)>,
    remote_draws: Vec<u32>,
}

fn make_draw_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    epoch_out: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: epoch_out.as_entire_binding(),
            },
        ],
    })
}

/// Axis-aligned unit cube centered at origin (half-extent 0.5 → scale by 2*half).
pub(super) fn unit_cube_mesh() -> (Vec<MeshVertex>, Vec<u32>) {
    let cube = crate::mesh::unit_cube_cpu_mesh();
    let vertices = cube
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: cube.normals[i],
            tangent: cube.tangents[i],
            uv0: cube.uv0[i],
        })
        .collect();
    (vertices, cube.indices)
}

/// UV sphere centered at origin (radius 0.5 → scale uniformly by `2 * radius`; s-772).
pub(super) fn unit_sphere_mesh(segments: u32) -> (Vec<MeshVertex>, Vec<u32>) {
    let sphere = crate::mesh::unit_sphere_cpu_mesh(segments);
    let vertices = sphere
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: sphere.normals[i],
            tangent: sphere.tangents[i],
            uv0: sphere.uv0[i],
        })
        .collect();
    (vertices, sphere.indices)
}

pub fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub async fn create_wgpu_for_window(
    window: Arc<Window>,
) -> Result<(
    wgpu::Instance,
    wgpu::Surface<'static>,
    wgpu::Adapter,
    wgpu::Device,
    wgpu::Queue,
    wgpu::SurfaceConfiguration,
    wgpu::TextureFormat,
)> {
    let size = window.inner_size();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12 | wgpu::Backends::METAL,
        ..Default::default()
    });
    let surface = instance.create_surface(window.clone())?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        })
        .await
        .context("no wgpu adapter")?;
    let (device, queue) = adapter
        .request_device(
            &wgpu::DeviceDescriptor {
                label: Some("alchemy-client"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
            },
            None,
        )
        .await
        .context("request_device")?;

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(caps.formats[0]);

    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);
    Ok((instance, surface, adapter, device, queue, config, format))
}
