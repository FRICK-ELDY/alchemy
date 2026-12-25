//! Headless `wgpu` rendering regression tests for GPU Linear Blend Skinning, BlendShape
//! morph deformation, First-Person head mask, and all 9 lilToon skinned variants + Outline
//! (s-1150).

#![forbid(unsafe_code)]

use alchemy_client_core::avatar_import::{
    AvatarImportDiagnostics, AvatarImportSourceKind, AvatarStructureClassification, HumanoidBone,
    HumanoidBoneMap, NonAvatarReason,
};
use alchemy_shared_sim::{LilToonCullMode, LilToonRenderMode};
use glam::{Mat4, Vec3};

use crate::material::{
    GpuTextureCache, MaterialPbsUniform, MaterialToonUniform, ToonPipelineVariant,
    TOON_RENDER_MODE_CUTOUT, TOON_RENDER_MODE_OPAQUE, TOON_RENDER_MODE_TRANSPARENT,
};
use crate::mesh::{
    unit_cube_cpu_mesh, BlendShapeDelta, BlendShapeTarget, CpuSkinnedMesh, Skeleton, SkeletonNode,
    SkinJoint,
};
use crate::scene::skinned::{
    create_skinned_pipelines, pack_active_morph_weights, upload_gpu_skinned_mesh, GpuSkinnedMesh,
    SkinParamsUniform, SkinnedPalettePool, SkinnedPipelines, SKIN_FLAG_APPLY_HEAD_MASK,
    SKIN_FLAG_APPLY_MORPHS,
};
use crate::scene::{create_toon_pipelines, toon_pipeline_variant_index, ToonPipelines};

use super::harness::{
    HeadlessGpu, ImageRgba8, WorldPassFixture, DEFAULT_HEIGHT, DEFAULT_WIDTH, OFFSCREEN_FORMAT,
};

struct SkinnedHarness {
    gpu: HeadlessGpu,
    world: WorldPassFixture,
    material_bgl: wgpu::BindGroupLayout,
    pbs_default_bg: wgpu::BindGroup,
    pbs_uniform_buf: wgpu::Buffer,
    toon_uniform_buf: wgpu::Buffer,
    toon_pipelines: ToonPipelines,
    skinned_pipelines: SkinnedPipelines,
    palette_pool: SkinnedPalettePool,
    next_tex_id: u64,
}

impl SkinnedHarness {
    fn new() -> Result<Self, String> {
        let gpu = HeadlessGpu::new()?;
        let world = WorldPassFixture::new(&gpu);
        let texture_cache = GpuTextureCache::new(&gpu.device, &gpu.queue);

        let align = gpu
            .device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(256) as u64;
        let pbs_uniform_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless-skinned-pbs-uniform"),
            size: (std::mem::size_of::<MaterialPbsUniform>() as u64).max(align),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(
            &pbs_uniform_buf,
            0,
            bytemuck::bytes_of(&MaterialPbsUniform::default()),
        );
        let toon_uniform_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless-skinned-toon-uniform"),
            size: (std::mem::size_of::<MaterialToonUniform>() as u64).max(align),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let material_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("headless-skinned-pbs-bgl"),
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
                                MaterialPbsUniform,
                            >(
                            )
                                as u64),
                        },
                        count: None,
                    },
                ],
            });

        let white_view = texture_cache.default_view(crate::material::DefaultTextureKind::WhiteSrgb);
        let pbs_default_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("headless-skinned-pbs-bg"),
            layout: &material_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&world.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &pbs_uniform_buf,
                        offset: 0,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<MaterialPbsUniform>() as u64
                        ),
                    }),
                },
            ],
        });

        let toon_pipelines = gpu.with_validation_scope("create_toon_pipelines", || {
            create_toon_pipelines(
                &gpu.device,
                OFFSCREEN_FORMAT,
                &world.draw_bgl,
                &world.frame_lights.bgl,
                &world.sampler,
                &toon_uniform_buf,
                &texture_cache,
            )
        })?;

        let skinned_pipelines = gpu.with_validation_scope("create_skinned_pipelines", || {
            create_skinned_pipelines(
                &gpu.device,
                OFFSCREEN_FORMAT,
                &world.draw_bgl,
                &material_bgl,
                &toon_pipelines.toon_material_bgl,
                &world.frame_lights.bgl,
            )
        })?;
        Ok(Self {
            palette_pool: SkinnedPalettePool::new(&gpu.device),
            gpu,
            world,
            material_bgl,
            pbs_default_bg,
            pbs_uniform_buf,
            toon_uniform_buf,
            toon_pipelines,
            skinned_pipelines,
            next_tex_id: 1,
        })
    }

    fn upload_mesh(&mut self, cpu: &CpuSkinnedMesh) -> Result<GpuSkinnedMesh, String> {
        let mut next_id = self.next_tex_id;
        let res = self
            .gpu
            .with_validation_scope("upload_gpu_skinned_mesh", || {
                upload_gpu_skinned_mesh(
                    &self.gpu.device,
                    &self.gpu.queue,
                    &self.skinned_pipelines.skinning_bgl,
                    &self.palette_pool,
                    &self.material_bgl,
                    &self.world.sampler,
                    &self.pbs_uniform_buf,
                    cpu,
                    &mut next_id,
                )
            })?;
        self.next_tex_id = next_id;
        res.map_err(|e| format!("upload_gpu_skinned_mesh failed: {e}"))
    }

    fn render_pass_common(
        &mut self,
        label: &str,
        encode_draws: impl FnOnce(&mut wgpu::RenderPass<'_>, &Self),
    ) -> Result<ImageRgba8, String> {
        self.palette_pool.upload_if_dirty(&self.gpu.queue);
        let target = self.gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
        self.world
            .write_front_camera(&self.gpu.queue, Mat4::IDENTITY);
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            encode_draws(&mut pass, self);
        }
        self.gpu.submit_and_readback_rgba8(encoder, &target)
    }

    fn write_slot_params(
        &mut self,
        slot: crate::scene::skinned::SkinnedPaletteSlot,
        mesh: &GpuSkinnedMesh,
        flags: u32,
        morph_weights: [[f32; 4]; 16],
    ) {
        let params = SkinParamsUniform {
            skin_info: [slot.joint_base, mesh.joint_count, mesh.vertex_count, flags],
            head_joint_mask: mesh.head_joint_mask,
            morph_weights,
        };
        self.palette_pool.cpu.write_params(slot, &params);
    }

    fn render_pbs(
        &mut self,
        mesh: &GpuSkinnedMesh,
        params_offset: u32,
    ) -> Result<ImageRgba8, String> {
        self.render_pass_common("headless-skinned-pbs", |pass, this| {
            pass.set_pipeline(&this.skinned_pipelines.pbs_pipeline);
            pass.set_bind_group(0, &this.world.draw_bg, &[0]);
            pass.set_bind_group(1, &this.pbs_default_bg, &[0]);
            pass.set_bind_group(2, &this.world.frame_lights.bind_group, &[]);
            pass.set_bind_group(3, &mesh.skinning_bg, &[params_offset]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
        })
    }

    fn render_toon(
        &mut self,
        mesh: &GpuSkinnedMesh,
        params_offset: u32,
        variant: ToonPipelineVariant,
        draw_outline: bool,
        material: &MaterialToonUniform,
    ) -> Result<ImageRgba8, String> {
        let sanitized = material.sanitized();
        self.gpu
            .queue
            .write_buffer(&self.toon_uniform_buf, 0, bytemuck::bytes_of(&sanitized));
        self.render_pass_common("headless-skinned-toon", |pass, this| {
            let idx = toon_pipeline_variant_index(variant);
            let is_transparent = variant.render_mode == LilToonRenderMode::Transparent;
            pass.set_bind_group(0, &this.world.draw_bg, &[0]);
            pass.set_bind_group(1, &this.toon_pipelines.toon_default_bg, &[0]);
            pass.set_bind_group(2, &this.world.frame_lights.bind_group, &[]);
            pass.set_bind_group(3, &mesh.skinning_bg, &[params_offset]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

            if is_transparent && draw_outline {
                pass.set_pipeline(&this.skinned_pipelines.toon_outline_transparent_pipeline);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
            pass.set_pipeline(&this.skinned_pipelines.toon_pipelines[idx]);
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            if !is_transparent && draw_outline {
                pass.set_pipeline(&this.skinned_pipelines.toon_outline_pipeline);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
        })
    }
}

fn make_skinned_cube(bind_to_head_joint: bool) -> CpuSkinnedMesh {
    let cube = unit_cube_cpu_mesh();
    let v_count = cube.positions.len();
    let joint_idx: u16 = if bind_to_head_joint { 1 } else { 0 };
    let joints = vec![[joint_idx, 0, 0, 0]; v_count];
    let weights = vec![[1.0, 0.0, 0.0, 0.0]; v_count];

    let deltas: Vec<BlendShapeDelta> = (0..v_count)
        .map(|i| BlendShapeDelta {
            vertex_index: i as u32,
            position_delta: [0.45, 0.0, 0.0],
            normal_delta: [0.0; 3],
        })
        .collect();
    let blend_shapes = vec![BlendShapeTarget {
        name: Some("ShiftRight".into()),
        deltas,
    }];
    let mut humanoid = HumanoidBoneMap::new();
    humanoid.insert(HumanoidBone::Hips, 0);
    humanoid.insert(HumanoidBone::Head, 1);
    let node = |idx, name: &str, parent| SkeletonNode {
        node_index: idx,
        name: Some(name.into()),
        parent,
        local_transform: Mat4::IDENTITY,
        rest_world: Mat4::IDENTITY,
    };
    let joint = |node_index| SkinJoint {
        node_index,
        inverse_bind_matrix: Mat4::IDENTITY,
    };
    let skeleton = Skeleton {
        nodes: vec![node(0, "Hips", None), node(1, "Head", Some(0))],
        joints: vec![joint(0), joint(1)],
        humanoid,
        source_kind: AvatarImportSourceKind::Vrm10,
        max_depth: 1,
    };

    CpuSkinnedMesh {
        positions: cube.positions,
        normals: cube.normals,
        tangents: cube.tangents,
        uv0: cube.uv0,
        joints,
        weights,
        indices: cube.indices,
        base_color: None,
        submeshes: Vec::new(),
        blend_shapes,
        skeleton,
        materials: Vec::new(),
        spring_bones: Vec::new(),
        alchemy_expressions: Vec::new(),
        classification: AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: true,
            missing_required_bones: Vec::new(),
            reason: NonAvatarReason::MissingRequiredHumanoidBones,
        },
        diagnostics: AvatarImportDiagnostics::default(),
        radius: 0.9,
    }
}

#[test]
fn skinned_pbs_bone_transform_and_blendshape_deform_render() -> Result<(), String> {
    let mut harness = SkinnedHarness::new()?;
    let cpu = make_skinned_cube(false);
    let gpu_mesh = harness.upload_mesh(&cpu)?;
    let slot = harness.palette_pool.cpu.acquire_slot(1).ok_or("slot")?;

    // 1) Rest pose (identity bone, morph weight 0).
    let (w0, _) = pack_active_morph_weights(&[0.0]);
    harness.write_slot_params(slot, &gpu_mesh, 0, w0);
    let rest_img = harness.render_pbs(&gpu_mesh, slot.params_offset)?;
    assert!(rest_img.non_black_count() > 400);

    // 2) Bone 0 translated right by +0.5m must shift the rendered silhouette.
    let shifted = Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)).to_cols_array();
    harness.palette_pool.cpu.palette_slice_mut(slot)[0] = shifted;
    let bone_moved_img = harness.render_pbs(&gpu_mesh, slot.params_offset)?;
    assert!(
        rest_img.diff_pixels(&bone_moved_img, 12) > 200,
        "bone palette translation must visibly deform rendered mesh"
    );

    // 3) Reset bone to identity and enable BlendShape target 0 (weight = 1.0).
    harness.palette_pool.cpu.palette_slice_mut(slot)[0] = Mat4::IDENTITY.to_cols_array();
    let (w1, _) = pack_active_morph_weights(&[1.0]);
    harness.write_slot_params(slot, &gpu_mesh, SKIN_FLAG_APPLY_MORPHS, w1);
    let morphed_img = harness.render_pbs(&gpu_mesh, slot.params_offset)?;
    assert!(
        rest_img.diff_pixels(&morphed_img, 12) > 200,
        "BlendShape weight=1.0 must visibly deform rendered mesh"
    );
    Ok(())
}

#[test]
fn skinned_toon_all_nine_variants_and_outline_render() -> Result<(), String> {
    let mut harness = SkinnedHarness::new()?;
    let cpu = make_skinned_cube(false);
    let gpu_mesh = harness.upload_mesh(&cpu)?;
    let slot = harness.palette_pool.cpu.acquire_slot(2).ok_or("slot")?;
    harness.write_slot_params(slot, &gpu_mesh, 0, [[0.0; 4]; 16]);

    for render_mode in [
        LilToonRenderMode::Opaque,
        LilToonRenderMode::Cutout,
        LilToonRenderMode::Transparent,
    ] {
        let mode_f = match render_mode {
            LilToonRenderMode::Opaque => TOON_RENDER_MODE_OPAQUE,
            LilToonRenderMode::Cutout => TOON_RENDER_MODE_CUTOUT,
            LilToonRenderMode::Transparent => TOON_RENDER_MODE_TRANSPARENT,
        };
        let mut mat = MaterialToonUniform {
            base_color_factor: [0.85, 0.25, 0.35, 1.0],
            outline_color: [0.1, 0.9, 0.2, 0.08],
            ..Default::default()
        };
        mat.alpha_outline_params[1] = mode_f;

        for cull_mode in [
            LilToonCullMode::Back,
            LilToonCullMode::Front,
            LilToonCullMode::Off,
        ] {
            let variant = ToonPipelineVariant {
                render_mode,
                cull_mode,
            };
            let img = harness.render_toon(&gpu_mesh, slot.params_offset, variant, true, &mat)?;
            assert!(
                img.non_black_count() > 400,
                "skinned Toon variant ({render_mode:?}, {cull_mode:?}) must render visibly"
            );
        }
    }
    Ok(())
}

#[test]
fn skinned_first_person_head_mask_clips_head_in_1p_and_renders_in_3p() -> Result<(), String> {
    let mut harness = SkinnedHarness::new()?;
    let cpu = make_skinned_cube(true); // All vertices bound to Head joint (index 1).
    let gpu_mesh = harness.upload_mesh(&cpu)?;
    let slot = harness.palette_pool.cpu.acquire_slot(3).ok_or("slot")?;

    // Local First-Person: head mask flag ON -> all head vertices clipped out.
    harness.write_slot_params(slot, &gpu_mesh, SKIN_FLAG_APPLY_HEAD_MASK, [[0.0; 4]; 16]);
    let fp_img = harness.render_pbs(&gpu_mesh, slot.params_offset)?;
    assert_eq!(
        fp_img.non_black_count(),
        0,
        "head-bound geometry must be clipped in local first-person view"
    );

    // Third-Person / Mirror / Remote: head mask flag OFF -> full head visible.
    harness.write_slot_params(slot, &gpu_mesh, 0, [[0.0; 4]; 16]);
    let tp_img = harness.render_pbs(&gpu_mesh, slot.params_offset)?;
    assert!(
        tp_img.non_black_count() > 400,
        "head-bound geometry must render visibly in third-person / remote view"
    );

    // Neck-head seam mesh (upper vertices on Head=1, lower on Hips=0): 1P discards head half
    // cleanly without stretching boundary triangles across the screen.
    let mut seam_cpu = make_skinned_cube(false);
    for (i, pos) in seam_cpu.positions.iter().enumerate() {
        if pos[1] > 0.0 {
            seam_cpu.joints[i] = [1, 0, 0, 0];
        }
    }
    let seam_mesh = harness.upload_mesh(&seam_cpu)?;
    harness.write_slot_params(slot, &seam_mesh, SKIN_FLAG_APPLY_HEAD_MASK, [[0.0; 4]; 16]);
    let seam_1p = harness.render_pbs(&seam_mesh, slot.params_offset)?;
    assert!(seam_1p.non_black_count() < tp_img.non_black_count());

    // Release and clear lifecycle leaves zero active slots.
    assert!(harness.palette_pool.release_avatar(3));
    assert_eq!(harness.palette_pool.cpu.active_count(), 0);
    Ok(())
}
