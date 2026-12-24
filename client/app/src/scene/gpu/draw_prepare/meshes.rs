//! World GLB and `StaticMesh` draw preparation with per-submesh material slot dispatch (s-1103).

use alchemy_shared_sim::LilToonRenderMode;
use glam::{Mat4, Vec3};

use crate::scene::scale_mul_draw_safe;

use super::super::init::SceneGpu;
use super::super::toon_bind_group_cache::static_mesh_draw_base_color;
use super::super::uniform_pool::{
    should_draw_toon_outline, PreparedMeshDraw, PreparedTransparentDraw, TransparentDrawGeometry,
};
use super::presence_outline_mode;

impl SceneGpu {
    pub(super) fn prepare_world_mesh_draws(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        pass_gen: u64,
    ) {
        let mesh_tilt = glam::Quat::from_rotation_x(0.25);

        for (pose_idx, &(id, ref blake3, wire)) in self.draw_cache.mesh_poses.iter().enumerate() {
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
            let presence_mode = presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
            let dist_sq = Vec3::new(display.x, display.y, display.z).distance_squared(camera_pos);
            let height_t = (display.y / 5.0).clamp(0.0, 1.0);
            let fallback_color = [
                (0.95 * height_t + 0.15).min(1.0),
                (0.75 * (1.0 - height_t) + 0.25).min(1.0),
                0.2,
                1.0,
            ];

            let submesh_count = if use_proxy_box {
                1
            } else {
                gpu_mesh.submeshes.len().max(1)
            };
            for sub_i in 0..submesh_count {
                let (submesh_idx, slot_idx, has_sub_base_color, glb_base_color) = if use_proxy_box {
                    (None, 0usize, false, None)
                } else if let Some(sub) = gpu_mesh.submeshes.get(sub_i) {
                    (
                        Some(sub_i),
                        sub.material_slot_index as usize,
                        sub.base_color_bg.is_some(),
                        sub.base_color_view
                            .as_ref()
                            .map(|v| (sub.base_color_tex_id, v)),
                    )
                } else {
                    (None, 0usize, false, None)
                };

                let mesh_color = if has_sub_base_color {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    fallback_color
                };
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
                    return;
                };

                let (entity_is_toon, mat_offset) =
                    self.material_table.resolve_entity_slot_offset(id, slot_idx);
                let toon_variant = self
                    .material_table
                    .cpu
                    .resolve_entity_slot_toon_variant(id, slot_idx);
                let outline_width = self
                    .material_table
                    .cpu
                    .resolve_entity_slot_toon_outline_width(id, slot_idx);
                let draw_outline = if entity_is_toon {
                    should_draw_toon_outline(outline_width, presence_mode)
                } else {
                    presence_mode > 0.5
                };
                let toon_bg_key = if entity_is_toon {
                    let slots = self
                        .material_table
                        .cpu
                        .resolve_entity_slot_toon_textures(id, slot_idx);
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
                                submesh_idx,
                                use_proxy_box,
                            },
                        });
                } else {
                    let dual_ast = self.resolve_ready_dual_ast_slot(id, slot_idx);
                    self.draw_cache.mesh_draws.push(PreparedMeshDraw {
                        pose_idx,
                        submesh_idx,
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
    }

    pub(super) fn prepare_static_mesh_draws(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        highlight_entity: Option<u32>,
        pass_gen: u64,
    ) {
        // s-814 / s-1103: Component-authored `StaticMesh` + `MeshRenderer` + `Material[0..N]` draws.
        // Kept outside `if !self.empty_shell` so StaticMesh-only rooms still render loading
        // placeholders before the first GLB download finishes.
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
            let highlighted =
                highlight_entity.is_some_and(|h| self.shared.grab_highlight_matches_drawn(h, id));
            let presence_mode = presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
            let dist_sq = Vec3::new(display.x, display.y, display.z).distance_squared(camera_pos);

            let submesh_count = if use_proxy_box {
                1
            } else {
                gpu_mesh.map_or(1, |gm| gm.submeshes.len().max(1))
            };

            for sub_i in 0..submesh_count {
                let (submesh_idx, slot_idx, has_glb_base_color, glb_base_color) = if use_proxy_box {
                    (None, 0usize, false, None)
                } else if let Some(sub) = gpu_mesh.and_then(|gm| gm.submeshes.get(sub_i)) {
                    (
                        Some(sub_i),
                        sub.material_slot_index as usize,
                        sub.base_color_bg.is_some(),
                        sub.base_color_view
                            .as_ref()
                            .map(|v| (sub.base_color_tex_id, v)),
                    )
                } else {
                    (None, 0usize, false, None)
                };

                let (entity_is_toon, mat_offset) =
                    self.material_table.resolve_entity_slot_offset(id, slot_idx);
                let toon_bg_key = if entity_is_toon {
                    let slots = self
                        .material_table
                        .cpu
                        .resolve_entity_slot_toon_textures(id, slot_idx);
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
                let has_material_base_color =
                    toon_bg_key.is_some_and(|k| k.slots.base_color.is_some());
                let mut color = static_mesh_draw_base_color(
                    use_proxy_box,
                    has_glb_base_color,
                    has_material_base_color,
                    wire.color(),
                );
                if highlighted {
                    color = [
                        (color[0] * 0.35 + 0.65).min(1.0),
                        (color[1] * 0.35 + 0.65).min(1.0),
                        (color[2] * 0.35 + 0.65).min(1.0),
                        1.0,
                    ];
                }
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
                    return;
                };
                let toon_variant = self
                    .material_table
                    .cpu
                    .resolve_entity_slot_toon_variant(id, slot_idx);
                let outline_width = self
                    .material_table
                    .cpu
                    .resolve_entity_slot_toon_outline_width(id, slot_idx);
                let draw_outline = if entity_is_toon {
                    should_draw_toon_outline(outline_width, presence_mode)
                } else {
                    presence_mode > 0.5
                };
                if entity_is_toon && toon_variant.render_mode == LilToonRenderMode::Transparent {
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
                                submesh_idx,
                                use_proxy_box,
                            },
                        });
                } else {
                    let dual_ast = self.resolve_ready_dual_ast_slot(id, slot_idx);
                    self.draw_cache.static_mesh_draws.push(PreparedMeshDraw {
                        pose_idx,
                        submesh_idx,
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
    }
}
