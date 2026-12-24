//! Phase-1 draw preparation: uniform packing, distance LOD hysteresis, and presence outlines.
//!
//! Guarantees: packs all mesh, static-mesh, procedural-shape, and remote-avatar uniforms into
//! the dynamic-offset staging buffer without locking `shared.world` or allocating per-eye `Vec`s.
//! Non-guarantees: render pass command encoding (see `draw_pass`).

use std::collections::HashMap;

use alchemy_shared_sim::LilToonRenderMode;
use glam::{Mat4, Vec3};

use crate::scene::{scale_mul_draw_safe, ProceduralDrawShape, REMOTE_ROOT_HALF_EXTENT};

use super::init::SceneGpu;
use super::primitives::PrimitiveMeshSlot;
use super::toon_bind_group_cache::static_mesh_draw_base_color;
use super::uniform_pool::{
    should_draw_toon_outline, sort_back_to_front_by_dist_sq, PreparedDualAstBoxDraw,
    PreparedMeshDraw, PreparedToonBoxDraw, PreparedTransparentDraw, TransparentDrawGeometry,
};

#[derive(Default)]
pub(super) struct MeshLodCache {
    pub(super) pass_gen: u64,
    pub(super) entries: HashMap<u32, (crate::asset_decode_budget::MeshLodLevel, u64)>,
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

impl SceneGpu {
    /// Phase 1 (before render pass): pack all uniforms into the dynamic-offset pool with zero
    /// fixed 16-slot cap and zero `shared.world.lock()` inside `draw_world` (S23).
    pub(super) fn prepare_draw_lists(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        highlight_entity: Option<u32>,
    ) {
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

        self.draw_uniforms.begin_pass();
        self.toon_bg_cache.begin_frame();
        self.draw_cache.mesh_draws.clear();
        self.draw_cache.static_mesh_draws.clear();
        self.draw_cache.pbs_box_draws.clear();
        self.draw_cache.dual_ast_box_draws.clear();
        self.draw_cache.toon_box_draws.clear();
        self.draw_cache.transparent_draws.clear();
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
                let toon_variant = self.material_table.cpu.resolve_entity_toon_variant(id);
                let outline_width = self
                    .material_table
                    .cpu
                    .resolve_entity_toon_outline_width(id);
                let draw_outline = if entity_is_toon {
                    should_draw_toon_outline(outline_width, presence_mode)
                } else {
                    presence_mode > 0.5
                };
                let toon_bg_key = if entity_is_toon {
                    let slots = self.material_table.cpu.resolve_entity_toon_textures(id);
                    let glb_base_color = (!use_proxy_box)
                        .then(|| {
                            gpu_mesh
                                .base_color_view
                                .as_ref()
                                .map(|v| (gpu_mesh.base_color_tex_id, v))
                        })
                        .flatten();
                    self.toon_bg_cache.ensure_bind_group(
                        &self.device,
                        &self.toon_material_bgl,
                        &self.base_color_sampler,
                        &self.material_table.toon_buffer,
                        &self.texture_cache,
                        slots,
                        glb_base_color,
                    )
                } else {
                    None
                };
                if entity_is_toon && toon_variant.render_mode == LilToonRenderMode::Transparent {
                    let dist_sq =
                        Vec3::new(display.x, display.y, display.z).distance_squared(camera_pos);
                    self.draw_cache
                        .transparent_draws
                        .push(PreparedTransparentDraw {
                            dist_sq,
                            uniform_offset,
                            mat_offset,
                            toon_bg_key,
                            toon_variant,
                            draw_outline,
                            geometry: TransparentDrawGeometry::WorldMesh {
                                pose_idx,
                                use_proxy_box,
                            },
                        });
                } else {
                    let dual_ast = self.resolve_ready_dual_ast(id);
                    self.draw_cache.mesh_draws.push(PreparedMeshDraw {
                        pose_idx,
                        uniform_offset,
                        entity_is_toon,
                        mat_offset,
                        toon_bg_key,
                        toon_variant,
                        dual_ast,
                        draw_outline,
                        use_proxy_box,
                    });
                }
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
            let toon_bg_key = if entity_is_toon {
                let slots = self.material_table.cpu.resolve_entity_toon_textures(id);
                let glb_base_color = (!use_proxy_box)
                    .then(|| {
                        gpu_mesh.and_then(|m| {
                            m.base_color_view.as_ref().map(|v| (m.base_color_tex_id, v))
                        })
                    })
                    .flatten();
                self.toon_bg_cache.ensure_bind_group(
                    &self.device,
                    &self.toon_material_bgl,
                    &self.base_color_sampler,
                    &self.material_table.toon_buffer,
                    &self.texture_cache,
                    slots,
                    glb_base_color,
                )
            } else {
                None
            };
            let has_glb_base_color = gpu_mesh.is_some_and(|m| m.base_color_bg.is_some());
            let has_material_base_color = toon_bg_key.is_some_and(|k| k.slots.base_color.is_some());
            let mut color = static_mesh_draw_base_color(
                use_proxy_box,
                has_glb_base_color,
                has_material_base_color,
                wire.color(),
            );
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
            let toon_variant = self.material_table.cpu.resolve_entity_toon_variant(id);
            let outline_width = self
                .material_table
                .cpu
                .resolve_entity_toon_outline_width(id);
            let draw_outline = if entity_is_toon {
                should_draw_toon_outline(outline_width, presence_mode)
            } else {
                presence_mode > 0.5
            };
            if entity_is_toon && toon_variant.render_mode == LilToonRenderMode::Transparent {
                let dist_sq =
                    Vec3::new(display.x, display.y, display.z).distance_squared(camera_pos);
                self.draw_cache
                    .transparent_draws
                    .push(PreparedTransparentDraw {
                        dist_sq,
                        uniform_offset,
                        mat_offset,
                        toon_bg_key,
                        toon_variant,
                        draw_outline,
                        geometry: TransparentDrawGeometry::StaticMesh {
                            pose_idx,
                            use_proxy_box,
                        },
                    });
            } else {
                let dual_ast = self.resolve_ready_dual_ast(id);
                self.draw_cache.static_mesh_draws.push(PreparedMeshDraw {
                    pose_idx,
                    uniform_offset,
                    entity_is_toon,
                    mat_offset,
                    toon_bg_key,
                    toon_variant,
                    dual_ast,
                    draw_outline,
                    use_proxy_box,
                });
            }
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
                ProceduralDrawShape::Cone {
                    radius,
                    height,
                    sides,
                } => {
                    let Some(preset_idx) = alchemy_shared_sim::cone_preset_index_for_sides(sides)
                    else {
                        continue;
                    };
                    (
                        Vec3::new(radius * 2.0, height, radius * 2.0),
                        PrimitiveMeshSlot::Cone(preset_idx),
                    )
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
                let slots = self.material_table.cpu.resolve_entity_toon_textures(id);
                let toon_variant = self.material_table.cpu.resolve_entity_toon_variant(id);
                let outline_width = self
                    .material_table
                    .cpu
                    .resolve_entity_toon_outline_width(id);
                let draw_outline = should_draw_toon_outline(outline_width, presence_mode);
                let toon_bg_key = self.toon_bg_cache.ensure_bind_group(
                    &self.device,
                    &self.toon_material_bgl,
                    &self.base_color_sampler,
                    &self.material_table.toon_buffer,
                    &self.texture_cache,
                    slots,
                    None,
                );
                if toon_variant.render_mode == LilToonRenderMode::Transparent {
                    let dist_sq =
                        Vec3::new(display.x, display.y, display.z).distance_squared(camera_pos);
                    self.draw_cache
                        .transparent_draws
                        .push(PreparedTransparentDraw {
                            dist_sq,
                            uniform_offset,
                            mat_offset,
                            toon_bg_key,
                            toon_variant,
                            draw_outline,
                            geometry: TransparentDrawGeometry::Primitive(mesh_slot),
                        });
                } else {
                    self.draw_cache.toon_box_draws.push(PreparedToonBoxDraw {
                        uniform_offset,
                        mat_offset,
                        toon_bg_key,
                        toon_variant,
                        draw_outline,
                        mesh_slot,
                    });
                }
            } else if let Some((wgsl_hash, shader_root_cid)) = self.resolve_ready_dual_ast(id) {
                self.draw_cache
                    .dual_ast_box_draws
                    .push(PreparedDualAstBoxDraw {
                        uniform_offset,
                        wgsl_hash,
                        shader_root_cid,
                        presence_mode,
                        mesh_slot,
                    });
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

        // Sort Transparent-pass Toon draws back-to-front by squared camera distance (s-1046).
        sort_back_to_front_by_dist_sq(&mut self.draw_cache.transparent_draws, |d| d.dist_sq);

        // Single batched upload (auto-growing GPU buffer when slot_count > capacity).
        self.draw_uniforms.upload(
            &self.device,
            &self.queue,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );
    }
}
