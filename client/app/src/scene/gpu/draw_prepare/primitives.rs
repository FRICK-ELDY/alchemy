//! Procedural primitive (Box/Sphere/Quad/Cone) and remote user-root avatar draw preparation.

use alchemy_shared_sim::LilToonRenderMode;
use glam::{Mat4, Vec3};

use crate::scene::{scale_mul_draw_safe, ProceduralDrawShape, REMOTE_ROOT_HALF_EXTENT};

use super::super::init::SceneGpu;
use super::super::primitives::PrimitiveMeshSlot;
use super::super::uniform_pool::{
    should_draw_toon_outline, PreparedDualAstBoxDraw, PreparedToonBoxDraw, PreparedTransparentDraw,
    TransparentDrawGeometry,
};
use super::{presence_outline_mode, DrawPassKind};

impl SceneGpu {
    pub(super) fn prepare_procedural_draws(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        highlight_entity: Option<u32>,
        active_mirror_entity: Option<u32>,
    ) {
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
            if active_mirror_entity == Some(id) && mesh_slot == PrimitiveMeshSlot::Quad {
                self.draw_cache.active_mirror_draw = Some(uniform_offset);
                continue;
            }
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
            } else if let Some((wgsl_hash, material_cid)) = self.resolve_ready_dual_ast(id) {
                self.draw_cache
                    .dual_ast_box_draws
                    .push(PreparedDualAstBoxDraw {
                        uniform_offset,
                        wgsl_hash,
                        material_cid,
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
    }

    pub(in crate::scene::gpu) fn prepare_remote_draws(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        pass_kind: DrawPassKind,
    ) {
        let mirrored = pass_kind == DrawPassKind::Mirror;
        let identity_rot = glam::Quat::IDENTITY;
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
                .with_opacity(opacity)
                .with_mirror_winding(mirrored);
            let pool = match pass_kind {
                DrawPassKind::Main => &mut self.draw_uniforms,
                DrawPassKind::Mirror => &mut self.mirror.draw_uniforms,
            };
            let Some(uniform_offset) = pool.push(&box_uniforms) else {
                break;
            };
            self.draw_cache.remote_draws.push(uniform_offset);
        }
    }

    pub(in crate::scene::gpu) fn prepare_avatar_rig_draws(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        pass_kind: DrawPassKind,
    ) {
        if self.draw_cache.avatar_bone_segments.is_empty() {
            return;
        }
        let mirrored = pass_kind == DrawPassKind::Mirror;
        let encode_srgb = !self.surface_format.is_srgb();
        let eye = self.shared.user_root_pose().position();
        let near_clip_sq = crate::scene::avatar_rig::LOCAL_AVATAR_NEAR_CLIP_DIST_M
            * crate::scene::avatar_rig::LOCAL_AVATAR_NEAR_CLIP_DIST_M;

        for &seg in &self.draw_cache.avatar_bone_segments {
            // Skip proxy bone cubes for avatars rendered with a full skinned mesh (s-1150).
            if self.skinned_avatars.contains_key(&seg.entity_id) {
                continue;
            }
            let start = Vec3::from_array(seg.start);
            let end = Vec3::from_array(seg.end);
            let mid = (start + end) * 0.5;
            if !mirrored && seg.is_local && mid.distance_squared(camera_pos) < near_clip_sq {
                continue;
            }
            let opacity = if seg.is_local {
                1.0
            } else {
                self.shared
                    .avatar_opacity(seg.entity_id, (mid - eye).length())
            };
            if opacity <= 0.0 {
                continue;
            }
            let Some(model) =
                crate::scene::avatar_rig::bone_segment_model_matrix(start, end, seg.thickness)
            else {
                continue;
            };
            let bone_uniforms = crate::scene::Uniforms::with_model(view_proj, model, seg.color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos)
                .with_opacity(opacity)
                .with_mirror_winding(mirrored);
            let pool = match pass_kind {
                DrawPassKind::Main => &mut self.draw_uniforms,
                DrawPassKind::Mirror => &mut self.mirror.draw_uniforms,
            };
            let Some(uniform_offset) = pool.push(&bone_uniforms) else {
                break;
            };
            self.draw_cache.avatar_rig_draws.push(uniform_offset);
        }
    }
}
