//! GPU buffer upload (dirty gate / partial prim runs), capacity growth, and Tier-2 atlas updates.
//!
//! Guarantees: unchanged frames skip `write_buffer`; storage/frame buffer growth rebuilds
//! bind groups and forces a full rewrite so blank GPU buffers are never drawn.
//! Non-guarantees: partial header runs (headers are full-write only) or LOD1 bake rendering.

use alchemy_ui_text::Tier2DirtyRect;

use super::super::prim::{GpuPanelHeader, GpuUiPrim};
use super::atlas::{
    empty_storage, empty_uniform, make_bind_group, make_lod1_bind_group, AtlasBind, Tier2GpuSlot,
};
use super::lod1_bake::lod1_should_rebake;
use super::pipeline::SpatialLensGpu;
use super::pipeline_builders::{PanelDraw, FRAME_DYNAMIC_ALIGN};
use super::upload_plan::{decide_upload, PrimUploadPlan, UploadReport};

impl SpatialLensGpu {
    /// Upload panel headers + prims with dirty gate / partial prim runs (x00f8 S4).
    ///
    /// Unchanged buffers skip `write_buffer` (GPU transfer zero). Headers are
    /// **full-buffer only** (no Header partial runs) — head-lock pose usually
    /// changes every frame; world-fixed-only Header run-split is not in scope.
    /// Cap growth rebuilds GPU storage → forced full rewrite that frame.
    ///
    /// CPU mirrors (`last_*`) and `panels` update only when the corresponding
    /// buffer changed — identical Skip frames do **not** re-`extend` the mirrors
    /// (GPU gate does not claim zero CPU alloc on Skip; it avoids redundant copies).
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        headers: &[GpuPanelHeader],
        prims: &[GpuUiPrim],
    ) -> UploadReport {
        let caps_rebuilt = self.ensure_caps(device, headers.len() as u64, prims.len() as u64);
        if caps_rebuilt {
            // New GPU buffers are empty — ignore CPU mirror equality this frame.
            self.last_headers.clear();
            self.last_prims.clear();
        }

        let headers_changed = caps_rebuilt || self.last_headers.as_slice() != headers;
        let (report, plan) = decide_upload(
            &self.last_headers,
            &self.last_prims,
            headers,
            prims,
            caps_rebuilt,
        );

        if report.headers_written {
            queue.write_buffer(&self.panel_buf, 0, bytemuck::cast_slice(headers));
        }

        let prim_stride = std::mem::size_of::<GpuUiPrim>() as u64;
        match &plan {
            PrimUploadPlan::Skip => {}
            PrimUploadPlan::Full => {
                if !prims.is_empty() {
                    queue.write_buffer(&self.prim_buf, 0, bytemuck::cast_slice(prims));
                }
            }
            PrimUploadPlan::Partial(runs) => {
                for &(start, count) in runs {
                    let byte_off = prim_stride * u64::from(start);
                    let slice = &prims[start as usize..(start + count) as usize];
                    queue.write_buffer(&self.prim_buf, byte_off, bytemuck::cast_slice(slice));
                }
            }
        }

        let prims_dirty = !matches!(plan, PrimUploadPlan::Skip);

        // LOD1 bake dirty **before** overwriting last_headers (need old dimensions).
        // Policy: rebake on enter LOD1 or `dimensions` change only — NOT on prims_dirty
        // (DirectNumber freeze; avoids mid-distance hitch · x0104 review).
        if headers_changed {
            self.last_lod_by_storage
                .resize(headers.len().max(self.last_lod_by_storage.len()), 0);
            for (i, h) in headers.iter().enumerate() {
                let prev = self.last_lod_by_storage.get(i).copied().unwrap_or(0);
                let old_dims = self.last_headers.get(i).map(|old| old.dimensions);
                if lod1_should_rebake(prev, old_dims, h) {
                    self.mark_bake_dirty(i as u32);
                }
                if h.lod_level != 1 {
                    self.release_bake_for_panel(i as u32);
                }
                self.last_lod_by_storage[i] = h.lod_level;
            }
        }

        if headers_changed {
            self.last_headers.clear();
            self.last_headers.extend_from_slice(headers);
            self.panels.clear();
            self.panels.extend(headers.iter().enumerate().map(|(i, h)| {
                let t = h.world_matrix[3];
                PanelDraw {
                    storage_index: i as u32,
                    lod_level: h.lod_level,
                    prim_count: h.prim_count,
                    world_pos: [t[0], t[1], t[2]],
                    bake_slot: None,
                }
            }));
            self.sync_panel_bake_slots();
        }
        if prims_dirty {
            self.last_prims.clear();
            self.last_prims.extend_from_slice(prims);
        }
        report
    }

    /// Returns `true` when storage / frame buffers were reallocated (forces full rewrite).
    fn ensure_caps(&mut self, device: &wgpu::Device, panels: u64, prims: u64) -> bool {
        let panels = panels.max(1);
        let prims = prims.max(1);
        let mut rebuilt = false;
        if panels > self.panel_cap {
            self.panel_cap = panels.next_power_of_two();
            self.panel_buf = empty_storage(
                device,
                "spatial-lens-panels",
                self.panel_cap * std::mem::size_of::<GpuPanelHeader>() as u64,
            );
            rebuilt = true;
        }
        if prims > self.prim_cap {
            self.prim_cap = prims.next_power_of_two();
            self.prim_buf = empty_storage(
                device,
                "spatial-lens-prims",
                self.prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
            );
            rebuilt = true;
        }
        if panels > self.frame_slot_cap {
            self.frame_slot_cap = panels.next_power_of_two();
            self.frame_buf = empty_uniform(
                device,
                "spatial-lens-frame",
                self.frame_slot_cap * FRAME_DYNAMIC_ALIGN,
            );
            rebuilt = true;
        }
        if rebuilt {
            let atlas = AtlasBind {
                msdf_view: &self.msdf_view,
                msdf_samp: &self.msdf_samp,
                raster_view: &self.raster_view,
                tier2_view: &self.tier2_view,
                tier2_dash_view: &self.tier2_dash_view,
                thumbnail_view: &self.thumbnail_view,
            };
            self.bind_group = make_bind_group(
                device,
                &self.bind_group_layout,
                &self.frame_buf,
                &self.panel_buf,
                &self.prim_buf,
                atlas,
            );
            self.bake_bind_group = make_bind_group(
                device,
                &self.bind_group_layout,
                &self.bake_frame_buf,
                &self.panel_buf,
                &self.prim_buf,
                atlas,
            );
            // LOD1 / surface cache display BGs reference frame/panel buffers.
            for i in 0..self.bake_slots.len() {
                self.rebuild_bake_display_bg(device, i);
            }
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.display_bind_group = make_lod1_bind_group(
                    device,
                    &self.lod1_bgl,
                    &self.frame_buf,
                    &self.panel_buf,
                    &slot.sample_view,
                    &self.bake_samp,
                );
            }
        }
        rebuilt
    }

    /// Upload Tier2 dirty patches (R8) from [`alchemy_ui_text::Tier2Atlas::take_dirty`].
    pub fn upload_tier2_dirty(
        &self,
        queue: &wgpu::Queue,
        dirty: &[Tier2DirtyRect],
        slot: Tier2GpuSlot,
    ) {
        let texture = match slot {
            Tier2GpuSlot::Boards => &self.tier2_tex,
            Tier2GpuSlot::Dash => &self.tier2_dash_tex,
        };
        for d in dirty {
            if d.w == 0 || d.h == 0 || d.bytes.len() < (d.w * d.h) as usize {
                continue;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: d.x,
                        y: d.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &d.bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(d.w),
                    rows_per_image: Some(d.h),
                },
                wgpu::Extent3d {
                    width: d.w,
                    height: d.h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Zero-clear the entire RGBA8 catalog thumbnail atlas on logout / operator switch (s-992).
    pub fn clear_thumbnail_atlas(&self, queue: &wgpu::Queue) {
        let size = super::atlas::THUMBNAIL_ATLAS_SIZE;
        let zeros = vec![0u8; (size * size * 4) as usize];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.thumbnail_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &zeros,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Upload dirty RGBA8 tiles into the catalog thumbnail atlas (s-992).
    pub fn upload_thumbnail_dirty(
        &self,
        queue: &wgpu::Queue,
        dirty: &[(u32, u32, u32, u32, &[u8])],
    ) {
        let atlas = super::atlas::THUMBNAIL_ATLAS_SIZE;
        for &(x, y, w, h, rgba) in dirty {
            if w == 0
                || h == 0
                || x.saturating_add(w) > atlas
                || y.saturating_add(h) > atlas
                || rgba.len() < (w as usize).saturating_mul(h as usize).saturating_mul(4)
            {
                continue;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.thumbnail_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}
