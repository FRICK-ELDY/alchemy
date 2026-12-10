//! Pack Dash / Context paint into Spatial Lens GPU panels (x00f8 S3 / x00fa F3 / x00ff / x0100).
//!
//! Guarantees: [`paint`] → GpuUiPrim; XR head-locked / world board headers with
//! unscaled pose + meter dimensions; Desktop **screen-space** pack (`world_matrix = I`);
//! Desktop snaps **layout hit/draw edges** to the pixel grid (foundation F3).
//! Dash chrome / page and Context radial are [`AdaptedLayout`] (x0100).
//! Clean Dash frames reuse the previous GPU pack when [`DashPackKey`] matches (issue #316).
//! Non-guarantees: PNG icons;
//! **MSDF glyph sub-pixel positions** (character-edge integerization is out of scope).
//! GPU transfer dirty/partial is in `SpatialLensGpu::upload` (x00f8 S4).

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3, Vec4};

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};

/// Head-locked dash board size / distance (meters) — **XR** default.
/// Shared with XR ray hit (`surface/xr/input`).
pub const QUAD_WIDTH: f32 = 1.2;
pub const QUAD_HEIGHT: f32 = 0.675; // 16:9
pub const QUAD_DISTANCE: f32 = 1.4;

/// Legacy Desktop spatial-board meters (pre-F3). Kept for XR-sized helpers / tests;
/// Desktop Dash draw+hit no longer use these (screen-space · x00fa).
pub const DESKTOP_QUAD_WIDTH: f32 = 2.4;
pub const DESKTOP_QUAD_HEIGHT: f32 = 1.35;
pub const DESKTOP_QUAD_DISTANCE: f32 = 1.2;

/// On-screen rect for Desktop Dash (physical framebuffer pixels, top-left origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopDashScreenFit {
    pub ox: f32,
    pub oy: f32,
    pub pw: f32,
    pub ph: f32,
    pub scale: f32,
}

/// Center canvas in the framebuffer; prefer integer scale when the window is large enough.
pub fn desktop_dash_screen_fit(
    fb_w: f32,
    fb_h: f32,
    canvas_w: f32,
    canvas_h: f32,
) -> DesktopDashScreenFit {
    let cw = canvas_w.max(1.0);
    let ch = canvas_h.max(1.0);
    let fw = fb_w.max(1.0);
    let fh = fb_h.max(1.0);
    let int_sx = (fw / cw).floor().max(1.0);
    let int_sy = (fh / ch).floor().max(1.0);
    let int_scale = int_sx.min(int_sy);
    let scale = if int_scale * cw <= fw + 0.5 && int_scale * ch <= fh + 0.5 {
        int_scale
    } else {
        (fw / cw).min(fh / ch)
    };
    let pw = (cw * scale).floor().max(1.0);
    let ph = (ch * scale).floor().max(1.0);
    let ox = ((fw - pw) * 0.5).floor();
    let oy = ((fh - ph) * 0.5).floor();
    DesktopDashScreenFit {
        ox,
        oy,
        pw,
        ph,
        scale,
    }
}

/// `view_proj` for Desktop Dash: identity pose + screen ortho (canvas local px → clip).
///
/// Panel local XY is center-origin with extents `±canvas/2` (dimensions.zw = canvas px).
pub fn desktop_dash_view_proj(fb_w: f32, fb_h: f32, canvas_w: f32, canvas_h: f32) -> Mat4 {
    let fit = desktop_dash_screen_fit(fb_w, fb_h, canvas_w, canvas_h);
    let cw = canvas_w.max(1.0);
    let ch = canvas_h.max(1.0);
    let fw = fb_w.max(1.0);
    let fh = fb_h.max(1.0);
    let sx = 2.0 * fit.pw / (fw * cw);
    let tx = 2.0 * (fit.ox + 0.5 * fit.pw) / fw - 1.0;
    let sy = 2.0 * fit.ph / (fh * ch);
    let ty = 1.0 - 2.0 * (fit.oy + 0.5 * fit.ph) / fh;
    // Near depth in clip (wgpu 0..1): keep Dash in front of world without Dual path.
    let z = 0.01;
    Mat4::from_cols(
        Vec4::new(sx, 0.0, 0.0, 0.0),
        Vec4::new(0.0, sy, 0.0, 0.0),
        Vec4::new(0.0, 0.0, 0.0, 0.0),
        Vec4::new(tx, ty, z, 1.0),
    )
}

/// Map physical cursor → canvas UV (top-left / y-down). `None` = outside the Dash rect.
pub fn desktop_dash_pointer_from_cursor(
    cursor_x: f32,
    cursor_y: f32,
    fb_w: f32,
    fb_h: f32,
    canvas_w: f32,
    canvas_h: f32,
) -> Option<(f32, f32)> {
    let fit = desktop_dash_screen_fit(fb_w, fb_h, canvas_w, canvas_h);
    if cursor_x < fit.ox
        || cursor_y < fit.oy
        || cursor_x >= fit.ox + fit.pw
        || cursor_y >= fit.oy + fit.ph
    {
        return None;
    }
    let u = (cursor_x - fit.ox) / fit.pw;
    let v = (cursor_y - fit.oy) / fit.ph;
    Some((u * canvas_w, v * canvas_h))
}

use alchemy_ui_text::Tier2Atlas;

use crate::spatial_lens::Tier2GpuSlot;

use super::paint::{
    append_adapted_layout, pack_paint_to_gpu, snap_adapted_layout_pixels, AdaptedLayout,
    GpuPrimSpan,
};

/// Identity of a Dash chrome+page GPU pack (issue #316 / #574 static layer).
///
/// When this matches the previous successful Dash pack, CPU paint → prim conversion is
/// skipped. `width_m` / `height_m` distinguish screen-space vs head-locked boards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashPackKey {
    pub chrome_epoch: u64,
    pub page_epoch: u64,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub width_m: f32,
    pub height_m: f32,
}

/// Identity of the dynamic top-bar HUD overlay GPU pack (clock / FPS / voice meter · #574).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashHudKey {
    pub hud_epoch: u64,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub width_m: f32,
    pub height_m: f32,
}

struct DashPackCache {
    key: DashPackKey,
    prims: Vec<GpuUiPrim>,
    spans: Vec<GpuPrimSpan>,
    panel_index: u16,
    prim_start: u32,
    dimensions: [f32; 4],
}

struct DashHudCache {
    key: DashHudKey,
    prims: Vec<GpuUiPrim>,
    spans: Vec<GpuPrimSpan>,
    panel_index: u16,
}

/// Scratch reused across frames (avoid per-frame alloc churn before S4 pools).
///
/// Two [`Tier2Atlas`] instances isolate Dash pin epochs from KB/Context (issue #316).
/// Each `new()` duplicates FontSystem + 2048² CPU pixels; sharing those is future work.
pub struct DashPanelPack {
    pub adapted: AdaptedLayout,
    pub prims: Vec<GpuUiPrim>,
    pub spans: Vec<GpuPrimSpan>,
    pub header: Option<GpuPanelHeader>,
    /// Dash-only Tier2 CJK atlas (issue #316 split).
    pub tier2_dash: Tier2Atlas,
    /// KB / candidates / Context Tier2 atlas (shared pin epoch among boards).
    pub tier2_boards: Tier2Atlas,
    /// Retained Dash static GPU pack; survives [`Self::clear`] / [`Self::pack_board`] (issue #316).
    dash_cache: Option<DashPackCache>,
    /// Retained dynamic HUD GPU pack (clock / FPS / voice meter · #574).
    hud_cache: Option<DashHudCache>,
    /// Set by the last Dash pack call (`true` = reused cache, no CPU paint).
    #[cfg(test)]
    last_dash_pack_skipped: bool,
}

impl Default for DashPanelPack {
    fn default() -> Self {
        Self {
            adapted: AdaptedLayout::default(),
            prims: Vec::new(),
            spans: Vec::new(),
            header: None,
            tier2_dash: Tier2Atlas::new(),
            tier2_boards: Tier2Atlas::new(),
            dash_cache: None,
            hud_cache: None,
            #[cfg(test)]
            last_dash_pack_skipped: false,
        }
    }
}

impl DashPanelPack {
    pub fn clear(&mut self) {
        self.adapted.clear();
        self.prims.clear();
        self.spans.clear();
        self.header = None;
        // Keep Tier2 LRU and dash_cache warm across frames / pack_board.
    }

    /// Open the Dash Tier2 pin epoch (call only when Dash will CPU-pack this frame).
    /// Also invalidates `hud_cache` so any Tier2 glyphs referenced by the HUD are re-pinned
    /// within the new pin epoch (#574).
    pub fn begin_dash_tier2_frame(&mut self) {
        self.tier2_dash.begin_frame();
        self.hud_cache = None;
    }

    /// Open the boards Tier2 pin epoch (KB / candidates / Context packs).
    pub fn begin_boards_tier2_frame(&mut self) {
        self.tier2_boards.begin_frame();
    }

    /// Whether the last Dash pack reused the GPU cache.
    #[cfg(test)]
    #[inline]
    pub fn last_dash_pack_skipped(&self) -> bool {
        self.last_dash_pack_skipped
    }

    /// Content key hits the retained Dash pack (prims may still need panel restamp).
    #[inline]
    pub fn can_reuse_dash(&self, key: DashPackKey) -> bool {
        self.dash_cache
            .as_ref()
            .is_some_and(|c| c.key == key && !c.prims.is_empty())
    }

    /// Content key hits the retained dynamic HUD pack (#574).
    #[cfg(test)]
    #[inline]
    pub fn can_reuse_hud(&self, key: DashHudKey) -> bool {
        self.hud_cache.as_ref().is_some_and(|c| c.key == key)
    }

    /// Borrow the retained static Dash GPU prims without copying (#574).
    #[inline]
    pub fn cached_dash_prims(&self) -> &[GpuUiPrim] {
        self.dash_cache
            .as_ref()
            .map_or(&[][..], |c| c.prims.as_slice())
    }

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

    /// Restore cached Dash prims; restamp panel indices; refresh header pose.
    fn try_reuse_dash(
        &mut self,
        key: DashPackKey,
        panel_index: u16,
        prim_start: u32,
        world_matrix: Mat4,
    ) -> bool {
        let Some(cache) = self.dash_cache.as_mut() else {
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = false;
            }
            return false;
        };
        if cache.key != key || cache.prims.is_empty() {
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = false;
            }
            return false;
        }
        if cache.panel_index != panel_index {
            restamp_panel_index(&mut cache.prims, cache.panel_index, panel_index);
            cache.panel_index = panel_index;
        }
        cache.prim_start = prim_start;
        self.prims.clone_from(&cache.prims);
        self.spans.clone_from(&cache.spans);
        let count = self.prims.len() as u32;
        self.header = Some(GpuPanelHeader {
            world_matrix: world_matrix.to_cols_array_2d(),
            dimensions: cache.dimensions,
            prim_start_index: prim_start,
            prim_count: count,
            lod_level: 0,
            _pad: 0,
        });
        #[cfg(test)]
        {
            self.last_dash_pack_skipped = true;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn pack_adapted_with_pose(
        &mut self,
        chrome: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        page: Option<&AdaptedLayout>,
        popup: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
        key: DashPackKey,
    ) {
        self.clear();
        append_adapted_layout(&mut self.adapted, chrome);
        if let Some(page) = page {
            append_adapted_layout(&mut self.adapted, page);
        }
        // Popup last: mic-mode menu must sit above the page center board.
        if let Some(popup) = popup {
            append_adapted_layout(&mut self.adapted, popup);
        }
        self.finish_pack(
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            world_matrix,
            panel_index,
            prim_start,
            Some(key),
            Tier2GpuSlot::Dash,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_pack(
        &mut self,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        panel_index: u16,
        prim_start: u32,
        dash_key: Option<DashPackKey>,
        atlas_kind: Tier2GpuSlot,
    ) {
        let atlas = match atlas_kind {
            Tier2GpuSlot::Dash => &mut self.tier2_dash,
            Tier2GpuSlot::Boards => &mut self.tier2_boards,
        };
        pack_paint_to_gpu(
            &self.adapted,
            canvas_w,
            canvas_h,
            panel_index,
            &mut self.prims,
            &mut self.spans,
            Some((atlas, atlas_kind)),
        );
        let count = self.prims.len() as u32;
        let dimensions = [canvas_w, canvas_h, width_m, height_m];
        self.header = Some(GpuPanelHeader {
            world_matrix: world_matrix.to_cols_array_2d(),
            dimensions,
            // GpuUiPrim has no buffer offset — header.prim_start_index places the span.
            prim_start_index: prim_start,
            prim_count: count,
            lod_level: 0,
            _pad: 0,
        });
        if let Some(key) = dash_key {
            let cache = self.dash_cache.get_or_insert_with(|| DashPackCache {
                key,
                prims: Vec::new(),
                spans: Vec::new(),
                panel_index,
                prim_start,
                dimensions,
            });
            cache.key = key;
            cache.prims.clone_from(&self.prims);
            cache.spans.clone_from(&self.spans);
            cache.panel_index = panel_index;
            cache.prim_start = prim_start;
            cache.dimensions = dimensions;
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = false;
            }
        }
    }
}

#[inline]
fn restamp_panel_index(prims: &mut [GpuUiPrim], old: u16, new: u16) {
    if old == new {
        return;
    }
    for p in prims {
        let kind_flags = p.panel_and_kind & !0xffff;
        p.panel_and_kind = kind_flags | u32::from(new);
    }
}

/// Unscaled board pose (center + orientation). Scale lives in `GpuPanelHeader.dimensions`.
#[inline]
pub fn dash_board_world_matrix_at(head_pos: Vec3, head_orient: Quat, distance_m: f32) -> Mat4 {
    let forward = head_orient * Vec3::NEG_Z;
    let center = head_pos + forward * distance_m;
    Mat4::from_rotation_translation(head_orient, center)
}

/// Context radial board pose (unscaled; meters in header.dimensions).
#[inline]
pub fn context_board_world_matrix(center: Vec3, face_orient: Quat) -> Mat4 {
    Mat4::from_rotation_translation(face_orient, center)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_ui::layout::{Color, LayoutTree, Rect, WidgetId};
    use crate::system_ui::paint::{adapt_layout_tree, AdaptedHit, DrawMeta};
    use alchemy_ui_core::{NodeKey, PaintKind, PaintPrim, PrimRange};
    use alchemy_ui_text::{FLAG_TIER2, FLAG_TIER2_DASH};

    fn chrome_rect(rect: Rect, color: Color) -> AdaptedLayout {
        let mut tree = LayoutTree::default();
        tree.push_rect(rect, color);
        let mut chrome = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut chrome);
        chrome
    }

    fn test_key(chrome_epoch: u64, w: f32, h: f32, width_m: f32, height_m: f32) -> DashPackKey {
        DashPackKey {
            chrome_epoch,
            page_epoch: 0,
            canvas_w: w,
            canvas_h: h,
            width_m,
            height_m,
        }
    }

    #[test]
    fn pack_dash_emits_header_and_prims() {
        let chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let mut pack = DashPanelPack::default();
        let skipped = pack.pack_dash(
            &chrome,
            960.0,
            540.0,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
            0,
            0,
            test_key(1, 960.0, 540.0, QUAD_WIDTH, QUAD_HEIGHT),
        );
        assert!(!skipped);
        let h = pack.header.expect("header");
        assert_eq!(h.prim_count, 1);
        assert_eq!(h.dimensions[2], QUAD_WIDTH);
        assert_eq!(h.dimensions[3], QUAD_HEIGHT);
        assert_eq!(pack.prims.len(), 1);
    }

    #[test]
    fn pack_dash_meters_uses_desktop_size() {
        let chrome = chrome_rect(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Color::rgba(1.0, 1.0, 1.0, 1.0),
        );
        let mut pack = DashPanelPack::default();
        pack.pack_dash_meters(
            &chrome,
            960.0,
            540.0,
            Vec3::ZERO,
            Quat::IDENTITY,
            DESKTOP_QUAD_WIDTH,
            DESKTOP_QUAD_HEIGHT,
            DESKTOP_QUAD_DISTANCE,
            None,
            None,
            0,
            0,
            test_key(1, 960.0, 540.0, DESKTOP_QUAD_WIDTH, DESKTOP_QUAD_HEIGHT),
        );
        let h = pack.header.expect("header");
        assert_eq!(h.dimensions[2], DESKTOP_QUAD_WIDTH);
        assert_eq!(h.dimensions[3], DESKTOP_QUAD_HEIGHT);
        let t = h.world_matrix[3];
        assert!(
            (t[2] + DESKTOP_QUAD_DISTANCE).abs() < 1e-4,
            "center z={:?}",
            t
        );
    }

    #[test]
    fn pack_dash_screen_is_identity_pose() {
        let mut tree = LayoutTree::default();
        tree.push_rect(
            Rect::new(10.4, 20.6, 30.2, 40.8),
            Color::rgba(1.0, 1.0, 1.0, 1.0),
        );
        tree.register_hit(WidgetId::TabHome, Rect::new(10.4, 20.6, 30.2, 40.8));
        let mut chrome = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut chrome);
        let mut pack = DashPanelPack::default();
        pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            test_key(1, 960.0, 540.0, 960.0, 540.0),
        );
        let h = pack.header.expect("header");
        assert_eq!(h.world_matrix, Mat4::IDENTITY.to_cols_array_2d());
        assert_eq!(h.dimensions, [960.0, 540.0, 960.0, 540.0]);
        let r = pack.prims[0].rect;
        assert_eq!(r[0], r[0].round());
        assert_eq!(r[1], r[1].round());
        assert_eq!(r[2], r[2].round());
        assert_eq!(r[3], r[3].round());
        let hit = chrome.hits[0].rect;
        assert_eq!(hit[0], hit[0].round());
        assert_eq!(hit[1], hit[1].round());
        assert_eq!(hit[2], hit[2].round());
        assert_eq!(hit[3], hit[3].round());
        assert_eq!(chrome.hits[0].widget, WidgetId::TabHome);
    }

    #[test]
    fn screen_fit_integer_scale_and_pointer() {
        let fit = desktop_dash_screen_fit(1920.0, 1080.0, 960.0, 540.0);
        assert!((fit.scale - 2.0).abs() < f32::EPSILON);
        assert!((fit.pw - 1920.0).abs() < f32::EPSILON);
        assert!((fit.ph - 1080.0).abs() < f32::EPSILON);
        let (px, py) =
            desktop_dash_pointer_from_cursor(960.0, 540.0, 1920.0, 1080.0, 960.0, 540.0).unwrap();
        assert!((px - 480.0).abs() < 1.0, "px={px}");
        assert!((py - 270.0).abs() < 1.0, "py={py}");
        assert!(
            desktop_dash_pointer_from_cursor(-1.0, 0.0, 1920.0, 1080.0, 960.0, 540.0).is_none()
        );
    }

    #[test]
    fn pack_dash_screen_appends_overlay_prims() {
        use crate::spatial_lens::glass::TEXT;
        use crate::system_ui::paint::LabelRun;

        let mut chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let mut overlay = AdaptedLayout::default();
        // Fractional canvas rects — pack_dash_screen must snap paint+hit in place (x00fa).
        overlay.paint.prims.push(PaintPrim {
            key: NodeKey::new(0),
            kind: PaintKind::GlyphRun,
            rect: [10.4, 20.6, 30.2, 16.3],
            color: TEXT,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: TEXT,
        });
        overlay.paint.extras.push(alchemy_ui_core::PaintExtra::None);
        overlay.paint.ranges.push(PrimRange {
            key: NodeKey::new(0),
            start: 0,
            count: 1,
        });
        overlay.meta.push(DrawMeta {
            label: Some(LabelRun {
                text: crate::system_ui::paint::LabelText::Static("OK"),
                scale: 1.0,
            }),
            ..Default::default()
        });
        overlay.hits.push(AdaptedHit {
            widget: WidgetId::TabSettings,
            rect: [10.4, 20.6, 30.2, 16.3],
        });

        let mut pack = DashPanelPack::default();
        pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            Some(&mut overlay),
            None::<&mut AdaptedLayout>,
            0,
            0,
            test_key(1, 960.0, 540.0, 960.0, 540.0),
        );
        assert!(pack.prims.len() >= 3, "base rect + two glyphs for OK");
        assert_eq!(pack.adapted.hits.len(), 1);
        // x0=10, y0=21, x1=round(40.6)=41 → w=31; y1=round(36.9)=37 → h=16
        assert_eq!(overlay.paint.prims[0].rect, [10.0, 21.0, 31.0, 16.0]);
        assert_eq!(overlay.hits[0].rect, [10.0, 21.0, 31.0, 16.0]);
        assert_eq!(pack.adapted.hits[0].rect, overlay.hits[0].rect);
    }

    #[test]
    fn pack_dash_screen_appends_popup_after_page() {
        // Occlusion fix: chrome → page → popup so mic-mode menu sits above the center board.
        let mut chrome = chrome_rect(
            Rect::new(0.0, 0.0, 40.0, 20.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let mut page = chrome_rect(
            Rect::new(10.0, 30.0, 40.0, 20.0),
            Color::rgba(0.2, 0.2, 0.2, 0.9),
        );
        let mut popup = chrome_rect(
            Rect::new(20.0, 40.0, 40.0, 20.0),
            Color::rgba(0.3, 0.3, 0.3, 0.9),
        );
        let mut pack = DashPanelPack::default();
        pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            Some(&mut page),
            Some(&mut popup),
            0,
            0,
            test_key(9, 960.0, 540.0, 960.0, 540.0),
        );
        assert_eq!(pack.adapted.paint.prims.len(), 3);
        assert_eq!(pack.adapted.paint.prims[0].rect, [0.0, 0.0, 40.0, 20.0]);
        assert_eq!(pack.adapted.paint.prims[1].rect, [10.0, 30.0, 40.0, 20.0]);
        assert_eq!(pack.adapted.paint.prims[2].rect, [20.0, 40.0, 40.0, 20.0]);
    }

    #[test]
    fn pack_dash_screen_skips_when_key_unchanged() {
        let mut chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let key = test_key(3, 960.0, 540.0, 960.0, 540.0);
        let mut pack = DashPanelPack::default();
        assert!(!pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            key,
        ));
        let first = pack.prims.clone();
        assert!(!pack.last_dash_pack_skipped());

        // Simulate pack_board clobbering the scratch buffer.
        pack.clear();
        assert!(pack.prims.is_empty());

        assert!(pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            key,
        ));
        assert!(pack.last_dash_pack_skipped());
        assert_eq!(pack.prims, first);
    }

    #[test]
    fn pack_dash_screen_reppacks_when_chrome_epoch_advances() {
        let mut chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let mut pack = DashPanelPack::default();
        assert!(!pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            test_key(1, 960.0, 540.0, 960.0, 540.0),
        ));
        assert!(!pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            test_key(2, 960.0, 540.0, 960.0, 540.0),
        ));
        assert!(!pack.last_dash_pack_skipped());
    }

    #[test]
    fn pack_dash_screen_restamps_panel_index_on_reuse() {
        let mut chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let key = test_key(1, 960.0, 540.0, 960.0, 540.0);
        let mut pack = DashPanelPack::default();
        assert!(!pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            key,
        ));
        assert_eq!(pack.prims[0].panel_and_kind & 0xffff, 0);

        assert!(pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            2,
            10,
            key,
        ));
        assert!(pack.last_dash_pack_skipped());
        assert_eq!(pack.prims[0].panel_and_kind & 0xffff, 2);
        let h = pack.header.expect("header");
        assert_eq!(h.prim_start_index, 10);
        assert_eq!(h.prim_count, pack.prims.len() as u32);
    }

    #[test]
    fn pack_dash_reuse_updates_world_matrix() {
        let chrome = chrome_rect(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Color::rgba(1.0, 1.0, 1.0, 1.0),
        );
        let key = test_key(1, 960.0, 540.0, QUAD_WIDTH, QUAD_HEIGHT);
        let mut pack = DashPanelPack::default();
        assert!(!pack.pack_dash(
            &chrome,
            960.0,
            540.0,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
            0,
            0,
            key,
        ));
        let first_z = pack.header.as_ref().unwrap().world_matrix[3][2];

        assert!(pack.pack_dash(
            &chrome,
            960.0,
            540.0,
            Vec3::new(0.0, 0.0, 1.0),
            Quat::IDENTITY,
            None,
            None,
            0,
            0,
            key,
        ));
        let second_z = pack.header.as_ref().unwrap().world_matrix[3][2];
        assert!((second_z - first_z - 1.0).abs() < 1e-4);
    }

    fn chrome_with_cjk_label() -> AdaptedLayout {
        use crate::spatial_lens::glass::TEXT;
        use crate::system_ui::paint::{DrawMeta, LabelRun, LabelText};

        let mut chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        chrome.paint.prims.push(PaintPrim {
            key: NodeKey::new(1),
            kind: PaintKind::GlyphRun,
            rect: [8.0, 8.0, 80.0, 16.0],
            color: TEXT,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: TEXT,
        });
        chrome.paint.extras.push(alchemy_ui_core::PaintExtra::None);
        chrome.paint.ranges.push(PrimRange {
            key: NodeKey::new(1),
            start: 1,
            count: 1,
        });
        chrome.meta.push(DrawMeta {
            label: Some(LabelRun {
                text: LabelText::Static("日本語"),
                scale: 1.0,
            }),
            ..Default::default()
        });
        chrome
    }

    #[test]
    fn cjk_dash_reuse_survives_boards_begin_frame() {
        let mut chrome = chrome_with_cjk_label();
        let key = test_key(1, 960.0, 540.0, 960.0, 540.0);
        let mut pack = DashPanelPack::default();
        pack.begin_dash_tier2_frame();
        assert!(!pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            key,
        ));
        let dash_prims = pack.prims.clone();
        assert!(dash_prims.iter().any(|p| {
            let flags = ((p.panel_and_kind >> 24) & 0xff) as u8;
            flags & FLAG_TIER2 != 0 && flags & FLAG_TIER2_DASH != 0
        }));

        // Boards pack opens its own pin epoch — must not force Dash re-pack.
        pack.begin_boards_tier2_frame();
        let board = chrome_rect(
            Rect::new(0.0, 0.0, 20.0, 20.0),
            Color::rgba(0.2, 0.2, 0.2, 1.0),
        );
        pack.pack_board(&board, 320.0, 180.0, 0.4, 0.2, Mat4::IDENTITY, 1, 0);

        assert!(pack.can_reuse_dash(key));
        assert!(pack.pack_dash_screen(
            &mut chrome,
            960.0,
            540.0,
            None::<&mut AdaptedLayout>,
            None::<&mut AdaptedLayout>,
            0,
            0,
            key,
        ));
        assert!(pack.last_dash_pack_skipped());
        assert_eq!(pack.prims, dash_prims);
    }

    #[test]
    fn pack_board_glyphs_use_boards_atlas_flag() {
        use crate::spatial_lens::glass::TEXT;
        use crate::system_ui::paint::{DrawMeta, LabelRun, LabelText};

        let mut board = AdaptedLayout::default();
        board.paint.prims.push(PaintPrim {
            key: NodeKey::new(0),
            kind: PaintKind::GlyphRun,
            rect: [0.0, 0.0, 80.0, 16.0],
            color: TEXT,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: TEXT,
        });
        board.paint.extras.push(alchemy_ui_core::PaintExtra::None);
        board.paint.ranges.push(PrimRange {
            key: NodeKey::new(0),
            start: 0,
            count: 1,
        });
        board.meta.push(DrawMeta {
            label: Some(LabelRun {
                text: LabelText::Static("候補"),
                scale: 1.0,
            }),
            ..Default::default()
        });

        let mut pack = DashPanelPack::default();
        pack.begin_boards_tier2_frame();
        pack.pack_board(&board, 320.0, 180.0, 0.4, 0.2, Mat4::IDENTITY, 0, 0);
        assert!(!pack.prims.is_empty());
        assert!(pack.prims.iter().all(|p| {
            let flags = ((p.panel_and_kind >> 24) & 0xff) as u8;
            flags & FLAG_TIER2 != 0 && flags & FLAG_TIER2_DASH == 0
        }));
    }

    #[test]
    fn hud_layer_packs_independently_of_static_dash_cache() {
        let mut pack = DashPanelPack::default();
        let chrome = chrome_rect(
            Rect::new(0.0, 0.0, 960.0, 540.0),
            Color::rgba(0.1, 0.1, 0.1, 1.0),
        );
        let hud1 = chrome_rect(
            Rect::new(200.0, 10.0, 80.0, 20.0),
            Color::rgba(0.8, 0.8, 0.8, 1.0),
        );
        let hud2 = chrome_rect(
            Rect::new(200.0, 10.0, 90.0, 20.0),
            Color::rgba(0.9, 0.2, 0.2, 1.0),
        );

        let static_key = DashPackKey {
            chrome_epoch: 1,
            page_epoch: 1,
            canvas_w: 960.0,
            canvas_h: 540.0,
            width_m: QUAD_WIDTH,
            height_m: QUAD_HEIGHT,
        };
        let hud_key1 = DashHudKey {
            hud_epoch: 1,
            canvas_w: 960.0,
            canvas_h: 540.0,
            width_m: QUAD_WIDTH,
            height_m: QUAD_HEIGHT,
        };
        let hud_key2 = DashHudKey {
            hud_epoch: 2,
            ..hud_key1
        };

        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack.pack_dash_with_hud_into(
            &chrome,
            960.0,
            540.0,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
            Some(&hud1),
            0,
            0,
            static_key,
            hud_key1,
            &mut headers,
            &mut prims,
        );
        assert!(!pack.last_dash_pack_skipped());
        assert_eq!(headers.len(), 1);
        assert_eq!(prims.len(), 2, "1 static + 1 hud");
        assert!(pack.can_reuse_hud(hud_key1));

        // Bumping only hud_epoch must reuse static cache and replace only the tail HUD prim.
        let first_static = prims[0];
        headers.clear();
        prims.clear();
        pack.pack_dash_with_hud_into(
            &chrome,
            960.0,
            540.0,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
            Some(&hud2),
            0,
            0,
            static_key,
            hud_key2,
            &mut headers,
            &mut prims,
        );
        assert!(pack.last_dash_pack_skipped(), "static pack must be reused");
        assert_eq!(prims.len(), 2);
        assert_eq!(prims[0], first_static, "static prefix stays bit-identical");
        assert_ne!(prims[1].color_rgba, 0);
    }
}
