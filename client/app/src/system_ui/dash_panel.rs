//! Pack Dash / Context paint into Spatial Lens GPU panels (x00f8 S3 / x00fa F3 / x00ff / x0100).
//!
//! Guarantees: [`paint`] → GpuUiPrim; XR head-locked / world board headers with
//! unscaled pose + meter dimensions; Desktop **screen-space** pack (`world_matrix = I`);
//! Desktop snaps **layout hit/draw edges** to the pixel grid (foundation F3).
//! Dash chrome / page and Context radial are [`AdaptedLayout`] (x0100).
//! Non-guarantees: CPU layout skip on clean frames (partial); PNG icons;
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

use super::paint::{
    append_adapted_layout, pack_paint_to_gpu, snap_adapted_layout_pixels, AdaptedLayout,
    GpuPrimSpan,
};

/// Scratch reused across frames (avoid per-frame alloc churn before S4 pools).
pub struct DashPanelPack {
    pub adapted: AdaptedLayout,
    pub prims: Vec<GpuUiPrim>,
    pub spans: Vec<GpuPrimSpan>,
    pub header: Option<GpuPanelHeader>,
    /// Tier2 CJK atlas (x00fe); persists across packs for LRU.
    pub tier2: Tier2Atlas,
}

impl Default for DashPanelPack {
    fn default() -> Self {
        Self {
            adapted: AdaptedLayout::default(),
            prims: Vec::new(),
            spans: Vec::new(),
            header: None,
            tier2: Tier2Atlas::new(),
        }
    }
}

impl DashPanelPack {
    pub fn clear(&mut self) {
        self.adapted.clear();
        self.prims.clear();
        self.spans.clear();
        self.header = None;
        // Keep tier2 LRU warm across frames.
    }

    /// Open a Tier2 pin epoch for this **render frame** (call once before any `pack_*`).
    pub fn begin_tier2_frame(&mut self) {
        self.tier2.begin_frame();
    }

    /// Pack Dash chrome (+ optional page / keyboard overlays) for a head-locked board (XR meters).
    #[allow(clippy::too_many_arguments)]
    pub fn pack_dash(
        &mut self,
        chrome: &AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        head_pos: Vec3,
        head_orient: Quat,
        page: Option<&AdaptedLayout>,
        keyboard: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
    ) {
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
            keyboard,
            panel_index,
            prim_start,
        );
    }

    /// Pack head-locked dash with explicit board meters (XR / spatial boards).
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
        keyboard: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
    ) {
        self.pack_adapted_with_pose(
            chrome,
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            dash_board_world_matrix_at(head_pos, head_orient, distance_m),
            page,
            keyboard,
            panel_index,
            prim_start,
        );
    }

    /// Pack Desktop Dash for screen-space ortho (`world_matrix = I`, dims in canvas px).
    ///
    /// Snaps **hit + draw** rects on chrome / page / keyboard **in place** so
    /// pointer and pixels share the grid (x00fa). Board flip of integer canvas rects stays
    /// integer — no second GPU-side snap. Layouts are not cloned for snap; packing
    /// still copies paint/meta (including label `String`s) into the scratch buffer via
    /// [`append_adapted_layout`].
    pub fn pack_dash_screen(
        &mut self,
        chrome: &mut AdaptedLayout,
        canvas_w: f32,
        canvas_h: f32,
        mut page: Option<&mut AdaptedLayout>,
        mut keyboard: Option<&mut AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
    ) {
        snap_adapted_layout_pixels(chrome);
        if let Some(ref mut o) = page {
            snap_adapted_layout_pixels(o);
        }
        if let Some(ref mut k) = keyboard {
            snap_adapted_layout_pixels(k);
        }
        self.pack_adapted_with_pose(
            chrome,
            canvas_w,
            canvas_h,
            canvas_w,
            canvas_h,
            Mat4::IDENTITY,
            page.as_deref(),
            keyboard.as_deref(),
            panel_index,
            prim_start,
        );
    }

    /// Pack an [`AdaptedLayout`] for an arbitrary world board (Context radial · x0100).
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
        );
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
        keyboard: Option<&AdaptedLayout>,
        panel_index: u16,
        prim_start: u32,
    ) {
        self.clear();
        append_adapted_layout(&mut self.adapted, chrome);
        if let Some(page) = page {
            append_adapted_layout(&mut self.adapted, page);
        }
        if let Some(keyboard) = keyboard {
            append_adapted_layout(&mut self.adapted, keyboard);
        }
        self.finish_pack(
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            world_matrix,
            panel_index,
            prim_start,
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
    ) {
        pack_paint_to_gpu(
            &self.adapted,
            canvas_w,
            canvas_h,
            panel_index,
            &mut self.prims,
            &mut self.spans,
            Some(&mut self.tier2),
        );
        let count = self.prims.len() as u32;
        self.header = Some(GpuPanelHeader {
            world_matrix: world_matrix.to_cols_array_2d(),
            dimensions: [canvas_w, canvas_h, width_m, height_m],
            // GpuUiPrim has no buffer offset — header.prim_start_index places the span.
            prim_start_index: prim_start,
            prim_count: count,
            lod_level: 0,
            _pad: 0,
        });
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

    fn chrome_rect(rect: Rect, color: Color) -> AdaptedLayout {
        let mut tree = LayoutTree::default();
        tree.push_rect(rect, color);
        let mut chrome = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut chrome);
        chrome
    }

    #[test]
    fn pack_dash_emits_header_and_prims() {
        let chrome = chrome_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let mut pack = DashPanelPack::default();
        pack.pack_dash(
            &chrome,
            960.0,
            540.0,
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            None,
            0,
            0,
        );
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
        });
        overlay.paint.ranges.push(PrimRange {
            key: NodeKey::new(0),
            start: 0,
            count: 1,
        });
        overlay.meta.push(DrawMeta {
            clip: None,
            label: Some(LabelRun {
                text: "OK".into(),
                scale: 1.0,
            }),
            icon: None,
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
        );
        assert!(pack.prims.len() >= 3, "base rect + two glyphs for OK");
        assert_eq!(pack.adapted.hits.len(), 1);
        // x0=10, y0=21, x1=round(40.6)=41 → w=31; y1=round(36.9)=37 → h=16
        assert_eq!(overlay.paint.prims[0].rect, [10.0, 21.0, 31.0, 16.0]);
        assert_eq!(overlay.hits[0].rect, [10.0, 21.0, 31.0, 16.0]);
        assert_eq!(pack.adapted.hits[0].rect, overlay.hits[0].rect);
    }
}
