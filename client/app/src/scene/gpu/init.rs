//! `SceneGpu` state container and wgpu PBS/Epoch/Material pipeline initialization.
//!
//! Guarantees: creates PBS render pipeline, material/epoch bind group layouts, default 1×1
//! fallback textures, primitive buffers, and dynamic uniform pool for a given `surface_format`.
//! Non-guarantees: per-frame draw encoding (`draw_pass`) or Toon pipeline details (`toon_pipeline`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;

use crate::mesh::CpuMesh;
use crate::scene::{
    create_srgb_texture_bind_group, GpuWorldMesh, MeshVertex, SharedState, Uniforms,
    INITIAL_DRAW_UNIFORM_CAPACITY,
};

use super::draw_prepare::MeshLodCache;
use super::dual_ast_pipeline::{create_dual_ast_pipeline_layout, DualAstGpuBinding};
use super::mirror::MirrorGpu;
use super::primitives::{
    create_box_buffers, create_cone_meshes, create_quad_buffers, create_sphere_meshes,
    GpuPrimitiveMesh,
};
use super::skinned::{
    create_skinned_pipelines, GpuSkinnedMesh, SkinnedPalettePool, SkinnedPipelines,
};
use super::skinned_sync::SkinnedAvatarInstance;
use super::toon_bind_group_cache::ToonBindGroupCache;
use super::toon_pipeline::{create_toon_pipelines, TOON_PIPELINE_VARIANT_COUNT};
use super::uniform_pool::{DrawFrameCache, DrawUniformPool};

pub struct SceneGpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub pipeline: wgpu::RenderPipeline,
    /// Surface / swapchain format used when this SceneGpu's pipelines were built.
    pub surface_format: wgpu::TextureFormat,
    /// blake3 → GPU mesh cache (multi-GLB; #354).
    pub(super) world_meshes: HashMap<String, GpuWorldMesh>,
    /// Per-entity distance LOD hysteresis state with pass-generation pruning (S16 / S23).
    pub(super) mesh_lod_state: MeshLodCache,
    /// MainHub / Leave: skip world GLB draw.
    pub(super) empty_shell: bool,
    /// Pre-uploaded unit XZ quad (`[-0.5, +0.5]`, `y = 0`, normal `+Y`) for `QuadMesh` (s-812).
    pub(super) quad_vertex_buffer: wgpu::Buffer,
    pub(super) quad_index_buffer: wgpu::Buffer,
    pub(super) quad_index_count: u32,
    pub(super) box_vertex_buffer: wgpu::Buffer,
    pub(super) box_index_buffer: wgpu::Buffer,
    pub(super) box_index_count: u32,
    /// Pre-uploaded unit UV spheres (`radius = 0.5`) indexed by `SPHERE_MESH_SEGMENT_COUNTS` preset (s-772).
    pub(super) sphere_meshes:
        [GpuPrimitiveMesh; alchemy_shared_sim::SPHERE_MESH_SEGMENT_COUNTS.len()],
    /// Pre-uploaded unit cones (`radius = 0.5`, `height = 1.0`) indexed by `CONE_MESH_SIDES_COUNTS` preset (s-926).
    pub(super) cone_meshes: [GpuPrimitiveMesh; alchemy_shared_sim::CONE_MESH_SIDES_COUNTS.len()],
    /// Dynamic-offset uniform slot pool shared by floor, meshes, boxes, and remotes (S23).
    pub(super) draw_uniforms: DrawUniformPool,
    /// Reusable per-frame pose & draw-list cache populated once per frame in `sync_epoch_gpu` (S23).
    pub(super) draw_cache: DrawFrameCache,
    pub(super) shared: Arc<SharedState>,
    pub(super) last_pose_log: Instant,
    /// Prev/Curr/Out storage + params for appearance-only interpolate (x0090/x0091).
    pub(super) epoch_buffers: crate::sync::epoch_view::EpochGpuBuffers,
    pub(super) epoch_interp_pipeline: wgpu::ComputePipeline,
    pub(super) epoch_interp_bg: wgpu::BindGroup,
    /// Render bind layout (uniform + epoch_out storage).
    pub(super) draw_bgl: wgpu::BindGroupLayout,
    /// Material bind layout (@group(1): baseColor texture + sampler; R0-2).
    pub(super) material_bgl: wgpu::BindGroupLayout,
    /// Shared linear sampler for world baseColor textures (R0-2).
    pub(super) base_color_sampler: wgpu::Sampler,
    /// 1×1 white sRGB fallback bind group for untextured meshes / floor / boxes (R0-2).
    pub(super) default_white_bg: wgpu::BindGroup,
    /// Per-entity dynamic-offset PBS & Toon material uniform table (S18).
    pub(super) material_table: crate::material::MaterialTableGpu,
    /// Standard Toon (lilToon core) static `(RenderMode, CullMode)` pipeline table & Outline
    /// pipelines (R1-3 / s-1044 / s-1046). Shares `@group(0)` and `@group(2)` with PBS `pipeline`.
    pub(super) toon_pipelines: [wgpu::RenderPipeline; TOON_PIPELINE_VARIANT_COUNT],
    pub(super) toon_outline_pipeline: wgpu::RenderPipeline,
    pub(super) toon_outline_transparent_pipeline: wgpu::RenderPipeline,
    pub(super) toon_material_bgl: wgpu::BindGroupLayout,
    /// Default Toon bind group (1x1 white / flat-normal defaults + dynamic Toon uniform buffer).
    pub(super) toon_default_bg: wgpu::BindGroup,
    /// `(blake3, color_space)`-keyed GPU texture cache with 1×1 fallbacks (s-1042 / s-1044 / s-1102).
    pub(super) texture_cache: crate::material::GpuTextureCache,
    /// Last applied [`SharedState::pending_textures`] clear epoch on this surface (s-1102).
    pub(super) last_texture_clear_epoch: u64,
    /// Last applied [`SharedState::pending_textures`] upload sequence on this surface (s-1102).
    pub(super) last_texture_upload_seq: u64,
    /// Cached `@group(1)` Toon bind groups keyed by resident slots & GLB baseColor ID (s-1044).
    pub(super) toon_bg_cache: ToonBindGroupCache,
    /// Shared `@group(1)` bind group layout for Dual-AST generated shaders (s-1049).
    pub(super) dual_ast_material_bgl: wgpu::BindGroupLayout,
    /// Background-thread async PSO cache keyed by emitted WGSL BLAKE3 hash (E1-2 · s-1049).
    pub(super) dual_ast_pso_cache: crate::material::DualAstPsoCache,
    /// Resident `@group(1)` uniform buffers & texture bind groups keyed by `ShaderRoot` `ComponentId`.
    pub(super) dual_ast_bindings: HashMap<u64, DualAstGpuBinding>,
    /// Monotonic ID generator for uploaded GLB `baseColorTexture` views (s-1044).
    pub(super) next_glb_tex_id: u64,
    /// Unified `@group(2)` FrameLights GPU buffers & bind group (R1-1).
    pub(super) frame_lights_gpu: crate::lighting::FrameLightsGpu,
    /// Last packed punctual count (s-1215 headless GPU tests).
    #[cfg(all(test, feature = "headless-gpu-tests"))]
    pub(super) last_packed_punctual_count: usize,
    /// Last packed directional color/intensity (s-1215 headless GPU tests).
    #[cfg(all(test, feature = "headless-gpu-tests"))]
    pub(super) last_packed_dir_color: [f32; 4],
    /// `entity_id` → index in last `epoch_out` pack (full active; x0091).
    pub(super) epoch_entity_pack: HashMap<u32, u32>,
    /// Reusable per-frame buffer for active SoftLease co-editing presence outlines (S10 / S23).
    pub(super) coedit_presence_buf: HashMap<u32, crate::sync::soft_lease_hint::CoeditPresenceKind>,
    /// Client-local secondary-bone XPBD pool for local and remote Presence avatars (s-1111).
    pub(super) avatar_rig_pool: crate::scene::avatar_rig::AvatarRigPool,
    /// Client-local 55-bone Humanoid IK pool for local and remote Presence avatars (s-1151).
    pub(super) avatar_ik_pool: crate::scene::avatar_rig::AvatarIkPool,
    /// Client-local lip-sync, auto-blink, and Expression / MA toggle pool (s-1152).
    pub(super) avatar_expression_pool: crate::scene::avatar_expression::AvatarExpressionPool,
    /// Monotonic timestamp of the previous local avatar rig XPBD step (s-1111).
    pub(super) last_avatar_rig_step: Option<Instant>,
    /// Elapsed seconds of the latest `step_avatar_rigs` tick, reused by `sync_skinned_avatars` (s-1152).
    pub(super) last_avatar_rig_dt: f32,
    /// Last observed [`SharedState::avatar_rig_clear_epoch`] on this surface (s-1111).
    pub(super) last_avatar_rig_clear_epoch: u64,
    /// Pre-built GPU skinned pipelines (PBS + 9 lilToon variants + Outline · s-1150).
    pub(super) skinned_pipelines: SkinnedPipelines,
    /// Bounded GPU bone palette + dynamic `SkinParamsUniform` staging pool (s-1150).
    pub(super) skinned_palette_pool: SkinnedPalettePool,
    /// Reusable CPU scratch buffers for zero-allocation bone palette evaluation (s-1150).
    pub(super) skinned_palette_scratch: crate::scene::avatar_rig::SkinningPaletteScratch,
    /// Resident GPU skinned meshes keyed by asset identifier (s-1150).
    pub(super) skinned_meshes: HashMap<Arc<str>, GpuSkinnedMesh>,
    /// Active skinned avatar instances keyed by entity ID (s-1150).
    pub(super) skinned_avatars: HashMap<u32, SkinnedAvatarInstance>,
    /// True when the local user's camera is in first-person mode (enables head mask · s-1150).
    pub(super) local_avatar_first_person: bool,
    /// Last synced `(scene.mutation_rev(), skinned_meshes_epoch, local_user_root)` key (s-1154).
    pub(super) last_avatar_sync_key: (u64, u64, u32),
    /// Phase-1 planar mirror offscreen RTT, surface pipeline, and isolated uniform pool.
    pub(super) mirror: MirrorGpu,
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
            source: wgpu::ShaderSource::Wgsl(include_str!("../../shader.wgsl").into()),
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

        let texture_cache = crate::material::GpuTextureCache::new(&device, &queue);
        let dual_ast_material_bgl = crate::material::create_dual_ast_material_bgl(&device);
        let dual_ast_pipeline_layout = create_dual_ast_pipeline_layout(
            &device,
            &bind_group_layout,
            &dual_ast_material_bgl,
            &frame_lights_gpu.bgl,
        );
        let dual_ast_pso_cache = crate::material::DualAstPsoCache::new_wgpu(
            device.clone(),
            dual_ast_pipeline_layout,
            surface_format,
        );
        let toon = create_toon_pipelines(
            &device,
            surface_format,
            &bind_group_layout,
            &frame_lights_gpu.bgl,
            &base_color_sampler,
            &material_table.toon_buffer,
            &texture_cache,
        );
        let skinned_pipelines = create_skinned_pipelines(
            &device,
            surface_format,
            &bind_group_layout,
            &material_bgl,
            &toon.toon_material_bgl,
            &frame_lights_gpu.bgl,
        );
        let skinned_palette_pool = SkinnedPalettePool::new(&device);
        let skinned_palette_scratch =
            crate::scene::avatar_rig::SkinningPaletteScratch::with_capacity(
                alchemy_client_core::avatar_import::MAX_AVATAR_JOINTS,
                alchemy_client_core::avatar_import::MAX_AVATAR_JOINTS,
            );

        // Boot / Leave empty shell: no world GLB until Manifest remount upserts (#354).
        let empty_shell = mesh.indices.is_empty();
        let mut world_meshes = HashMap::new();
        let mut next_glb_tex_id = 1u64;
        if !empty_shell {
            // Non-empty boot mesh (tests / rare): treat as anonymous key so draw can fall back.
            let gpu_mesh = crate::scene::upload_gpu_world_mesh(
                &device,
                &queue,
                &material_bgl,
                &base_color_sampler,
                &material_table.pbs_buffer,
                mesh,
                &mut next_glb_tex_id,
            );
            world_meshes.insert(String::new(), gpu_mesh);
        }

        let (quad_vertex_buffer, quad_index_buffer, quad_index_count) =
            create_quad_buffers(&device);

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

        let (box_vertex_buffer, box_index_buffer, box_index_count) = create_box_buffers(&device);
        let sphere_meshes = create_sphere_meshes(&device);
        let cone_meshes = create_cone_meshes(&device);

        let draw_uniforms = DrawUniformPool::new(
            &device,
            &bind_group_layout,
            &epoch_buffers.out,
            INITIAL_DRAW_UNIFORM_CAPACITY,
        );
        let mirror = MirrorGpu::new(
            &device,
            surface_format,
            &bind_group_layout,
            &epoch_buffers.out,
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
            quad_index_count,
            box_vertex_buffer,
            box_index_buffer,
            box_index_count,
            sphere_meshes,
            cone_meshes,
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
            toon_pipelines: toon.toon_pipelines,
            toon_outline_pipeline: toon.toon_outline_pipeline,
            toon_outline_transparent_pipeline: toon.toon_outline_transparent_pipeline,
            toon_material_bgl: toon.toon_material_bgl,
            toon_default_bg: toon.toon_default_bg,
            texture_cache,
            last_texture_clear_epoch: 0,
            last_texture_upload_seq: 0,
            toon_bg_cache: ToonBindGroupCache::new(),
            dual_ast_material_bgl,
            dual_ast_pso_cache,
            dual_ast_bindings: HashMap::new(),
            next_glb_tex_id,
            frame_lights_gpu,
            #[cfg(all(test, feature = "headless-gpu-tests"))]
            last_packed_punctual_count: 0,
            #[cfg(all(test, feature = "headless-gpu-tests"))]
            last_packed_dir_color: [0.0; 4],
            epoch_entity_pack: HashMap::new(),
            coedit_presence_buf: HashMap::new(),
            avatar_rig_pool: crate::scene::avatar_rig::AvatarRigPool::new(),
            avatar_ik_pool: crate::scene::avatar_rig::AvatarIkPool::new(),
            avatar_expression_pool: crate::scene::avatar_expression::AvatarExpressionPool::new(),
            last_avatar_rig_step: None,
            last_avatar_rig_dt: 1.0 / 60.0,
            last_avatar_rig_clear_epoch: 0,
            skinned_pipelines,
            skinned_palette_pool,
            skinned_palette_scratch,
            skinned_meshes: HashMap::new(),
            skinned_avatars: HashMap::new(),
            local_avatar_first_person: true,
            last_avatar_sync_key: (u64::MAX, u64::MAX, crate::scene::LOCAL_USER_ROOT_UNSET),
            mirror,
        })
    }
}

#[cfg(all(test, feature = "headless-gpu-tests"))]
impl SceneGpu {
    /// Material table CPU snapshot after the last frame-start sync (s-1215 tests).
    pub(crate) fn test_material_cpu(&self) -> &crate::material::MaterialTableCpu {
        &self.material_table.cpu
    }

    /// Punctual light count packed on the last material/light sync (s-1215 tests).
    pub(crate) fn test_last_packed_punctual_count(&self) -> usize {
        self.last_packed_punctual_count
    }

    /// Directional light color/intensity packed on the last material/light sync (s-1215 tests).
    pub(crate) fn test_last_packed_dir_color(&self) -> [f32; 4] {
        self.last_packed_dir_color
    }
}
