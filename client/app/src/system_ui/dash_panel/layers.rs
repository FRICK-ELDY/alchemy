//! Desktop screen-space, XR head-locked, HUD, and world-board pack entry points.

use glam::{Mat4, Quat, Vec3};

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;

use super::super::paint::{pack_paint_to_gpu, snap_adapted_layout_pixels, AdaptedLayout};
use super::pack::{restamp_panel_index, DashHudCache, DashHudKey, DashPackKey, DashPanelPack};
use super::screen_fit::{dash_board_world_matrix_at, QUAD_DISTANCE, QUAD_HEIGHT, QUAD_WIDTH};

impl DashPanelPack {
    /// Ensure the Desktop static Dash layer (`chrome + page + popup`) is packed into `dash_cache`
    /// and return `(header, prims_slice)` without copying `prims` into `self.prims` (#574).
    ///
    /// Intended for baking into `SpatialLensGpu::ensure_surface_cache` when dirty.
    pub fn ensure_dash_static_screen(
        &mut self,
        chrome: &mut AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        page: Option<&mut AdaptedLayout>,
        popup: Option<&mut AdaptedLayout>,
        key: DashPackKey,
    ) -> (GpuPanelHeader, &[GpuUiPrim]) {
        if !self.can_reuse_dash(key) {
            self.pack_dash_screen(chrome, canvas_w, canvas_h, page, popup, 0, 0, key);
        } else if let Some(cache) = self.dash_cache.as_mut() {
            if cache.panel_index != 0 {
                restamp_panel_index(&mut cache.prims, cache.panel_index, 0);
                cache.panel_index = 0;
            }
        }
        let Some(cache) = self.dash_cache.as_ref() else {
            return (
                GpuPanelHeader {
                    world_matrix: Mat4::IDENTITY.to_cols_array_2d(),
                    dimensions: [canvas_w, canvas_h, canvas_w, canvas_h],
                    prim_start_index: 0,
                    prim_count: 0,
                    lod_level: 0,
                    _pad: 0,
                },
                &[],
            );
        };
        (
            GpuPanelHeader {
                world_matrix: Mat4::IDENTITY.to_cols_array_2d(),
                dimensions: cache.dimensions,
                prim_start_index: 0,
                prim_count: cache.prims.len() as u32,
                lod_level: 0,
                _pad: 0,
            },
            cache.prims.as_slice(),
        )
    }

    /// Ensure the dynamic HUD layer (clock / FPS / voice meter) is packed for Desktop screen-space
    /// and return a direct slice into `hud_cache` (zero extra copy · #574).
    pub fn ensure_dash_hud_screen(
        &mut self,
        hud: &mut AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        panel_index: u16,
        key: DashHudKey,
    ) -> &[GpuUiPrim] {
        let hit = self.hud_cache.as_ref().is_some_and(|c| c.key == key);
        if hit {
            if let Some(cache) = self.hud_cache.as_mut() {
                if cache.panel_index != panel_index {
                    restamp_panel_index(&mut cache.prims, cache.panel_index, panel_index);
                    cache.panel_index = panel_index;
                }
            }
        } else {
            snap_adapted_layout_pixels(hud);
            let cache = self.hud_cache.get_or_insert_with(|| DashHudCache {
                key,
                prims: Vec::new(),
                spans: Vec::new(),
                panel_index,
            });
            cache.key = key;
            cache.panel_index = panel_index;
            if hud.paint.prims.is_empty() {
                cache.prims.clear();
                cache.spans.clear();
            } else {
                pack_paint_to_gpu(
                    hud,
                    canvas_w,
                    canvas_h,
                    panel_index,
                    &mut cache.prims,
                    &mut cache.spans,
                    Some((&mut self.tier2_dash, Tier2GpuSlot::Dash)),
                );
            }
        }
        self.hud_cache
            .as_ref()
            .map_or(&[][..], |c| c.prims.as_slice())
    }

    /// Pack a transient Desktop screen-space overlay (e.g. ASCII HUD toast while Dash is closed)
    /// into `self.prims` using Tier-1 MSDF glyphs only (does not touch Tier-2 atlases or
    /// invalidate remote nameplate caches).
    pub fn pack_screen_overlay(
        &mut self,
        layout: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        panel_index: u16,
    ) -> &[GpuUiPrim] {
        self.prims.clear();
        self.spans.clear();
        if !layout.paint.prims.is_empty() {
            pack_paint_to_gpu(
                layout,
                canvas_w,
                canvas_h,
                panel_index,
                &mut self.prims,
                &mut self.spans,
                None,
            );
        }
        self.prims.as_slice()
    }

    /// Pack XR Dash static layer (`chrome + page + popup`) + dynamic HUD (`clock / FPS / meter`)
    /// into a single head-locked panel header and append prims directly into `upload_prims` (#574).
    ///
    /// Static prims stay at `[prim_start .. prim_start + N]` and HUD prims sit at the tail
    /// `[prim_start + N .. prim_start + N + M]`, so 1–10 Hz HUD ticks never repack static layers
    /// and `SpatialLensGpu::upload` sends `PrimUploadPlan::Partial` for HUD updates while
    /// keeping 100% crisp `LOD0` MSDF rendering with zero coplanar Z-fighting.
    #[allow(clippy::too_many_arguments)]
    pub fn pack_dash_with_hud_into(
        &mut self,
        chrome: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        head_pos: Vec3,
        head_orient: Quat,
        page: Option<&AdaptedLayout>,
        popup: Option<&AdaptedLayout>,
        hud: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
        static_key: DashPackKey,
        hud_key: DashHudKey,
        upload_headers: &mut Vec<GpuPanelHeader>,
        upload_prims: &mut Vec<GpuUiPrim>,
    ) {
        let world = dash_board_world_matrix_at(head_pos, head_orient, QUAD_DISTANCE);
        if !self.can_reuse_dash(static_key) {
            self.pack_adapted_with_pose(
                chrome,
                canvas_w,
                canvas_h,
                QUAD_WIDTH,
                QUAD_HEIGHT,
                world,
                page,
                popup,
                panel_index,
                prim_start,
                static_key,
            );
        } else if let Some(cache) = self.dash_cache.as_mut() {
            if cache.panel_index != panel_index {
                restamp_panel_index(&mut cache.prims, cache.panel_index, panel_index);
                cache.panel_index = panel_index;
            }
            cache.prim_start = prim_start;
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = true;
            }
        }

        let hud_hit = self.hud_cache.as_ref().is_some_and(|c| c.key == hud_key);
        if hud_hit {
            if let Some(cache) = self.hud_cache.as_mut() {
                if cache.panel_index != panel_index {
                    restamp_panel_index(&mut cache.prims, cache.panel_index, panel_index);
                    cache.panel_index = panel_index;
                }
            }
        } else {
            let cache = self.hud_cache.get_or_insert_with(|| DashHudCache {
                key: hud_key,
                prims: Vec::new(),
                spans: Vec::new(),
                panel_index,
            });
            cache.key = hud_key;
            cache.panel_index = panel_index;
            match hud {
                Some(h) if !h.paint.prims.is_empty() => {
                    pack_paint_to_gpu(
                        h,
                        canvas_w,
                        canvas_h,
                        panel_index,
                        &mut cache.prims,
                        &mut cache.spans,
                        Some((&mut self.tier2_dash, Tier2GpuSlot::Dash)),
                    );
                }
                _ => {
                    cache.prims.clear();
                    cache.spans.clear();
                }
            }
        }

        let static_slice = self
            .dash_cache
            .as_ref()
            .map_or(&[][..], |c| c.prims.as_slice());
        let hud_slice = self
            .hud_cache
            .as_ref()
            .map_or(&[][..], |c| c.prims.as_slice());
        let total = (static_slice.len() + hud_slice.len()) as u32;
        upload_headers.push(GpuPanelHeader {
            world_matrix: world.to_cols_array_2d(),
            dimensions: [canvas_w, canvas_h, QUAD_WIDTH, QUAD_HEIGHT],
            prim_start_index: prim_start,
            prim_count: total,
            lod_level: 0,
            _pad: 0,
        });
        upload_prims.extend_from_slice(static_slice);
        upload_prims.extend_from_slice(hud_slice);
    }

    /// Pack Dash chrome (+ optional page + popup) for a head-locked board (XR meters).
    /// Draw order is chrome → page → popup (mic-mode menu must sit above the center board).
    /// Official KB packs via [`Self::pack_board`] (separate panel · x0101).
    ///
    /// Returns `true` when the previous pack was reused (issue #316).
    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    pub fn pack_dash(
        &mut self,
        chrome: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        head_pos: Vec3,
        head_orient: Quat,
        page: Option<&AdaptedLayout>,
        popup: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
        key: DashPackKey,
    ) -> bool {
        self.pack_dash_meters(
            chrome,
            canvas_w,
            canvas_h,
            head_pos,
            head_orient,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            QUAD_DISTANCE,
            page,
            popup,
            panel_index,
            prim_start,
            key,
        )
    }

    /// Pack head-locked dash with explicit board meters (XR / spatial boards).
    /// Same layer order as [`Self::pack_dash`]: chrome → page → popup.
    ///
    /// Returns `true` when the previous pack was reused (issue #316).
    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    pub fn pack_dash_meters(
        &mut self,
        chrome: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        head_pos: Vec3,
        head_orient: Quat,
        width_m: f32,
        height_m: f32,
        distance_m: f32,
        page: Option<&AdaptedLayout>,
        popup: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
        key: DashPackKey,
    ) -> bool {
        let world = dash_board_world_matrix_at(head_pos, head_orient, distance_m);
        if self.try_reuse_dash(key, panel_index, prim_start, world) {
            return true;
        }
        self.pack_adapted_with_pose(
            chrome,
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            world,
            page,
            popup,
            panel_index,
            prim_start,
            key,
        );
        false
    }

    /// Pack Desktop Dash for screen-space ortho (`world_matrix = I`, dims in canvas px).
    ///
    /// Snaps **hit + draw** rects on chrome / page / popup **in place** so pointer and
    /// pixels share the grid (x00fa). Layer order: chrome → page → popup. Board flip of
    /// integer canvas rects stays integer — no second GPU-side snap. Dirty frames still
    /// copy paint/meta via [`append_adapted_layout`]; clean frames skip that path
    /// (issue #316).
    ///
    /// Returns `true` when the previous pack was reused.
    #[allow(clippy::too_many_arguments)]
    pub fn pack_dash_screen(
        &mut self,
        chrome: &mut AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        mut page: Option<&mut AdaptedLayout>,
        mut popup: Option<&mut AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
        key: DashPackKey,
    ) -> bool {
        if self.try_reuse_dash(key, panel_index, prim_start, Mat4::IDENTITY) {
            return true;
        }
        snap_adapted_layout_pixels(chrome);
        if let Some(ref mut o) = page {
            snap_adapted_layout_pixels(o);
        }
        if let Some(ref mut o) = popup {
            snap_adapted_layout_pixels(o);
        }
        self.pack_adapted_with_pose(
            chrome,
            canvas_w,
            canvas_h,
            canvas_w,
            canvas_h,
            Mat4::IDENTITY,
            page.as_deref(),
            popup.as_deref(),
            panel_index,
            prim_start,
            key,
        );
        false
    }

    /// Pack an [`AdaptedLayout`] for an arbitrary world board (Context radial · x0100).
    ///
    /// Does **not** touch the Dash pack cache (KB / candidates / Context share this scratch).
    #[allow(clippy::too_many_arguments)]
    pub fn pack_board(
        &mut self,
        layout: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        panel_index: u16,
        prim_start: u32,
    ) {
        self.clear();
        self.adapted.clone_from(layout);
        self.finish_pack(
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            world_matrix,
            panel_index,
            prim_start,
            None,
            Tier2GpuSlot::Boards,
        );
    }
}
