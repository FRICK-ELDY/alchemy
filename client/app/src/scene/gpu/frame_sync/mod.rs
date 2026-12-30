//! Per-frame GPU synchronization: world mesh state upload, Epoch compute dispatch, and material/light updates.
//!
//! Guarantees: single-shot per-frame pose snapshot into `draw_cache` before `draw_world`,
//! idempotent multi-GLB world mesh upsert, `queue.write_buffer`-only material/light updates,
//! and [`SceneGpu::sync_frame_start`] as the shared Desktop / OpenXR / XR emulator frame-start path
//! (Epoch + material + light + Dual-AST).
//! Non-guarantees: render pass command encoding (`draw_pass`) or swapchain submission.

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_shared_sim::demo::DEMO_MESH_ENTITY_ID as MESH_ENTITY_ID;
use glam::{Mat4, Vec3};

use crate::scene::{
    desktop_camera_position, is_user_root_entity, upload_gpu_world_mesh, CameraLook, DesktopPov,
    EntityPose, PendingWorldMeshState, Uniforms, LOCAL_USER_ROOT_UNSET,
};

use super::init::SceneGpu;

impl SceneGpu {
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
            self.texture_cache.clear();
            self.toon_bg_cache.invalidate_glb_meshes();
            self.clear_skinned_avatars();
            self.mirror.release_rtt();
            self.empty_shell = true;
            log::info!("SceneGpu world meshes cleared (empty shell)");
            return;
        }
        self.empty_shell = false;
        // Drop GPU entries no longer in the pending snapshot.
        let before_len = self.world_meshes.len();
        self.world_meshes
            .retain(|blake3, _| state.meshes.contains_key(blake3));
        if self.world_meshes.len() != before_len {
            self.toon_bg_cache.invalidate_glb_meshes();
        }
        if state.meshes.is_empty() {
            self.mesh_lod_state.entries.clear();
        }
        for (blake3, mesh) in &state.meshes {
            let source_has_base_color =
                mesh.base_color.is_some() || mesh.submeshes.iter().any(|s| s.base_color.is_some());
            let expected_submeshes = if !mesh.submeshes.is_empty() {
                mesh.submeshes.iter().filter(|s| s.index_count > 0).count()
            } else {
                usize::from(!mesh.indices.is_empty())
            };
            // Skip re-upload when GPU already has this key with matching geometry & submesh metadata.
            if let Some(existing) = self.world_meshes.get(blake3) {
                let radius = mesh.radius.max(1e-3);
                if existing.index_count == mesh.indices.len() as u32
                    && (existing.radius - radius).abs() < 1e-6
                    && existing.has_source_base_color == source_has_base_color
                    && existing.submeshes.len() == expected_submeshes
                {
                    continue;
                }
            }
            let gpu_mesh = upload_gpu_world_mesh(
                &self.device,
                &self.queue,
                &self.material_bgl,
                &self.base_color_sampler,
                &self.material_table.pbs_buffer,
                mesh,
                &mut self.next_glb_tex_id,
            );
            let index_count = gpu_mesh.index_count;
            let submesh_count = gpu_mesh.submeshes.len();
            self.toon_bg_cache.invalidate_glb_meshes();
            self.world_meshes.insert(blake3.clone(), gpu_mesh);
            log::info!(
                "SceneGpu world mesh upsert: blake3={} indices={index_count} submeshes={submesh_count} radius={:.3}",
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
        self.shared.world.read().pose(id).unwrap_or_default()
    }

    /// Display-frame eye at `local_user_root` (x0092; delegates to [`crate::scene::SharedState::user_root_pose`]).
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
        self.apply_pending_texture_uploads();
        self.refresh_draw_pose_cache();
        self.step_avatar_rigs();
        self.sync_skinned_avatars();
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

    /// Update the active render-target pixel dimensions used to scale planar mirror RTTs.
    pub fn set_render_target_size(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.mirror.viewport_dims = (width, height);
        }
    }

    /// Snapshot world poses once per frame into reusable scratch buffers so [`Self::draw_world`]
    /// never locks `shared.world` or allocates per-eye `Vec`s (S23).
    fn refresh_draw_pose_cache(&mut self) {
        self.draw_cache.mesh_poses.clear();
        self.draw_cache.static_mesh_poses.clear();
        self.draw_cache.box_poses.clear();
        self.draw_cache.remote_poses.clear();
        self.draw_cache.mirror_candidates.clear();

        let listed = self.shared.scene_meshes();
        let box_defs = self.shared.box_defs_snapshot();
        let local_root = self.shared.local_user_root();

        let world = self.shared.world.read();
        if listed.is_empty() {
            let mid = self.shared.mesh_entity_id();
            let id = if mid != 0 { mid } else { MESH_ENTITY_ID };
            if let Some(pose) = world.pose(id) {
                self.draw_cache.mesh_poses.push((id, String::new(), pose));
            }
        } else {
            for (id, blake3) in listed {
                if let Some(pose) = world.pose(id) {
                    self.draw_cache.mesh_poses.push((id, blake3, pose));
                }
            }
        }

        world.for_each_pose(|id, pose| {
            if let Some(blake3) = box_defs.static_meshes.get(&id) {
                self.draw_cache
                    .static_mesh_poses
                    .push((id, Arc::clone(blake3), pose));
            } else if let Some(shape) = box_defs.draw_shape(id) {
                self.draw_cache.box_poses.push((id, pose, shape));
                if let (
                    crate::scene::ProceduralDrawShape::Quad { width, depth },
                    Some(&mirror_view),
                ) = (shape, box_defs.planar_mirrors.get(&id))
                {
                    let (display, _) = self.shared.display_pose_for_draw(id, pose);
                    self.draw_cache
                        .mirror_candidates
                        .push(super::mirror::MirrorCandidate {
                            entity_id: id,
                            pose: display,
                            width,
                            depth,
                            view: mirror_view,
                        });
                }
            }
            if is_user_root_entity(id) && (local_root == LOCAL_USER_ROOT_UNSET || id != local_root)
            {
                self.draw_cache.remote_poses.push((id, pose));
            }
        });
    }

    /// Drive client-local Humanoid IK (s-1151) and secondary-bone XPBD (s-1111) for local +
    /// remote Presence avatars once per frame.
    ///
    /// Runs outside `SceneStore` / `SimArena` slots and exports bone segments into the reusable
    /// `draw_cache.avatar_bone_segments` buffer so steady-state frames do not allocate.
    fn step_avatar_rigs(&mut self) {
        let clear_epoch = self.shared.avatar_rig_clear_epoch();
        if clear_epoch != self.last_avatar_rig_clear_epoch {
            self.avatar_rig_pool.clear();
            self.avatar_ik_pool.clear();
            self.draw_cache.avatar_bone_segments.clear();
            self.clear_skinned_avatars();
            self.mirror.release_rtt();
            self.last_avatar_rig_step = None;
            self.last_avatar_rig_clear_epoch = clear_epoch;
        }

        let now = Instant::now();
        let dt = self
            .last_avatar_rig_step
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / 60.0);
        self.last_avatar_rig_step = Some(now);
        self.last_avatar_rig_dt = dt;

        self.avatar_rig_pool.begin_frame();
        self.avatar_ik_pool.begin_frame();

        let local_root = self.shared.local_user_root();
        if local_root != LOCAL_USER_ROOT_UNSET {
            if let Some(xr) = self.shared.local_xr_avatar_anchors() {
                let root_rot = self.shared.user_root_pose().rotation();
                let ik_in = crate::scene::avatar_rig::derive_local_xr_ik_input(&xr, root_rot);
                let _ = self
                    .avatar_ik_pool
                    .upsert_and_solve(local_root, true, &ik_in, dt);
                let _ = self
                    .avatar_rig_pool
                    .upsert_and_step(local_root, true, xr.input, dt);
            } else {
                let user_scale = self.shared.user_scale_uniform();
                let eye =
                    crate::scene::desktop_display_eye(self.shared.user_root_pose(), user_scale);
                let look = self.look();
                if let Some(ik_in) =
                    crate::scene::avatar_rig::derive_local_desktop_ik_input(eye, look, user_scale)
                {
                    let _ = self
                        .avatar_ik_pool
                        .upsert_and_solve(local_root, true, &ik_in, dt);
                }
                if let Some(input) = crate::scene::avatar_rig::derive_local_desktop_avatar_anchors(
                    eye, look, user_scale,
                ) {
                    let _ = self
                        .avatar_rig_pool
                        .upsert_and_step(local_root, true, input, dt);
                }
            }
        }

        for &(id, pose) in &self.draw_cache.remote_poses {
            let (display, _) = self.shared.display_pose_for_draw(id, pose);
            if let Some(ik_in) = crate::scene::avatar_rig::derive_remote_ik_input(display) {
                let _ = self.avatar_ik_pool.upsert_and_solve(id, false, &ik_in, dt);
            }
            if let Some(input) = crate::scene::avatar_rig::derive_remote_avatar_anchors(display) {
                let _ = self.avatar_rig_pool.upsert_and_step(id, false, input, dt);
            }
        }

        let _ = self.avatar_ik_pool.prune_unseen();
        let _ = self.avatar_rig_pool.prune_unseen();
        crate::scene::avatar_rig::collect_bone_segments(
            &self.avatar_rig_pool,
            &mut self.draw_cache.avatar_bone_segments,
        );
    }

    fn rebuild_draw_bind_groups(&mut self) {
        self.draw_uniforms.rebuild_bind_group(
            &self.device,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );
        self.mirror
            .rebuild_draw_bind_group(&self.device, &self.draw_bgl, &self.epoch_buffers.out);
    }

    /// Resolve draw uniforms: epoch pack when mirrored, else CPU `EntityPose` model.
    #[allow(clippy::too_many_arguments)] // draw path packs epoch/owned flags with TRS
    pub(super) fn draw_uniforms_for(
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

    /// Once-per-frame GPU sync shared by Desktop, OpenXR, and the XR emulator (s-1215).
    ///
    /// Dispatches Epoch interpolate into `encoder`, then applies material / light / Dual-AST
    /// state from the frozen [`crate::spatial_lens::FrameViewPair`]. Call before
    /// [`Self::draw_world`]. XR still submits Epoch separately from each eye (stereo
    /// `draw_world` must not share a submit).
    pub fn sync_frame_start(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &crate::spatial_lens::FrameViewPair,
    ) {
        self.sync_epoch_gpu(encoder);
        self.apply_frame_material_light(frame);
    }

    /// Apply Per-Entity Material / Light parameters from the frozen per-frame [`FrameViewPair`]
    /// to GPU buffers (S7 / S18).
    ///
    /// Material table rebuild & upload is skipped when the scene generation is unchanged.
    /// Updates GPU uniform/storage buffers via `queue.write_buffer` only (no PSO rebuild).
    pub fn apply_frame_material_light(&mut self, frame: &crate::spatial_lens::FrameViewPair) {
        self.apply_frame_material_light_with_overlay(frame, None, None);
    }

    /// Drain background-decoded `Texture2D` RGBA8 buffers into [`Self::texture_cache`] at frame
    /// start on the render thread without re-decoding (s-1102).
    ///
    /// Advancing [`crate::material::GpuTextureCache::generation`] automatically invalidates
    /// [`Self::toon_bg_cache`] and refreshes [`Self::dual_ast_bindings`] in the same frame.
    pub fn apply_pending_texture_uploads(&mut self) {
        let polled = self.shared.poll_pending_texture_uploads(
            &mut self.last_texture_clear_epoch,
            &mut self.last_texture_upload_seq,
        );
        if polled.clear_gpu_cache {
            self.texture_cache.clear();
        }
        for (key, decoded) in polled.uploads {
            if let Err(err) =
                self.texture_cache
                    .insert_decoded_rgba(&self.device, &self.queue, key, &decoded)
            {
                log::warn!(
                    "Texture2D GPU upload rejected ({err}); keeping 1x1 fallback ({:?})",
                    key.color_space
                );
            }
        }
    }

    /// Same as [`Self::apply_frame_material_light`], also folding uncommitted `pending` / `draft`
    /// material edits for 0-latency local preview (S18).
    pub fn apply_frame_material_light_with_overlay(
        &mut self,
        frame: &crate::spatial_lens::FrameViewPair,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) {
        self.apply_pending_texture_uploads();

        let ov = self.shared.volatile_visual_overrides.snapshot();
        let emissive_ov = Some((ov.emissive_rev, &ov.material_emissive));
        let light_ov = Some(&ov.light_intensity);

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
        #[cfg(all(test, feature = "headless-gpu-tests"))]
        {
            self.last_packed_punctual_count = lights.punctual_count();
            self.last_packed_dir_color = lights.world().dir_color_intensity;
        }

        self.sync_dual_ast_gpu_state();
    }
}
