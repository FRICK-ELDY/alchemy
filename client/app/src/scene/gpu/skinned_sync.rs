//! Per-frame GPU skinned avatar lifecycle, secondary-bone palette merge, and BlendShape sync
//! (s-1150).
//!
//! Guarantees:
//! - Zero steady-state heap allocations during `sync_skinned_avatars` (reuses
//!   `skinned_palette_scratch` and `skinned_palette_pool` pre-allocated staging buffers).
//! - Single `queue.write_buffer` upload for bone palettes + `SkinParamsUniform` per frame.
//! - Immediate GPU buffer and palette slot release on room Leave, endpoint switch, or avatar
//!   replacement / removal without leaks.

use std::sync::Arc;

use alchemy_client_core::avatar_import::MAX_AVATAR_MORPH_TARGETS;
use alchemy_shared_sim::avatar_ik::HUMANOID_BONE_COUNT;
use anyhow::Result;
use glam::Mat4;

use crate::mesh::CpuSkinnedMesh;
use crate::scene::avatar_rig::{
    build_secondary_bone_rig_and_bindings, evaluate_skinned_bone_palette, AvatarAnchorInput,
    SecondaryBoneJointBinding,
};
use crate::scene::{EntityPose, LOCAL_USER_ROOT_UNSET};

use super::init::SceneGpu;
use super::skinned::{
    pack_active_morph_weights, upload_gpu_skinned_mesh, AvatarViewMode, SkinParamsUniform,
    SkinnedPaletteSlot, SKIN_FLAG_APPLY_HEAD_MASK, SKIN_FLAG_APPLY_MORPHS,
};

/// Active per-avatar GPU skinning instance bound to one palette slot.
pub(super) struct SkinnedAvatarInstance {
    pub(super) mesh_key: Arc<str>,
    pub(super) slot: SkinnedPaletteSlot,
    pub(super) morph_weights: [f32; MAX_AVATAR_MORPH_TARGETS],
    pub(super) submesh_hidden_mask: u64,
    pub(super) local_pose_overrides: Vec<(usize, Mat4)>,
    pub(super) secondary_bindings: Vec<SecondaryBoneJointBinding>,
    /// Generation of the custom rig registered in `AvatarRigPool` (`0` if none).
    pub(super) rig_gen: u64,
    pub(super) is_local: bool,
}

impl SceneGpu {
    /// Register or replace an avatar's GPU skinned mesh and secondary-bone bindings.
    ///
    /// Returns `Ok(true)` when active, `Ok(false)` when skipped fail-closed due to active avatar
    /// pool cap, or `Err` when the mesh exceeds joint / morph / geometry budgets.
    pub fn upsert_skinned_avatar(
        &mut self,
        entity_id: u32,
        mesh_key: impl Into<Arc<str>>,
        mesh: &CpuSkinnedMesh,
        is_local: bool,
    ) -> Result<bool> {
        let key: Arc<str> = mesh_key.into();
        if !self.skinned_meshes.contains_key(key.as_ref()) {
            let gpu_mesh = upload_gpu_skinned_mesh(
                &self.device,
                &self.queue,
                &self.skinned_pipelines.skinning_bgl,
                &self.skinned_palette_pool,
                &self.material_bgl,
                &self.base_color_sampler,
                &self.material_table.pbs_buffer,
                mesh,
                &mut self.next_glb_tex_id,
            )?;
            self.skinned_meshes.insert(Arc::clone(&key), gpu_mesh);
        }

        let Some(slot) = self.skinned_palette_pool.cpu.acquire_slot(entity_id) else {
            self.prune_unused_skinned_meshes();
            return Ok(false);
        };

        let mut secondary_bindings = Vec::new();
        let mut rig_gen = 0u64;
        if !mesh.spring_bones.is_empty() {
            let (rig, bindings) =
                build_secondary_bone_rig_and_bindings(&mesh.skeleton, &mesh.spring_bones);
            let base_pos = self
                .resolve_skinned_avatar_pose(entity_id, is_local)
                .map_or([0.0, 0.0, 0.0], |p| [p.x, p.y, p.z]);
            let anchor_in = AvatarAnchorInput {
                root: base_pos,
                head: [base_pos[0], base_pos[1] + 1.5, base_pos[2]],
                left_hand: [base_pos[0] - 0.3, base_pos[1] + 1.1, base_pos[2]],
                right_hand: [base_pos[0] + 0.3, base_pos[1] + 1.1, base_pos[2]],
            };
            let outcome = self
                .avatar_rig_pool
                .register_custom_rig(entity_id, is_local, anchor_in, rig);
            if outcome == crate::scene::avatar_rig::AvatarRigStepOutcome::Created {
                secondary_bindings = bindings;
                rig_gen = self.avatar_rig_pool.rig_gen_for(entity_id).unwrap_or(0);
            } else {
                // Fail-closed: avoid mismatching new bindings against an old rig on cap failure.
                self.avatar_rig_pool.remove_rig(entity_id);
            }
        } else {
            // Avatar has no spring bones: drop any previous custom rig for this entity.
            self.avatar_rig_pool.remove_rig(entity_id);
        }

        self.avatar_ik_pool
            .register_skeleton_profile(entity_id, &mesh.skeleton);
        if !self
            .avatar_expression_pool
            .register_avatar(entity_id, &mesh.blend_shapes)
        {
            log::warn!(
                "avatar expression pool at capacity; entity {entity_id} will evaluate zeroed morphs"
            );
        } else if !mesh.alchemy_expressions.is_empty() {
            let resolved = crate::scene::avatar_expression::resolve_alchemy_ma_toggles(
                &mesh.alchemy_expressions,
                &mesh.blend_shapes,
                mesh.submeshes.len(),
            );
            let defs: Vec<_> = resolved.iter().map(|(def, _)| def.clone()).collect();
            self.avatar_expression_pool
                .register_ma_toggles(entity_id, &defs);
            for (def, default_active) in &resolved {
                if *default_active {
                    self.avatar_expression_pool.set_ma_toggle_state(
                        entity_id,
                        def.id,
                        crate::scene::avatar_expression::ToggleState::Active,
                    );
                }
            }
        }

        self.skinned_avatars.insert(
            entity_id,
            SkinnedAvatarInstance {
                mesh_key: key,
                slot,
                morph_weights: [0.0; MAX_AVATAR_MORPH_TARGETS],
                submesh_hidden_mask: 0,
                local_pose_overrides: Vec::with_capacity(HUMANOID_BONE_COUNT),
                secondary_bindings,
                rig_gen,
                is_local,
            },
        );
        self.prune_unused_skinned_meshes();
        Ok(true)
    }

    /// Release one avatar's palette slot and drop its GPU mesh buffers if no longer referenced.
    pub fn remove_skinned_avatar(&mut self, entity_id: u32) {
        self.skinned_avatars.remove(&entity_id);
        self.skinned_palette_pool.release_avatar(entity_id);
        self.avatar_rig_pool.remove_rig(entity_id);
        self.avatar_ik_pool.remove_avatar(entity_id);
        self.avatar_expression_pool.remove_avatar(entity_id);
        self.prune_unused_skinned_meshes();
    }

    /// Immediately release all skinned avatar instances, GPU mesh buffers, and palette slots
    /// (room Leave / disconnect / endpoint switch).
    pub fn clear_skinned_avatars(&mut self) {
        let had_meshes = !self.skinned_meshes.is_empty();
        self.skinned_avatars.clear();
        self.skinned_meshes.clear();
        self.skinned_palette_pool.clear();
        self.avatar_ik_pool.clear();
        self.avatar_expression_pool.clear();
        self.draw_cache.skinned_avatar_ids.clear();
        self.draw_cache.skinned_draws.clear();
        self.last_avatar_sync_key = (u64::MAX, u64::MAX, LOCAL_USER_ROOT_UNSET);
        if had_meshes {
            self.toon_bg_cache.invalidate_glb_meshes();
        }
    }

    /// Access the client-local avatar expression runtime pool (lip-sync, auto-blink, presets, MA toggles · s-1152).
    // 未結線 (s-1152): s-1154 / s-1156 アバター Expression UI・MA トグル操作から呼び出されるポート
    #[allow(dead_code)]
    pub fn avatar_expression_pool_mut(
        &mut self,
    ) -> &mut crate::scene::avatar_expression::AvatarExpressionPool {
        &mut self.avatar_expression_pool
    }

    /// Toggle whether the local user's camera is in first-person mode (head mask active) or
    /// third-person / mirror mode (full body visible).
    pub fn set_local_avatar_first_person(&mut self, first_person: bool) {
        self.local_avatar_first_person = first_person;
    }

    /// Reconcile live `AvatarWearer` (local + remote peers) and summoned `AvatarRoot` previews
    /// from `SharedState::scene_store` into `self.skinned_avatars` whenever scene state, mesh
    /// cache, or `local_user_root` changes (O(1) steady-state no-op · s-1154).
    fn sync_avatar_wearers_from_scene(&mut self) {
        let scene = self.shared.scene_store.load();
        let mesh_epoch = self.shared.avatar_wear.skinned_meshes_epoch();
        let local_root = self.shared.local_user_root();
        let key = (scene.mutation_rev(), mesh_epoch, local_root);
        if self.last_avatar_sync_key == key {
            return;
        }
        self.last_avatar_sync_key = key;

        let mut desired: Vec<(u32, String, bool)> = Vec::new();
        for &eid in scene.entity_ids() {
            if !scene.is_live(eid) {
                continue;
            }
            if let Some(wearer) = alchemy_shared_sim::entity_avatar_wearer_view(&scene, eid) {
                let b3 = alchemy_protocol::encode_blake3_hex_32(&wearer.blake3);
                let is_local = local_root != LOCAL_USER_ROOT_UNSET && eid == local_root;
                desired.push((eid, b3, is_local));
            } else if let Some(root) = alchemy_shared_sim::entity_avatar_root_view(&scene, eid) {
                let b3 = alchemy_protocol::encode_blake3_hex_32(&root.blake3);
                desired.push((eid, b3, false));
            }
        }

        let stale: Vec<u32> = self
            .skinned_avatars
            .keys()
            .copied()
            .filter(|eid| !desired.iter().any(|(d_eid, _, _)| d_eid == eid))
            .collect();
        for eid in stale {
            self.remove_skinned_avatar(eid);
        }

        for (eid, b3, is_local) in desired {
            let already_current = self.skinned_avatars.get(&eid).is_some_and(|cur| {
                cur.mesh_key.as_ref() == b3.as_str() && cur.is_local == is_local
            });
            if already_current {
                continue;
            }
            let Some(cpu_mesh) = self.shared.avatar_wear.get_skinned_mesh(&b3) else {
                continue;
            };
            if let Err(err) = self.upsert_skinned_avatar(eid, b3, &cpu_mesh, is_local) {
                log::warn!("sync_avatar_wearers_from_scene upsert failed entity={eid}: {err:#}");
            }
        }
    }

    /// Evaluate bone palettes (with `avatar_rig` secondary-bone merge), lip-sync / auto-blink /
    /// Expression weights (s-1152), and upload dirty staging buffers to GPU once per frame with
    /// zero steady-state allocations.
    pub(super) fn sync_skinned_avatars(&mut self) {
        self.sync_avatar_wearers_from_scene();
        if self.skinned_avatars.is_empty() {
            return;
        }
        let local_root = self.shared.local_user_root();
        let eye = self.shared.user_root_pose().position();
        let expr_dt = self.last_avatar_rig_dt;

        self.draw_cache.skinned_avatar_ids.clear();
        self.draw_cache
            .skinned_avatar_ids
            .extend(self.skinned_avatars.keys().copied());

        for idx in 0..self.draw_cache.skinned_avatar_ids.len() {
            let entity_id = self.draw_cache.skinned_avatar_ids[idx];
            let Some((is_local, rig_gen, slot)) = self
                .skinned_avatars
                .get(&entity_id)
                .map(|a| (a.is_local, a.rig_gen, a.slot))
            else {
                continue;
            };

            let resolved_pose = self
                .resolve_skinned_avatar_pose(entity_id, is_local)
                .filter(|pose| pose.is_draw_safe());
            let distance_m = resolved_pose.map(|pose| (pose.position() - eye).length());
            let audio_level = self
                .shared
                .avatar_audio_level(entity_id, is_local, distance_m);

            let Some(avatar) = self.skinned_avatars.get_mut(&entity_id) else {
                continue;
            };
            let Some(gpu_mesh) = self.skinned_meshes.get(avatar.mesh_key.as_ref()) else {
                continue;
            };
            // s-1151: Apply solved Humanoid IK local overrides in place (zero steady-state alloc,
            // cached rest TRS); fail-closed clears to rest pose when IK pose is absent.
            self.avatar_ik_pool.write_pose_overrides_for(
                entity_id,
                &gpu_mesh.skeleton,
                &mut avatar.local_pose_overrides,
            );
            // s-1152: Evaluate voice lip-sync, deterministic auto-blink, VRM presets, and MA
            // toggles in place into `avatar.morph_weights` with zero steady-state allocations.
            avatar.submesh_hidden_mask = self.avatar_expression_pool.step_and_write(
                entity_id,
                audio_level,
                expr_dt,
                &mut avatar.morph_weights,
            );
            let morph_weights = avatar.morph_weights;

            let avatar_world = resolved_pose.map_or(Mat4::IDENTITY, |pose| {
                Mat4::from_scale_rotation_translation(
                    pose.scale(),
                    pose.rotation(),
                    pose.position(),
                )
            });

            // Only merge secondary bones when the pool still holds the exact custom rig generation
            // registered for this avatar (fail-closed if pruned and recreated as a default proxy rig).
            let rig =
                if rig_gen != 0 && self.avatar_rig_pool.rig_gen_for(entity_id) == Some(rig_gen) {
                    self.avatar_rig_pool.rig_for(entity_id)
                } else {
                    None
                };
            let Some(avatar) = self.skinned_avatars.get(&entity_id) else {
                continue;
            };
            let Some(gpu_mesh) = self.skinned_meshes.get(avatar.mesh_key.as_ref()) else {
                continue;
            };
            let palette_slice = self.skinned_palette_pool.cpu.palette_slice_mut(slot);
            let joint_count = evaluate_skinned_bone_palette(
                &gpu_mesh.skeleton,
                &avatar.local_pose_overrides,
                avatar_world,
                rig,
                &avatar.secondary_bindings,
                &mut self.skinned_palette_scratch,
                palette_slice,
            );

            let view_mode =
                if is_local || (local_root != LOCAL_USER_ROOT_UNSET && entity_id == local_root) {
                    if self.local_avatar_first_person {
                        AvatarViewMode::LocalFirstPerson
                    } else {
                        AvatarViewMode::LocalThirdPersonOrMirror
                    }
                } else {
                    AvatarViewMode::Remote
                };

            let (packed_weights, active_morphs) = pack_active_morph_weights(&morph_weights);
            let mut base_flags = 0u32;
            if active_morphs > 0 && gpu_mesh.morph_target_count > 0 {
                base_flags |= SKIN_FLAG_APPLY_MORPHS;
            }

            let params_unmasked = SkinParamsUniform {
                skin_info: [
                    slot.joint_base,
                    joint_count as u32,
                    gpu_mesh.vertex_count,
                    base_flags,
                ],
                head_joint_mask: gpu_mesh.head_joint_mask,
                morph_weights: packed_weights,
            };
            self.skinned_palette_pool
                .cpu
                .write_params(slot, &params_unmasked);

            let mut params_masked = params_unmasked;
            if view_mode == AvatarViewMode::LocalFirstPerson {
                params_masked.skin_info[3] = base_flags | SKIN_FLAG_APPLY_HEAD_MASK;
            }
            self.skinned_palette_pool
                .cpu
                .write_params_masked(slot, &params_masked);
        }

        self.skinned_palette_pool.upload_if_dirty(&self.queue);
    }

    pub(super) fn resolve_skinned_avatar_pose(
        &self,
        entity_id: u32,
        is_local: bool,
    ) -> Option<EntityPose> {
        let local_root = self.shared.local_user_root();
        if is_local || (local_root != LOCAL_USER_ROOT_UNSET && entity_id == local_root) {
            return Some(self.shared.user_root_pose());
        }
        if crate::scene::is_user_root_entity(entity_id) {
            return self
                .draw_cache
                .remote_poses
                .iter()
                .find(|&&(id, _)| id == entity_id)
                .map(|&(_, wire)| self.shared.display_pose_for_draw(entity_id, wire).0);
        }
        // Summoned preview `AvatarRoot` entity (non-user_root, s-1154): resolve from the
        // current frame's `box_poses` cache (zero lock/alloc), falling back to live world pose.
        self.draw_cache
            .box_poses
            .iter()
            .find(|&&(id, _, _)| id == entity_id)
            .map(|&(_, wire, _)| self.shared.display_pose_for_draw(entity_id, wire).0)
            .or_else(|| self.shared.grab_move_display_pose(entity_id))
    }

    fn prune_unused_skinned_meshes(&mut self) {
        let before = self.skinned_meshes.len();
        self.skinned_meshes.retain(|key, _| {
            self.skinned_avatars
                .values()
                .any(|avatar| avatar.mesh_key.as_ref() == key.as_ref())
        });
        if self.skinned_meshes.len() < before {
            self.toon_bg_cache.invalidate_glb_meshes();
        }
    }

    /// Encode Pass-A opaque/cutout skinned avatar draws and outlines (s-1150).
    pub(super) fn encode_opaque_skinned_draws<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        use super::toon_pipeline::toon_pipeline_variant_index;

        for draw in &self.draw_cache.skinned_draws {
            let Some(avatar) = self.skinned_avatars.get(&draw.entity_id) else {
                continue;
            };
            let Some(gpu_mesh) = self.skinned_meshes.get(avatar.mesh_key.as_ref()) else {
                continue;
            };
            let Some(sub) = gpu_mesh.submeshes.get(draw.submesh_idx) else {
                continue;
            };
            let toon_bg = if draw.entity_is_toon {
                draw.toon_bg_key
                    .and_then(|k| self.toon_bg_cache.get(&k))
                    .unwrap_or(&self.toon_default_bg)
            } else {
                &self.toon_default_bg
            };
            pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
            pass.set_bind_group(3, &gpu_mesh.skinning_bg, &[draw.params_offset]);
            pass.set_pipeline(if draw.entity_is_toon {
                &self.skinned_pipelines.toon_pipelines
                    [toon_pipeline_variant_index(draw.toon_variant)]
            } else {
                &self.skinned_pipelines.pbs_pipeline
            });
            pass.set_bind_group(
                1,
                if draw.entity_is_toon {
                    toon_bg
                } else {
                    sub.base_color_bg.as_ref().unwrap_or(&self.default_white_bg)
                },
                &[draw.mat_offset],
            );
            pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(gpu_mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            let index_range = sub.index_offset..(sub.index_offset + sub.index_count);
            pass.draw_indexed(index_range.clone(), 0, 0..1);
            if draw.draw_outline {
                let outline_offset = if draw.entity_is_toon {
                    draw.mat_offset
                } else {
                    0
                };
                pass.set_bind_group(1, toon_bg, &[outline_offset]);
                pass.set_pipeline(&self.skinned_pipelines.toon_outline_pipeline);
                pass.draw_indexed(index_range, 0, 0..1);
            }
        }
    }

    /// Encode one Pass-B transparent skinned avatar draw (back-face outline before body · s-1150).
    pub(super) fn encode_transparent_skinned_draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        entity_id: u32,
        submesh_idx: usize,
        params_offset: u32,
        draw: &super::uniform_pool::PreparedTransparentDraw,
    ) {
        use super::toon_pipeline::toon_pipeline_variant_index;

        let Some(avatar) = self.skinned_avatars.get(&entity_id) else {
            return;
        };
        let Some(gpu_mesh) = self.skinned_meshes.get(avatar.mesh_key.as_ref()) else {
            return;
        };
        let Some(sub) = gpu_mesh.submeshes.get(submesh_idx) else {
            return;
        };
        let bg = draw
            .toon_bg_key
            .and_then(|k| self.toon_bg_cache.get(&k))
            .unwrap_or(&self.toon_default_bg);
        let index_range = sub.index_offset..(sub.index_offset + sub.index_count);
        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
        pass.set_index_buffer(gpu_mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
        pass.set_bind_group(1, bg, &[draw.mat_offset]);
        pass.set_bind_group(3, &gpu_mesh.skinning_bg, &[params_offset]);
        if draw.draw_outline {
            pass.set_pipeline(&self.skinned_pipelines.toon_outline_transparent_pipeline);
            pass.draw_indexed(index_range.clone(), 0, 0..1);
        }
        pass.set_pipeline(
            &self.skinned_pipelines.toon_pipelines[toon_pipeline_variant_index(draw.toon_variant)],
        );
        pass.draw_indexed(index_range, 0, 0..1);
    }
}
