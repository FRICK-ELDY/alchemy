//! Skinned avatar draw preparation: FirstPerson submesh filtering, per-submesh PBS/lilToon
//! material routing, and Transparent back-to-front pass dispatch (s-1150).

use std::sync::Arc;

use alchemy_shared_sim::LilToonRenderMode;
use glam::{Mat4, Vec3};

use crate::scene::LOCAL_USER_ROOT_UNSET;

use super::super::init::SceneGpu;
use super::super::skinned::{resolve_submesh_first_person_visibility, AvatarViewMode};
use super::super::uniform_pool::{
    should_draw_toon_outline, PreparedSkinnedDraw, PreparedTransparentDraw, TransparentDrawGeometry,
};
use super::{presence_outline_mode, DrawPassKind};

impl SceneGpu {
    pub(in crate::scene::gpu) fn prepare_skinned_avatar_draws(
        &mut self,
        view_proj: Mat4,
        camera_pos: Vec3,
        pass_kind: DrawPassKind,
    ) {
        if self.skinned_avatars.is_empty() {
            return;
        }
        let mirrored = pass_kind == DrawPassKind::Mirror;
        let local_root = self.shared.local_user_root();
        let eye = self.shared.user_root_pose().position();
        let encode_srgb = !self.surface_format.is_srgb();

        self.draw_cache.skinned_avatar_ids.clear();
        self.draw_cache
            .skinned_avatar_ids
            .extend(self.skinned_avatars.keys().copied());

        for idx in 0..self.draw_cache.skinned_avatar_ids.len() {
            let entity_id = self.draw_cache.skinned_avatar_ids[idx];
            let Some((mesh_key, slot, is_local, submesh_hidden_mask)) =
                self.skinned_avatars.get(&entity_id).map(|a| {
                    (
                        Arc::clone(&a.mesh_key),
                        a.slot,
                        a.is_local,
                        a.submesh_hidden_mask,
                    )
                })
            else {
                continue;
            };
            let Some(pose) = self.resolve_skinned_avatar_pose(entity_id, is_local) else {
                continue;
            };
            if !pose.is_draw_safe() {
                continue;
            }
            let is_remote_presence = !is_local
                && (local_root == LOCAL_USER_ROOT_UNSET || entity_id != local_root)
                && crate::scene::is_user_root_entity(entity_id);
            let view_mode =
                if is_local || (local_root != LOCAL_USER_ROOT_UNSET && entity_id == local_root) {
                    if self.local_avatar_first_person && !mirrored {
                        AvatarViewMode::LocalFirstPerson
                    } else {
                        AvatarViewMode::LocalThirdPersonOrMirror
                    }
                } else if is_remote_presence {
                    AvatarViewMode::Remote
                } else {
                    // Summoned preview `AvatarRoot` (s-1154): render full body without head mask
                    // or remote personal-space fade.
                    AvatarViewMode::LocalThirdPersonOrMirror
                };

            let opacity = if is_remote_presence {
                self.shared
                    .avatar_opacity(entity_id, (pose.position() - eye).length())
            } else {
                1.0
            };
            if opacity <= 0.0 {
                continue;
            }

            let dist_sq = pose.position().distance_squared(camera_pos);
            let presence_mode =
                presence_outline_mode(self.coedit_presence_buf.get(&entity_id).copied());
            let model = Mat4::from_scale_rotation_translation(
                pose.scale(),
                pose.rotation(),
                pose.position(),
            );

            let submesh_count = self
                .skinned_meshes
                .get(mesh_key.as_ref())
                .map_or(0, |m| m.submeshes.len());

            for sub_i in 0..submesh_count {
                // s-1152: Modular Avatar submesh visibility toggle.
                if sub_i < 64 && (submesh_hidden_mask & (1u64 << sub_i)) != 0 {
                    continue;
                }
                let Some((fp_mode, slot_idx, has_glb_base_color, glb_tex_id)) = self
                    .skinned_meshes
                    .get(mesh_key.as_ref())
                    .and_then(|m| m.submeshes.get(sub_i))
                    .map(|sub| {
                        (
                            sub.first_person_mode,
                            sub.material_slot_index as usize,
                            sub.base_color_bg.is_some(),
                            sub.base_color_tex_id,
                        )
                    })
                else {
                    continue;
                };

                let (should_draw, apply_head_mask) =
                    resolve_submesh_first_person_visibility(fp_mode, view_mode);
                if !should_draw {
                    continue;
                }
                let params_offset = if apply_head_mask {
                    slot.params_offset_masked
                } else {
                    slot.params_offset
                };

                let (entity_is_toon, mat_offset) = self
                    .material_table
                    .resolve_entity_slot_offset(entity_id, slot_idx);
                let toon_variant = self
                    .material_table
                    .cpu
                    .resolve_entity_slot_toon_variant(entity_id, slot_idx);
                let outline_width = self
                    .material_table
                    .cpu
                    .resolve_entity_slot_toon_outline_width(entity_id, slot_idx);
                let draw_outline = if entity_is_toon {
                    should_draw_toon_outline(outline_width, presence_mode)
                } else {
                    presence_mode > 0.5
                };
                let toon_bg_key = if entity_is_toon {
                    let slots = self
                        .material_table
                        .cpu
                        .resolve_entity_slot_toon_textures(entity_id, slot_idx);
                    let glb_view = self
                        .skinned_meshes
                        .get(mesh_key.as_ref())
                        .and_then(|m| m.submeshes.get(sub_i))
                        .and_then(|sub| sub.base_color_view.as_ref())
                        .map(|v| (glb_tex_id, v));
                    self.toon_bg_cache.ensure_bind_group(
                        &self.device,
                        &self.toon_material_bgl,
                        &self.base_color_sampler,
                        &self.material_table.toon_buffer,
                        &self.texture_cache,
                        slots,
                        glb_view,
                    )
                } else {
                    None
                };

                let has_material_base_color =
                    toon_bg_key.is_some_and(|k| k.slots.base_color.is_some());
                let color = if has_glb_base_color || has_material_base_color {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    pose.color()
                };
                let uniforms = crate::scene::Uniforms::with_model(view_proj, model, color)
                    .with_encode_srgb(encode_srgb)
                    .with_camera_pos(camera_pos)
                    .with_opacity(opacity)
                    .with_presence_outline(presence_mode)
                    .with_mirror_winding(mirrored);
                let pool = match pass_kind {
                    DrawPassKind::Main => &mut self.draw_uniforms,
                    DrawPassKind::Mirror => &mut self.mirror.draw_uniforms,
                };
                let Some(uniform_offset) = pool.push(&uniforms) else {
                    return;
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
                            geometry: TransparentDrawGeometry::SkinnedAvatar {
                                entity_id,
                                submesh_idx: sub_i,
                                params_offset,
                            },
                        });
                } else {
                    self.draw_cache.skinned_draws.push(PreparedSkinnedDraw {
                        entity_id,
                        submesh_idx: sub_i,
                        uniform_offset,
                        params_offset,
                        entity_is_toon,
                        mat_offset,
                        toon_bg_key,
                        toon_variant,
                        draw_outline,
                    });
                }
            }
        }
    }
}
