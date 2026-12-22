//! Offscreen 1:1 sRGB-matched panel surface cache (#574).
//!
//! Guarantees: clean frames return immediately without touching GPU buffers or render passes;
//! invalid/empty inputs clear the cached key so stale frames can never be composited;
//! bake buffers are isolated from main-pass upload buffers.
//! Non-guarantees: multi-panel surface cache pool (single slot for Desktop Dash static layer).

use glam::Mat4;

use super::super::prim::{GpuPanelHeader, GpuUiPrim};
use super::atlas::{
    empty_storage, empty_uniform, make_bind_group, make_lod1_bind_group, AtlasBind,
};
use super::lod1_bake::bake_view_proj;
use super::pipeline::SpatialLensGpu;
use super::pipeline_builders::{FrameUniforms, SurfaceCacheSlot, FRAME_DYNAMIC_ALIGN};

/// Max edge for 1:1 physical-pixel surface cache textures (#574).
pub const SURFACE_CACHE_MAX_EDGE: u32 = 4096;

/// Cache identity for an offscreen panel surface texture (#574).
///
/// Generic over content — `SpatialLensGpu` owns texture allocation, baking, and
/// compositing without knowing what UI lives inside the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceCacheKey {
    pub content_id: u64,
    pub epoch_a: u64,
    pub epoch_b: u64,
    pub width: u32,
    pub height: u32,
}

/// Clamp surface cache dimensions to `[1, SURFACE_CACHE_MAX_EDGE]`; `0` in either axis is rejected.
#[inline]
pub fn clamp_surface_cache_dims(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    Some((
        width.min(SURFACE_CACHE_MAX_EDGE),
        height.min(SURFACE_CACHE_MAX_EDGE),
    ))
}

/// Pure cache-hit predicate for [`SpatialLensGpu::surface_cache_matches`] (unit-testable headless).
#[inline]
pub fn surface_cache_slot_matches(
    cached: Option<(SurfaceCacheKey, u32, u32)>,
    key: SurfaceCacheKey,
) -> bool {
    let Some((w, h)) = clamp_surface_cache_dims(key.width, key.height) else {
        return false;
    };
    cached.is_some_and(|(k, cw, ch)| k == key && cw == w && ch == h)
}

impl SpatialLensGpu {
    /// True when the offscreen surface cache already holds an up-to-date bake for `key` (#574).
    #[inline]
    pub fn surface_cache_matches(&self, key: SurfaceCacheKey) -> bool {
        surface_cache_slot_matches(
            self.surface_cache
                .as_ref()
                .and_then(|s| s.key.map(|k| (k, s.width, s.height))),
            key,
        )
    }

    /// Bake `prims` into the sRGB-matched offscreen surface cache if `key` is dirty (#574).
    ///
    /// Clean frames return `true` immediately without touching GPU buffers or render passes.
    /// The bake uses isolated storage/uniform buffers so main-pass `upload` never needs to
    /// copy or compare these prims on clean frames.
    /// Any failure or empty-prim input invalidates any previously cached key so stale frames
    /// can never be composited.
    pub fn ensure_surface_cache(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        header: &GpuPanelHeader,
        prims: &[GpuUiPrim],
        key: SurfaceCacheKey,
    ) -> bool {
        let Some((w, h)) = clamp_surface_cache_dims(key.width, key.height) else {
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.key = None;
            }
            return false;
        };
        if prims.is_empty() {
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.key = None;
            }
            return false;
        }
        if self.surface_cache_matches(key) {
            return true;
        }
        let prim_count = prims.len() as u64;

        let need_new_tex = self
            .surface_cache
            .as_ref()
            .is_none_or(|s| s.width != w || s.height != h);
        if need_new_tex {
            let slot = self.create_surface_cache_slot(device, w, h, prim_count.max(512));
            self.surface_cache = Some(slot);
        } else if let Some(slot) = self.surface_cache.as_mut() {
            if prim_count > slot.bake_prim_cap {
                slot.bake_prim_cap = prim_count.next_power_of_two();
                slot.bake_prim_buf = empty_storage(
                    device,
                    "spatial-lens-surface-cache-prims",
                    slot.bake_prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
                );
                let atlas = AtlasBind {
                    msdf_view: &self.msdf_view,
                    msdf_samp: &self.msdf_samp,
                    raster_view: &self.raster_view,
                    tier2_view: &self.tier2_view,
                    tier2_dash_view: &self.tier2_dash_view,
                    thumbnail_view: &self.thumbnail_view,
                };
                slot.bake_bind_group = make_bind_group(
                    device,
                    &self.bind_group_layout,
                    &slot.bake_frame_buf,
                    &slot.bake_panel_buf,
                    &slot.bake_prim_buf,
                    atlas,
                );
            }
        }

        let bake_header = GpuPanelHeader {
            world_matrix: Mat4::IDENTITY.to_cols_array_2d(),
            dimensions: header.dimensions,
            prim_start_index: 0,
            prim_count: prims.len() as u32,
            lod_level: 0,
            _pad: 0,
        };
        let Some(bake_vp) = bake_view_proj(&bake_header) else {
            if let Some(slot) = self.surface_cache.as_mut() {
                slot.key = None;
            }
            return false;
        };
        let uniforms = FrameUniforms {
            view_proj: bake_vp.to_cols_array_2d(),
            panel_index: 0,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        };

        let Some(slot) = self.surface_cache.as_mut() else {
            return false;
        };
        queue.write_buffer(&slot.bake_panel_buf, 0, bytemuck::bytes_of(&bake_header));
        queue.write_buffer(&slot.bake_prim_buf, 0, bytemuck::cast_slice(prims));
        queue.write_buffer(&slot.bake_frame_buf, 0, bytemuck::bytes_of(&uniforms));

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spatial-lens-surface-cache-bake"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &slot.mip0_view,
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
            pass.set_pipeline(&self.surface_bake_pipeline);
            pass.set_bind_group(0, &slot.bake_bind_group, &[0]);
            pass.draw(0..6, 0..prims.len() as u32);
        }
        slot.key = Some(key);
        true
    }

    fn create_surface_cache_slot(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        min_prim_cap: u64,
    ) -> SurfaceCacheSlot {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("spatial-lens-surface-cache"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.surface_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let sample_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mip0_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("spatial-lens-surface-cache-mip0"),
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let bake_prim_cap = min_prim_cap.max(1).next_power_of_two();
        let bake_frame_buf = empty_uniform(
            device,
            "spatial-lens-surface-cache-frame",
            FRAME_DYNAMIC_ALIGN,
        );
        let bake_panel_buf = empty_storage(
            device,
            "spatial-lens-surface-cache-panel",
            std::mem::size_of::<GpuPanelHeader>() as u64,
        );
        let bake_prim_buf = empty_storage(
            device,
            "spatial-lens-surface-cache-prims",
            bake_prim_cap * std::mem::size_of::<GpuUiPrim>() as u64,
        );
        let atlas = AtlasBind {
            msdf_view: &self.msdf_view,
            msdf_samp: &self.msdf_samp,
            raster_view: &self.raster_view,
            tier2_view: &self.tier2_view,
            tier2_dash_view: &self.tier2_dash_view,
            thumbnail_view: &self.thumbnail_view,
        };
        let bake_bind_group = make_bind_group(
            device,
            &self.bind_group_layout,
            &bake_frame_buf,
            &bake_panel_buf,
            &bake_prim_buf,
            atlas,
        );
        let display_bind_group = make_lod1_bind_group(
            device,
            &self.lod1_bgl,
            &self.frame_buf,
            &self.panel_buf,
            &sample_view,
            &self.bake_samp,
        );
        SurfaceCacheSlot {
            texture,
            sample_view,
            mip0_view,
            bake_frame_buf,
            bake_panel_buf,
            bake_prim_buf,
            bake_prim_cap,
            bake_bind_group,
            display_bind_group,
            width,
            height,
            key: None,
        }
    }
}
