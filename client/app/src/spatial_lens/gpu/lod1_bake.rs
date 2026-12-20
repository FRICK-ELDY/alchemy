//! LOD1 panel bake pool, mip-chain generation, and panel-local bake projection (x0104).
//!
//! Guarantees: rebakes only on LOD1 entry or `dimensions` change (never on prim-only dirty);
//! bake uniforms use dedicated `bake_frame_buf` indexed by pool slot (not `storage_index`);
//! singular/non-finite panel poses are rejected before GPU write.
//! Non-guarantees: hard capacity beyond [`BAKE_POOL`] concurrent LOD1 panels (round-robin steal).

use glam::Mat4;

use super::super::prim::GpuPanelHeader;
use super::atlas::{make_lod1_bind_group, make_mip_bind_group};
use super::pipeline::SpatialLensGpu;
use super::pipeline_builders::{
    BakeSlot, FrameUniforms, BAKE_FORMAT, FRAME_DYNAMIC_ALIGN, FRAME_UNIFORM_SIZE,
};

/// Concurrent LOD1 bake RT slots. Beyond this, steal round-robins (flicker possible).
pub(super) const BAKE_POOL: usize = 4;
pub(super) const BAKE_MAX_EDGE: u32 = 512;
/// Reject near-singular panel poses for bake (avoid NaN VP polluting the slot).
const BAKE_INV_DET_EPS: f32 = 1e-8;

/// True when LOD1 content must be rebaked (enter or `dimensions` change).
///
/// Intentionally **ignores** prim-only dirty (DirectNumber freeze). Callers must not
/// OR this with `prims_dirty`.
#[inline]
pub(super) fn lod1_should_rebake(
    prev_lod: u32,
    old_dimensions: Option<[f32; 4]>,
    new_header: &GpuPanelHeader,
) -> bool {
    if new_header.lod_level != 1 {
        return false;
    }
    let entered = prev_lod != 1;
    let dims_changed = old_dimensions.is_some_and(|d| d != new_header.dimensions);
    entered || dims_changed
}

/// Dynamic offset into `bake_frame_buf` for a pool slot (never `storage_index`).
#[inline]
pub(super) fn bake_frame_dynamic_offset(slot_i: usize) -> u32 {
    (slot_i as u32) * (FRAME_DYNAMIC_ALIGN as u32)
}

/// Panel-local ortho × inverse world — bake pass `view_proj` (independent of camera).
///
/// Guarantees: `bake_vp * world * board_local` maps panel meters into NDC for the RT.
/// Must be written to `bake_frame_buf`, never display `frame_buf`.
/// Returns `None` when `world_matrix` is singular / non-finite (skip bake; no NaN write).
#[inline]
pub(super) fn bake_view_proj(header: &GpuPanelHeader) -> Option<Mat4> {
    let world = Mat4::from_cols_array_2d(&header.world_matrix);
    if !world.is_finite() {
        return None;
    }
    let det = world.determinant();
    if !det.is_finite() || det.abs() < BAKE_INV_DET_EPS {
        return None;
    }
    let inv = world.inverse();
    if !inv.is_finite() {
        return None;
    }
    let w_m = header.dimensions[2].max(1e-4);
    let h_m = header.dimensions[3].max(1e-4);
    let ortho = Mat4::orthographic_rh(-0.5 * w_m, 0.5 * w_m, -0.5 * h_m, 0.5 * h_m, -1.0, 1.0);
    let vp = ortho * inv;
    if !vp.is_finite() {
        return None;
    }
    Some(vp)
}

impl SpatialLensGpu {
    pub(super) fn mark_bake_dirty(&mut self, storage_index: u32) {
        for slot in &mut self.bake_slots {
            if slot.assigned == Some(storage_index) {
                slot.needs_bake = true;
                slot.valid = false;
                return;
            }
        }
        // No slot yet — allocate on draw; flag via unassigned needs handled in ensure_bake.
    }

    pub(super) fn release_bake_for_panel(&mut self, storage_index: u32) {
        for slot in &mut self.bake_slots {
            if slot.assigned == Some(storage_index) {
                slot.assigned = None;
                slot.valid = false;
                slot.needs_bake = false;
            }
        }
    }

    pub(super) fn sync_panel_bake_slots(&mut self) {
        for panel in &mut self.panels {
            panel.bake_slot = self
                .bake_slots
                .iter()
                .enumerate()
                .find(|(_, s)| s.assigned == Some(panel.storage_index) && s.valid)
                .map(|(i, _)| i as u8);
        }
    }

    pub(super) fn create_bake_slot(&self, device: &wgpu::Device, size: u32) -> BakeSlot {
        let size = size.max(1).next_power_of_two().clamp(1, BAKE_MAX_EDGE);
        let mip_count = size.ilog2() + 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("spatial-lens-lod1-bake"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: BAKE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let sample_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mip0_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("spatial-lens-bake-mip0"),
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let mut mip_views = Vec::with_capacity(mip_count as usize);
        for level in 0..mip_count {
            mip_views.push(texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("spatial-lens-bake-mip"),
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            }));
        }
        let mut mip_blit_bgs = Vec::with_capacity(mip_count.saturating_sub(1) as usize);
        for level in 0..mip_count.saturating_sub(1) {
            mip_blit_bgs.push(make_mip_bind_group(
                device,
                &self.mip_bgl,
                &mip_views[level as usize],
                &self.bake_samp,
            ));
        }
        let display_bind_group = make_lod1_bind_group(
            device,
            &self.lod1_bgl,
            &self.frame_buf,
            &self.panel_buf,
            &sample_view,
            &self.bake_samp,
        );
        BakeSlot {
            texture,
            sample_view,
            mip0_view,
            mip_views,
            mip_blit_bgs,
            display_bind_group,
            size,
            assigned: None,
            valid: false,
            needs_bake: false,
        }
    }

    pub(super) fn rebuild_bake_display_bg(&mut self, device: &wgpu::Device, slot_i: usize) {
        let sample_view = self.bake_slots[slot_i].sample_view.clone();
        self.bake_slots[slot_i].display_bind_group = make_lod1_bind_group(
            device,
            &self.lod1_bgl,
            &self.frame_buf,
            &self.panel_buf,
            &sample_view,
            &self.bake_samp,
        );
    }

    fn alloc_bake_slot(&mut self, storage_index: u32) -> Option<usize> {
        for (i, slot) in self.bake_slots.iter_mut().enumerate() {
            if slot.assigned == Some(storage_index) {
                return Some(i);
            }
        }
        for (i, slot) in self.bake_slots.iter_mut().enumerate() {
            if slot.assigned.is_none() {
                slot.assigned = Some(storage_index);
                slot.valid = false;
                slot.needs_bake = true;
                return Some(i);
            }
        }
        // Pool exhausted: round-robin steal (avoid always thrashing slot 0).
        if self.bake_slots.is_empty() {
            return None;
        }
        let i = self.bake_steal_cursor % self.bake_slots.len();
        self.bake_steal_cursor = self.bake_steal_cursor.wrapping_add(1);
        let slot = &mut self.bake_slots[i];
        slot.assigned = Some(storage_index);
        slot.valid = false;
        slot.needs_bake = true;
        Some(i)
    }

    pub(super) fn ensure_and_bake_panel(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        panel_i: usize,
    ) {
        let storage_index = self.panels[panel_i].storage_index;
        let header = match self.last_headers.get(storage_index as usize) {
            Some(h) => *h,
            None => return,
        };
        let Some(slot_i) = self.alloc_bake_slot(storage_index) else {
            return;
        };
        let needs = {
            let slot = &self.bake_slots[slot_i];
            !slot.valid || slot.needs_bake
        };
        if !needs {
            return;
        }
        let prim_count = header.prim_count;
        if prim_count == 0 {
            return;
        }

        // Dedicated bake UBO slot (= pool index), never the display frame_buf.
        let Some(bake_vp) = bake_view_proj(&header) else {
            // Singular / non-finite pose — keep needs_bake, skip encode (direct fallback).
            return;
        };
        let uniforms = FrameUniforms {
            view_proj: bake_vp.to_cols_array_2d(),
            panel_index: storage_index,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        };
        let dyn_off = bake_frame_dynamic_offset(slot_i);
        let off = dyn_off as usize;
        if self.bake_frame_staging.len() < off + FRAME_UNIFORM_SIZE as usize {
            self.bake_frame_staging
                .resize(BAKE_POOL * FRAME_DYNAMIC_ALIGN as usize, 0);
        }
        self.bake_frame_staging[off..off + FRAME_UNIFORM_SIZE as usize]
            .copy_from_slice(bytemuck::bytes_of(&uniforms));
        queue.write_buffer(
            &self.bake_frame_buf,
            off as u64,
            &self.bake_frame_staging[off..off + FRAME_UNIFORM_SIZE as usize],
        );
        {
            let mip0 = &self.bake_slots[slot_i].mip0_view;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spatial-lens-lod1-bake"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: mip0,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.bake_pipeline);
            pass.set_bind_group(0, &self.bake_bind_group, &[dyn_off]);
            pass.draw(0..6, 0..prim_count);
        }
        self.generate_bake_mips(encoder, slot_i);
        self.bake_slots[slot_i].valid = true;
        self.bake_slots[slot_i].needs_bake = false;
    }

    fn generate_bake_mips(&self, encoder: &mut wgpu::CommandEncoder, slot_i: usize) {
        let slot = &self.bake_slots[slot_i];
        for level in 1..slot.mip_views.len() {
            let bg = &slot.mip_blit_bgs[level - 1];
            let dst = &slot.mip_views[level];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spatial-lens-mip-blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.mip_blit_pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}
