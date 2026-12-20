//! Back-to-front view-Z panel sorting and composite render pass encoding.
//!
//! Guarantees: world panels sort back-to-front by view-space Z for premultiplied alpha;
//! screen-space overrides draw last in ascending `storage_index` order without depth seals;
//! world panels emit color then depth shell and skip empty LOD0 panels.
//! Non-guarantees: Early-Z culling between translucent panels or XR multi-eye UBO split.

use glam::{Mat4, Vec3};

use super::pipeline::SpatialLensGpu;
use super::pipeline_builders::{FrameUniforms, PanelDraw, FRAME_DYNAMIC_ALIGN, FRAME_UNIFORM_SIZE};

/// View-space Z of a world point (camera looks down −Z; more negative = farther).
#[inline]
pub(super) fn view_space_z(view: Mat4, world_pos: [f32; 3]) -> f32 {
    (view * Vec3::from_array(world_pos).extend(1.0)).z
}

/// Sort `order` (indices into `panels`) back-to-front by view-space Z (far / more-negative first).
/// `screen_by_storage[storage_index]` marks Desktop screen-space panels (sort as nearest;
/// multiple screen-space panels sort explicitly by ascending `storage_index` so static → HUD).
pub(super) fn sort_back_to_front_view_z(
    view: Mat4,
    panels: &[PanelDraw],
    order: &mut [usize],
    screen_by_storage: &[bool],
) {
    order.sort_by(|&a, &b| {
        let a_screen = screen_by_storage
            .get(panels[a].storage_index as usize)
            .copied()
            .unwrap_or(false);
        let b_screen = screen_by_storage
            .get(panels[b].storage_index as usize)
            .copied()
            .unwrap_or(false);
        match (a_screen, b_screen) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (true, true) => panels[a].storage_index.cmp(&panels[b].storage_index),
            (false, false) => {
                let za = view_space_z(view, panels[a].world_pos);
                let zb = view_space_z(view, panels[b].world_pos);
                za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
            }
        }
    });
}

impl SpatialLensGpu {
    pub fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
    ) {
        self.draw_with_overrides(
            encoder,
            queue,
            color_view,
            depth_view,
            view,
            proj,
            &[],
            None,
        );
    }

    /// Same as [`Self::draw`], with per-panel `view_proj` overrides (Desktop screen-space · x00fa)
    /// and an optional offscreen surface-cache composite panel (`surface_cache_panel`, #574).
    ///
    /// `panel_view_proj` entries are `(storage_index, view_proj)`. Overridden panels sort as
    /// nearest so they composite above world Spatial Lens boards in the same pass.
    #[allow(clippy::too_many_arguments)] // mirrors `draw` + overrides slice; keep call sites flat
    pub fn draw_with_overrides(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
        panel_view_proj: &[(u32, Mat4)],
        surface_cache_panel: Option<u32>,
    ) {
        if self.panels.is_empty() {
            return;
        }

        self.draw_order.clear();
        self.draw_order.extend(0..self.panels.len());

        let default_vp = proj * view;
        let max_storage = self
            .panels
            .iter()
            .map(|p| p.storage_index as usize + 1)
            .max()
            .unwrap_or(0)
            .max(
                panel_view_proj
                    .iter()
                    .map(|(i, _)| *i as usize + 1)
                    .max()
                    .unwrap_or(0),
            );
        // Dense by storage_index — O(1) lookup; scratch reused (F2 dirty spirit · x00fa).
        self.vp_by_storage.clear();
        self.vp_by_storage.resize(max_storage, default_vp);
        self.screen_by_storage.clear();
        self.screen_by_storage.resize(max_storage, false);
        for &(idx, m) in panel_view_proj {
            let i = idx as usize;
            if i < self.vp_by_storage.len() {
                self.vp_by_storage[i] = m;
                self.screen_by_storage[i] = true;
            }
        }
        sort_back_to_front_view_z(
            view,
            &self.panels,
            &mut self.draw_order,
            &self.screen_by_storage,
        );

        // LOD1 bake passes before the composite pass (enter / dims dirty only · x0104).
        self.lod1_scratch.clear();
        for (i, p) in self.panels.iter().enumerate() {
            if p.lod_level == 1 && p.prim_count > 0 {
                self.lod1_scratch.push(i);
            }
        }
        // Index list copied so bake can mutably borrow self.
        let lod1_n = self.lod1_scratch.len();
        for j in 0..lod1_n {
            let pi = self.lod1_scratch[j];
            self.ensure_and_bake_panel(encoder, queue, pi);
        }
        self.sync_panel_bake_slots();

        let staging_len = self.panels.len() * FRAME_DYNAMIC_ALIGN as usize;
        self.frame_staging.resize(staging_len, 0);
        // Slots are densely 0..n-1; each write overwrites the used 80B — no full clear.
        for panel in &self.panels {
            let vp = self
                .vp_by_storage
                .get(panel.storage_index as usize)
                .copied()
                .unwrap_or(default_vp);
            let uniforms = FrameUniforms {
                view_proj: vp.to_cols_array_2d(),
                panel_index: panel.storage_index,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let off = panel.storage_index as usize * FRAME_DYNAMIC_ALIGN as usize;
            self.frame_staging[off..off + FRAME_UNIFORM_SIZE as usize]
                .copy_from_slice(bytemuck::bytes_of(&uniforms));
        }
        queue.write_buffer(&self.frame_buf, 0, &self.frame_staging);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("spatial-lens-panels"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        for &di in &self.draw_order {
            let panel = self.panels[di];
            let uses_surface_cache = surface_cache_panel == Some(panel.storage_index)
                && self.surface_cache.as_ref().is_some_and(|s| s.key.is_some());
            if !uses_surface_cache && !panel.draws_color() {
                // Empty LOD0: no color and no depth shell (avoid invisible world occluders).
                continue;
            }
            let dyn_off = panel.storage_index * (FRAME_DYNAMIC_ALIGN as u32);

            if uses_surface_cache {
                if let Some(slot) = &self.surface_cache {
                    pass.set_bind_group(0, &slot.display_bind_group, &[dyn_off]);
                    pass.set_pipeline(&self.lod1_pipeline);
                    pass.draw(0..6, 0..1);
                }
            } else if panel.lod_level >= 2 {
                pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                pass.set_pipeline(&self.lod2_pipeline);
                pass.draw(0..6, 0..1);
            } else if panel.lod_level == 1 {
                if let Some(slot_i) = panel.bake_slot {
                    let bg = &self.bake_slots[slot_i as usize].display_bind_group;
                    pass.set_bind_group(0, bg, &[dyn_off]);
                    pass.set_pipeline(&self.lod1_pipeline);
                    pass.draw(0..6, 0..1);
                } else if panel.prim_count > 0 {
                    // Bake failed to assign — fall back to direct prims.
                    pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                    pass.set_pipeline(&self.color_pipeline);
                    pass.draw(0..6, 0..panel.prim_count);
                } else {
                    continue;
                }
            } else {
                pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                pass.set_pipeline(&self.color_pipeline);
                pass.draw(0..6, 0..panel.prim_count);
            }

            // Seal this panel's depth before the next (nearer) panel's color. Does not buy
            // translucent FS Early-Z under BTF; it keeps the depth buffer consistent (§3.1).
            // Screen-space 2D overlays (Desktop Dash) composite last over the scene and need
            // no depth seal (#574).
            let is_screen = self
                .screen_by_storage
                .get(panel.storage_index as usize)
                .copied()
                .unwrap_or(false);
            if !is_screen {
                pass.set_bind_group(0, &self.bind_group, &[dyn_off]);
                pass.set_pipeline(&self.depth_pipeline);
                pass.draw(0..6, 0..1);
            }
        }
    }
}
