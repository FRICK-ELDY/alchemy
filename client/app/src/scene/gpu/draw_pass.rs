//! Phase-2 world render pass command encoding (`SceneGpu::draw_world`).
//!
//! Guarantees:
//! - Issues all Opaque / Cutout draws (depth write ON) before Transparent Toon draws
//!   (depth write OFF, back-to-front camera-distance sorted, `ALPHA_BLENDING` · s-1046).
//! - Selects pre-built static `(RenderMode, CullMode)` Toon pipeline variants with zero
//!   per-frame pipeline recreation.
//! - Skips Outline draw calls completely when `outline_width <= 0.0` and co-editing presence
//!   is inactive (`draw.draw_outline == false`).
//!
//! Non-guarantees: Epoch / material / light / Dual-AST sync (callers must run
//! [`SceneGpu::sync_frame_start`] once per frame first).

use glam::{Mat4, Vec3};

use super::init::SceneGpu;
use super::primitives::PrimitiveMeshSlot;
use super::toon_pipeline::toon_pipeline_variant_index;
use super::uniform_pool::TransparentDrawGeometry;

impl SceneGpu {
    /// Render the world into `color_view` / `depth_view`.
    ///
    /// # Precondition
    /// - Call [`Self::sync_frame_start`] once per displayed frame before [`Self::draw_world`]
    ///   (Desktop once; XR once before the eye loop) to freeze `draw_cache` / `epoch_buffers`
    ///   and apply material / light / Dual-AST state.
    /// - Call at most once per `queue.submit` (XR stereo submits each eye separately), as
    ///   `draw_uniforms`, `mirror.draw_uniforms`, and `MirrorRtt` are overwritten per call.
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

        self.begin_frame_draw_state();
        let active_mirror_id = self.run_mirror_pass_if_active(encoder, view, proj, camera_pos);
        self.prepare_draw_lists(view_proj, camera_pos, highlight_entity, active_mirror_id);

        // Phase 2: render pass reading the single dynamic-offset uniform bind group.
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

        // --- Pass A: Opaque / Cutout (depth write ON) ---
        if !self.empty_shell {
            for draw in &self.draw_cache.mesh_draws {
                let (_, ref blake3, _) = self.draw_cache.mesh_poses[draw.pose_idx];
                let Some(gpu_mesh) = self.world_meshes.get(blake3.as_str()) else {
                    continue;
                };
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                let toon_bg = if draw.entity_is_toon {
                    draw.toon_bg_key
                        .and_then(|k| self.toon_bg_cache.get(&k))
                        .unwrap_or(&self.toon_default_bg)
                } else {
                    &self.toon_default_bg
                };
                let submesh = draw.submesh_idx.and_then(|si| gpu_mesh.submeshes.get(si));
                let dual_ast_pair = draw.dual_ast.and_then(|(h, cid)| {
                    Some((
                        self.dual_ast_pso_cache.get_ready(&h)?,
                        self.dual_ast_bindings.get(&cid)?,
                    ))
                });
                if let Some((pso, binding)) = dual_ast_pair {
                    pass.set_pipeline(pso);
                    pass.set_bind_group(1, &binding.bind_group, &[]);
                } else {
                    pass.set_pipeline(if draw.entity_is_toon {
                        &self.toon_pipelines[toon_pipeline_variant_index(draw.toon_variant)]
                    } else {
                        &self.pipeline
                    });
                    pass.set_bind_group(
                        1,
                        if draw.entity_is_toon {
                            toon_bg
                        } else if draw.use_proxy_box {
                            &self.default_white_bg
                        } else {
                            submesh
                                .and_then(|s| s.base_color_bg.as_ref())
                                .unwrap_or(&self.default_white_bg)
                        },
                        &[draw.mat_offset],
                    );
                }
                let index_range = if draw.use_proxy_box {
                    pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        self.box_index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    0..self.box_index_count
                } else if let Some(sub) = submesh {
                    pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        gpu_mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    sub.index_offset..(sub.index_offset + sub.index_count)
                } else {
                    pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        gpu_mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    0..gpu_mesh.index_count
                };
                pass.draw_indexed(index_range.clone(), 0, 0..1);
                if draw.draw_outline {
                    let outline_offset = if draw.entity_is_toon {
                        draw.mat_offset
                    } else {
                        0
                    };
                    pass.set_bind_group(1, toon_bg, &[outline_offset]);
                    pass.set_pipeline(&self.toon_outline_pipeline);
                    pass.draw_indexed(index_range, 0, 0..1);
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
            pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
            let toon_bg = if draw.entity_is_toon {
                draw.toon_bg_key
                    .and_then(|k| self.toon_bg_cache.get(&k))
                    .unwrap_or(&self.toon_default_bg)
            } else {
                &self.toon_default_bg
            };
            let submesh =
                gpu_mesh.and_then(|gm| draw.submesh_idx.and_then(|si| gm.submeshes.get(si)));
            let dual_ast_pair = draw.dual_ast.and_then(|(h, cid)| {
                Some((
                    self.dual_ast_pso_cache.get_ready(&h)?,
                    self.dual_ast_bindings.get(&cid)?,
                ))
            });
            if let Some((pso, binding)) = dual_ast_pair {
                pass.set_pipeline(pso);
                pass.set_bind_group(1, &binding.bind_group, &[]);
            } else {
                pass.set_pipeline(if draw.entity_is_toon {
                    &self.toon_pipelines[toon_pipeline_variant_index(draw.toon_variant)]
                } else {
                    &self.pipeline
                });
                pass.set_bind_group(
                    1,
                    if draw.entity_is_toon {
                        toon_bg
                    } else if let Some(sub) = submesh {
                        sub.base_color_bg.as_ref().unwrap_or(&self.default_white_bg)
                    } else {
                        &self.default_white_bg
                    },
                    &[draw.mat_offset],
                );
            }
            let index_range = if use_box {
                pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                pass.set_index_buffer(self.box_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                0..self.box_index_count
            } else if let Some(gm) = gpu_mesh {
                pass.set_vertex_buffer(0, gm.vertex_buffer.slice(..));
                pass.set_index_buffer(gm.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                if let Some(sub) = submesh {
                    sub.index_offset..(sub.index_offset + sub.index_count)
                } else {
                    0..gm.index_count
                }
            } else {
                continue;
            };
            pass.draw_indexed(index_range.clone(), 0, 0..1);
            if draw.draw_outline {
                let outline_offset = if draw.entity_is_toon {
                    draw.mat_offset
                } else {
                    0
                };
                pass.set_bind_group(1, toon_bg, &[outline_offset]);
                pass.set_pipeline(&self.toon_outline_pipeline);
                pass.draw_indexed(index_range, 0, 0..1);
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
                PrimitiveMeshSlot::Cone(idx) => self.cone_meshes[idx].index_count,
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
                    PrimitiveMeshSlot::Cone(idx) => {
                        let mesh = &self.cone_meshes[idx];
                        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                    }
                }
                *bound = Some(slot);
            }
            index_count
        };
        let mut bound_primitive: Option<PrimitiveMeshSlot> = None;

        if !self.draw_cache.dual_ast_box_draws.is_empty() {
            for draw in &self.draw_cache.dual_ast_box_draws {
                let Some(pso) = self.dual_ast_pso_cache.get_ready(&draw.wgsl_hash) else {
                    continue;
                };
                let Some(binding) = self.dual_ast_bindings.get(&draw.material_cid) else {
                    continue;
                };
                let index_count = bind_primitive(&mut pass, &mut bound_primitive, draw.mesh_slot);
                pass.set_pipeline(pso);
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                pass.set_bind_group(1, &binding.bind_group, &[]);
                pass.draw_indexed(0..index_count, 0, 0..1);
            }
            let mut outline_bound = false;
            for draw in &self.draw_cache.dual_ast_box_draws {
                if draw.presence_mode > 0.5 {
                    if !outline_bound {
                        pass.set_pipeline(&self.toon_outline_pipeline);
                        pass.set_bind_group(1, &self.toon_default_bg, &[0]);
                        outline_bound = true;
                    }
                    let index_count =
                        bind_primitive(&mut pass, &mut bound_primitive, draw.mesh_slot);
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                }
            }
        }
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
            let mut last_variant_idx: Option<usize> = None;
            for draw in &self.draw_cache.toon_box_draws {
                let variant_idx = toon_pipeline_variant_index(draw.toon_variant);
                if last_variant_idx != Some(variant_idx) {
                    pass.set_pipeline(&self.toon_pipelines[variant_idx]);
                    last_variant_idx = Some(variant_idx);
                }
                let index_count = bind_primitive(&mut pass, &mut bound_primitive, draw.mesh_slot);
                let bg = draw
                    .toon_bg_key
                    .and_then(|k| self.toon_bg_cache.get(&k))
                    .unwrap_or(&self.toon_default_bg);
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                pass.set_bind_group(1, bg, &[draw.mat_offset]);
                pass.draw_indexed(0..index_count, 0, 0..1);
            }
            let mut outline_bound = false;
            for draw in &self.draw_cache.toon_box_draws {
                if !draw.draw_outline {
                    continue;
                }
                if !outline_bound {
                    pass.set_pipeline(&self.toon_outline_pipeline);
                    outline_bound = true;
                }
                let index_count = bind_primitive(&mut pass, &mut bound_primitive, draw.mesh_slot);
                let bg = draw
                    .toon_bg_key
                    .and_then(|k| self.toon_bg_cache.get(&k))
                    .unwrap_or(&self.toon_default_bg);
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                pass.set_bind_group(1, bg, &[draw.mat_offset]);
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
        if !self.draw_cache.avatar_rig_draws.is_empty() {
            let index_count =
                bind_primitive(&mut pass, &mut bound_primitive, PrimitiveMeshSlot::Cube);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, &self.default_white_bg, &[0]);
            for &uniform_offset in &self.draw_cache.avatar_rig_draws {
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                pass.draw_indexed(0..index_count, 0, 0..1);
            }
        }
        if self.encode_active_mirror_surface(&mut pass) {
            bound_primitive = Some(PrimitiveMeshSlot::Quad);
        }
        if !self.draw_cache.skinned_draws.is_empty() {
            bound_primitive = None;
            self.encode_opaque_skinned_draws(&mut pass, &self.draw_uniforms.bind_group, false);
        }

        // --- Pass B: Transparent Toon (depth write OFF, back-to-front sorted, ALPHA_BLENDING · s-1046) ---
        for draw in &self.draw_cache.transparent_draws {
            if let TransparentDrawGeometry::SkinnedAvatar {
                entity_id,
                submesh_idx,
                params_offset,
            } = draw.geometry
            {
                bound_primitive = None;
                self.encode_transparent_skinned_draw(
                    &mut pass,
                    &self.draw_uniforms.bind_group,
                    false,
                    entity_id,
                    submesh_idx,
                    params_offset,
                    draw,
                );
                continue;
            }
            let index_range = match draw.geometry {
                TransparentDrawGeometry::WorldMesh {
                    pose_idx,
                    submesh_idx,
                    use_proxy_box,
                } => {
                    if self.empty_shell {
                        continue;
                    }
                    let (_, ref blake3, _) = self.draw_cache.mesh_poses[pose_idx];
                    let Some(gpu_mesh) = self.world_meshes.get(blake3.as_str()) else {
                        continue;
                    };
                    bound_primitive = None;
                    if use_proxy_box {
                        pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            self.box_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        0..self.box_index_count
                    } else {
                        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            gpu_mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        if let Some(sub) = submesh_idx.and_then(|si| gpu_mesh.submeshes.get(si)) {
                            sub.index_offset..(sub.index_offset + sub.index_count)
                        } else {
                            0..gpu_mesh.index_count
                        }
                    }
                }
                TransparentDrawGeometry::StaticMesh {
                    pose_idx,
                    submesh_idx,
                    use_proxy_box,
                } => {
                    let (_, ref blake3, _) = self.draw_cache.static_mesh_poses[pose_idx];
                    let gpu_mesh = (!self.empty_shell && !use_proxy_box)
                        .then(|| self.world_meshes.get(blake3.as_ref()))
                        .flatten()
                        .filter(|m| m.index_count > 0);
                    bound_primitive = None;
                    if let Some(gm) = gpu_mesh {
                        pass.set_vertex_buffer(0, gm.vertex_buffer.slice(..));
                        pass.set_index_buffer(gm.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                        if let Some(sub) = submesh_idx.and_then(|si| gm.submeshes.get(si)) {
                            sub.index_offset..(sub.index_offset + sub.index_count)
                        } else {
                            0..gm.index_count
                        }
                    } else {
                        pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            self.box_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        0..self.box_index_count
                    }
                }
                TransparentDrawGeometry::Primitive(slot) => {
                    0..bind_primitive(&mut pass, &mut bound_primitive, slot)
                }
                TransparentDrawGeometry::SkinnedAvatar { .. } => unreachable!(),
            };
            let bg = draw
                .toon_bg_key
                .and_then(|k| self.toon_bg_cache.get(&k))
                .unwrap_or(&self.toon_default_bg);
            pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
            pass.set_bind_group(1, bg, &[draw.mat_offset]);
            // Transparent pass disables depth writes, so draw back-face outline BEFORE body
            // to prevent the outline from alpha-blending on top of the front-facing surface.
            if draw.draw_outline {
                pass.set_pipeline(&self.toon_outline_transparent_pipeline);
                pass.draw_indexed(index_range.clone(), 0, 0..1);
            }
            pass.set_pipeline(&self.toon_pipelines[toon_pipeline_variant_index(draw.toon_variant)]);
            pass.draw_indexed(index_range, 0, 0..1);
        }
    }
}
