//! Planar mirror reflection render pass orchestration (`SceneGpu::render_mirror_pass`).
//!
//! Guarantees:
//! - Renders `AvatarsOnly` (skinned avatars with `LocalThirdPersonOrMirror` head-mask off,
//!   proxy avatar rigs, and remote presence cubes) into the bounded mirror RTT before the main
//!   `scene-pass`.
//! - Writes all reflection uniforms into `self.mirror.draw_uniforms` (physically isolated from
//!   main `self.draw_uniforms`) so one `CommandEncoder` safely carries both passes.
//! - Skips all world/static/procedural/mirror geometry so recursive mirror reflection is
//!   structurally impossible.

use glam::{Mat4, Vec3};

use super::super::draw_prepare::DrawPassKind;
use super::super::init::SceneGpu;
use super::super::uniform_pool::{sort_back_to_front_by_dist_sq, TransparentDrawGeometry};
use super::math::{mirror_clear_color, select_active_mirror, ActiveMirror};

impl SceneGpu {
    /// Select the nearest visible planar mirror (if any) and encode its offscreen
    /// `planar-mirror-pass`, returning the active mirror's entity id for the main pass.
    pub(in crate::scene::gpu) fn run_mirror_pass_if_active(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: Mat4,
        proj: Mat4,
        camera_pos: Vec3,
    ) -> Option<u32> {
        let active = select_active_mirror(
            &self.draw_cache.mirror_candidates,
            view,
            proj,
            camera_pos,
            self.mirror.viewport_dims,
        )?;
        self.render_mirror_pass(encoder, &active);
        Some(active.entity_id)
    }

    /// Encode the active mirror's reflective quad inside the main `scene-pass`.
    pub(in crate::scene::gpu) fn encode_active_mirror_surface<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
    ) -> bool {
        let (Some(uniform_offset), Some(mirror_bg)) = (
            self.draw_cache.active_mirror_draw,
            self.mirror.surface_bind_group(),
        ) else {
            return false;
        };
        pass.set_vertex_buffer(0, self.quad_vertex_buffer.slice(..));
        pass.set_index_buffer(self.quad_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_pipeline(&self.mirror.surface_pipeline);
        pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
        pass.set_bind_group(1, mirror_bg, &[]);
        pass.draw_indexed(0..self.quad_index_count, 0, 0..1);
        true
    }

    /// Prepare `AvatarsOnly` reflection draw lists into `self.mirror.draw_uniforms` and encode
    /// the offscreen `planar-mirror-pass` into `encoder`.
    fn render_mirror_pass(&mut self, encoder: &mut wgpu::CommandEncoder, active: &ActiveMirror) {
        self.mirror.ensure_rtt(
            &self.device,
            self.surface_format,
            active.rtt_width,
            active.rtt_height,
        );

        let view_proj = active.mirror_proj * active.mirror_view;
        let camera_pos = active.mirror_camera_pos;

        self.mirror.draw_uniforms.begin_pass();
        self.draw_cache.remote_draws.clear();
        self.draw_cache.avatar_rig_draws.clear();
        self.draw_cache.skinned_draws.clear();
        self.draw_cache.transparent_draws.clear();

        self.prepare_remote_draws(view_proj, camera_pos, DrawPassKind::Mirror);
        self.prepare_avatar_rig_draws(view_proj, camera_pos, DrawPassKind::Mirror);
        self.prepare_skinned_avatar_draws(view_proj, camera_pos, DrawPassKind::Mirror);

        sort_back_to_front_by_dist_sq(&mut self.draw_cache.transparent_draws, |d| d.dist_sq);

        self.mirror.draw_uniforms.upload(
            &self.device,
            &self.queue,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );

        let Some((color_view, depth_view)) = self.mirror.rtt_targets() else {
            return;
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("planar-mirror-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(mirror_clear_color(self.surface_format)),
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

        pass.set_bind_group(2, &self.frame_lights_gpu.bind_group, &[]);
        let mirror_uniform_bg = &self.mirror.draw_uniforms.bind_group;

        if !self.draw_cache.remote_draws.is_empty() || !self.draw_cache.avatar_rig_draws.is_empty()
        {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, &self.default_white_bg, &[0]);
            pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
            pass.set_index_buffer(self.box_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            let index_range = 0..self.box_index_count;
            for &uniform_offset in &self.draw_cache.remote_draws {
                pass.set_bind_group(0, mirror_uniform_bg, &[uniform_offset]);
                pass.draw_indexed(index_range.clone(), 0, 0..1);
            }
            for &uniform_offset in &self.draw_cache.avatar_rig_draws {
                pass.set_bind_group(0, mirror_uniform_bg, &[uniform_offset]);
                pass.draw_indexed(index_range.clone(), 0, 0..1);
            }
        }

        if !self.draw_cache.skinned_draws.is_empty() {
            self.encode_opaque_skinned_draws(&mut pass, mirror_uniform_bg, true);
        }

        for draw in &self.draw_cache.transparent_draws {
            if let TransparentDrawGeometry::SkinnedAvatar {
                entity_id,
                submesh_idx,
                params_offset,
            } = draw.geometry
            {
                self.encode_transparent_skinned_draw(
                    &mut pass,
                    mirror_uniform_bg,
                    true,
                    entity_id,
                    submesh_idx,
                    params_offset,
                    draw,
                );
            }
        }
    }
}
