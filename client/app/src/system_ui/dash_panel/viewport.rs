//! Desktop responsive viewport snapshot and single-commit resize controller (s-975).
//!
//! Guarantees:
//! - Computes initial Desktop window logical dimensions that fit inside the monitor work area.
//! - Consolidates window creation, `Resized`, and `ScaleFactorChanged` into one update path,
//!   limiting relayout to at most once per frame via [`DesktopViewportController::commit_pending`].
//! - Shares one [`DesktopViewportSnapshot`] (physical px, OS scale factor, logical dp, placement
//!   rect) across GPU projection, pointer inverse mapping, clip rects, IME cursor area, and the
//!   static surface cache.
//! - Safely suspends rendering, input, IME area, and surface cache when either physical axis is 0
//!   (e.g. minimized window).
//! - Explicitly keeps [`DesktopDashViewportMode::FixedCanvas`] side-by-side for unmigrated pages
//!   until retirement in s-980.
//!
//! Non-guarantees:
//! - Responsive redesign of individual Dash pages (s-976..s-979).
//! - XR Dash variable viewport (s-994) or Context Radial / virtual keyboard coordinate systems.

use alchemy_ui_core::PanelSize;
use glam::{Mat4, Vec4};

use super::screen_fit::{desktop_dash_screen_fit, DesktopDashScreenFit};

/// Preferred initial Desktop window logical width (dp) when the monitor work area permits.
pub const DEFAULT_DESKTOP_WINDOW_W_DP: f64 = 1280.0;
/// Preferred initial Desktop window logical height (dp) when the monitor work area permits.
pub const DEFAULT_DESKTOP_WINDOW_H_DP: f64 = 720.0;
/// Fallback initial Desktop window logical width (dp) when no monitor metrics are available.
pub const FALLBACK_DESKTOP_WINDOW_W_DP: f64 = 960.0;
/// Fallback initial Desktop window logical height (dp) when no monitor metrics are available.
pub const FALLBACK_DESKTOP_WINDOW_H_DP: f64 = 540.0;
/// Minimum target width (dp) when the work area is large enough to hold it.
pub const MIN_DESKTOP_WINDOW_W_DP: f64 = 480.0;
/// Minimum target height (dp) when the work area is large enough to hold it.
pub const MIN_DESKTOP_WINDOW_H_DP: f64 = 360.0;

/// Conservative usable work-area ratios (leave room for taskbar, title bar, and window frame).
const WORK_AREA_WIDTH_RATIO: f64 = 0.90;
const WORK_AREA_HEIGHT_RATIO: f64 = 0.85;

/// Lower/upper bounds for OS DPI scale factors (prevents f32 overflow/NaN on extreme values).
pub const MIN_SCALE_FACTOR: f64 = 0.25;
pub const MAX_SCALE_FACTOR: f64 = 16.0;

/// Sanitize OS DPI scale factor; non-finite or non-positive values fall back to `1.0`,
/// and finite positive values are clamped to `[MIN_SCALE_FACTOR, MAX_SCALE_FACTOR]`.
#[inline]
pub fn sanitize_scale_factor(scale_factor: f64) -> f64 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(MIN_SCALE_FACTOR, MAX_SCALE_FACTOR)
    } else {
        1.0
    }
}

/// Choose initial Desktop window logical dimensions (dp) that fit within the monitor work area.
///
/// Falls back to 960×540 when monitor dimensions are unavailable or zero.
pub fn compute_initial_desktop_window_logical_size(
    monitor_physical: Option<(u32, u32)>,
    scale_factor: f64,
) -> (f64, f64) {
    let Some((mw, mh)) = monitor_physical else {
        return (FALLBACK_DESKTOP_WINDOW_W_DP, FALLBACK_DESKTOP_WINDOW_H_DP);
    };
    if mw == 0 || mh == 0 {
        return (FALLBACK_DESKTOP_WINDOW_W_DP, FALLBACK_DESKTOP_WINDOW_H_DP);
    }
    let scale = sanitize_scale_factor(scale_factor);
    let mon_w_dp = f64::from(mw) / scale;
    let mon_h_dp = f64::from(mh) / scale;
    let max_w = (mon_w_dp * WORK_AREA_WIDTH_RATIO).floor().max(1.0);
    let max_h = (mon_h_dp * WORK_AREA_HEIGHT_RATIO).floor().max(1.0);

    let w = if max_w >= MIN_DESKTOP_WINDOW_W_DP {
        DEFAULT_DESKTOP_WINDOW_W_DP
            .min(max_w)
            .max(MIN_DESKTOP_WINDOW_W_DP)
    } else {
        max_w
    };
    let h = if max_h >= MIN_DESKTOP_WINDOW_H_DP {
        DEFAULT_DESKTOP_WINDOW_H_DP
            .min(max_h)
            .max(MIN_DESKTOP_WINDOW_H_DP)
    } else {
        max_h
    };
    (w, h)
}

/// Coordinate-mapping mode for Desktop Dash (s-975 transition boundary; `FixedCanvas` retires in s-980).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DesktopDashViewportMode {
    /// Variable viewport: logical dp = physical px / OS scale factor, 1:1 full-window placement.
    Responsive,
    /// Explicit fixed-canvas compatibility boundary (legacy integer-fit centered board).
    // 公開API (s-980): 固定キャンバス並走境界（s-980 で撤去予定）
    #[cfg_attr(not(test), allow(dead_code))]
    FixedCanvas { canvas_w: f32, canvas_h: f32 },
}

/// Single immutable snapshot shared by Desktop Dash draw, hit, clip, IME, and surface cache.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopViewportSnapshot {
    pub physical_w: u32,
    pub physical_h: u32,
    pub scale_factor: f64,
    pub logical_w_dp: f32,
    pub logical_h_dp: f32,
    pub panel_size: PanelSize,
    pub mode: DesktopDashViewportMode,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub placement: DesktopDashScreenFit,
    pub suspended: bool,
}

impl DesktopViewportSnapshot {
    /// Build a snapshot from physical framebuffer dimensions, OS DPI scale, and viewport mode.
    pub fn from_physical(
        physical_w: u32,
        physical_h: u32,
        scale_factor: f64,
        mode: DesktopDashViewportMode,
    ) -> Self {
        let scale = sanitize_scale_factor(scale_factor);
        let suspended = physical_w == 0 || physical_h == 0;
        if suspended {
            let (canvas_w, canvas_h) = match mode {
                DesktopDashViewportMode::Responsive => (1.0, 1.0),
                DesktopDashViewportMode::FixedCanvas { canvas_w, canvas_h } => {
                    (canvas_w.max(1.0), canvas_h.max(1.0))
                }
            };
            return Self {
                physical_w,
                physical_h,
                scale_factor: scale,
                logical_w_dp: 0.0,
                logical_h_dp: 0.0,
                panel_size: PanelSize::new(0.0, 0.0),
                mode,
                canvas_w,
                canvas_h,
                placement: DesktopDashScreenFit {
                    ox: 0.0,
                    oy: 0.0,
                    pw: 0.0,
                    ph: 0.0,
                    scale: scale as f32,
                },
                suspended: true,
            };
        }

        let fb_w = physical_w as f32;
        let fb_h = physical_h as f32;
        let logical_w_dp = ((f64::from(physical_w)) / scale).max(1.0) as f32;
        let logical_h_dp = ((f64::from(physical_h)) / scale).max(1.0) as f32;
        let panel_size = PanelSize::new(logical_w_dp, logical_h_dp);

        let (canvas_w, canvas_h, placement) = match mode {
            DesktopDashViewportMode::Responsive => (
                logical_w_dp,
                logical_h_dp,
                DesktopDashScreenFit {
                    ox: 0.0,
                    oy: 0.0,
                    pw: fb_w,
                    ph: fb_h,
                    scale: scale as f32,
                },
            ),
            DesktopDashViewportMode::FixedCanvas { canvas_w, canvas_h } => {
                let cw = canvas_w.max(1.0);
                let ch = canvas_h.max(1.0);
                let fit = desktop_dash_screen_fit(fb_w, fb_h, cw, ch);
                (cw, ch, fit)
            }
        };

        Self {
            physical_w,
            physical_h,
            scale_factor: scale,
            logical_w_dp,
            logical_h_dp,
            panel_size,
            mode,
            canvas_w,
            canvas_h,
            placement,
            suspended: false,
        }
    }

    /// Screen-space orthographic projection mapping panel local XY (`±canvas/2`, y-up) to clip.
    pub fn view_proj(&self) -> Mat4 {
        if self.suspended || self.physical_w == 0 || self.physical_h == 0 {
            return Mat4::IDENTITY;
        }
        let fw = self.physical_w as f32;
        let fh = self.physical_h as f32;
        let cw = self.canvas_w.max(1.0);
        let ch = self.canvas_h.max(1.0);
        let fit = self.placement;
        let sx = 2.0 * fit.pw / (fw * cw);
        let tx = 2.0 * (fit.ox + 0.5 * fit.pw) / fw - 1.0;
        let sy = 2.0 * fit.ph / (fh * ch);
        let ty = 1.0 - 2.0 * (fit.oy + 0.5 * fit.ph) / fh;
        let z = 0.01;
        Mat4::from_cols(
            Vec4::new(sx, 0.0, 0.0, 0.0),
            Vec4::new(0.0, sy, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 0.0),
            Vec4::new(tx, ty, z, 1.0),
        )
    }

    /// Map logical canvas coordinates (top-left, y-down) to physical framebuffer pixels.
    pub fn logical_to_physical(&self, lx: f32, ly: f32) -> Option<(f32, f32)> {
        if self.suspended || !lx.is_finite() || !ly.is_finite() {
            return None;
        }
        let u = lx / self.canvas_w.max(1.0);
        let v = ly / self.canvas_h.max(1.0);
        Some((
            self.placement.ox + u * self.placement.pw,
            self.placement.oy + v * self.placement.ph,
        ))
    }

    /// Inverse-map physical cursor pixels (top-left, y-down) to logical canvas coordinates.
    ///
    /// Returns `None` while suspended or when the cursor lies outside the placement rect.
    pub fn physical_to_logical(&self, px: f32, py: f32) -> Option<(f32, f32)> {
        if self.suspended || !px.is_finite() || !py.is_finite() {
            return None;
        }
        let fit = self.placement;
        if fit.pw <= 0.0
            || fit.ph <= 0.0
            || px < fit.ox
            || py < fit.oy
            || px >= fit.ox + fit.pw
            || py >= fit.oy + fit.ph
        {
            return None;
        }
        let u = (px - fit.ox) / fit.pw;
        let v = (py - fit.oy) / fit.ph;
        Some((u * self.canvas_w, v * self.canvas_h))
    }

    /// Full viewport clip rectangle in logical canvas coordinates `[x, y, w, h]`.
    #[inline]
    pub fn clip_rect_logical(&self) -> [f32; 4] {
        if self.suspended {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, self.canvas_w, self.canvas_h]
        }
    }

    /// Full placement clip rectangle in physical framebuffer pixels `[x, y, w, h]`.
    // 公開API (s-975): 物理 px クリップ矩形（描画・テスト共有境界）
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn clip_rect_physical(&self) -> [f32; 4] {
        if self.suspended {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [
                self.placement.ox,
                self.placement.oy,
                self.placement.pw,
                self.placement.ph,
            ]
        }
    }

    /// Intersect a logical `[x, y, w, h]` rectangle with the active logical viewport clip.
    pub fn clip_logical_rect(&self, rect: [f32; 4]) -> Option<[f32; 4]> {
        if self.suspended || !rect.iter().all(|v| v.is_finite()) {
            return None;
        }
        let clip = self.clip_rect_logical();
        let x0 = rect[0].max(clip[0]);
        let y0 = rect[1].max(clip[1]);
        let x1 = (rect[0] + rect[2]).min(clip[0] + clip[2]);
        let y1 = (rect[1] + rect[3]).min(clip[1] + clip[3]);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some([x0, y0, x1 - x0, y1 - y0])
    }

    /// Convert a logical focused-field rect `[x, y, w, h]` into physical `(pos, size)` for OS IME.
    pub fn ime_cursor_area_physical(&self, logical_rect: [f32; 4]) -> Option<([f32; 2], [f32; 2])> {
        let clipped = self.clip_logical_rect(logical_rect)?;
        let (x0, y0) = self.logical_to_physical(clipped[0], clipped[1])?;
        let (x1, y1) =
            self.logical_to_physical(clipped[0] + clipped[2], clipped[1] + clipped[3])?;
        Some((
            [x0.round(), y0.round()],
            [(x1 - x0).round().max(1.0), (y1 - y0).round().max(1.0)],
        ))
    }

    /// Target 1:1 physical pixel dimensions for the static surface cache (`None` while suspended).
    #[inline]
    pub fn surface_cache_dims(&self) -> Option<(u32, u32)> {
        if self.suspended || self.placement.pw <= 0.0 || self.placement.ph <= 0.0 {
            return None;
        }
        Some((
            (self.placement.pw.round() as u32).max(1),
            (self.placement.ph.round() as u32).max(1),
        ))
    }
}

/// Outcome of committing pending resize / DPI updates at the start of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportCommitResult {
    pub changed: bool,
    pub physical_changed: bool,
    pub logical_changed: bool,
    pub suspended: bool,
}

/// Coalesces creation, `Resized`, and `ScaleFactorChanged` into at most one commit per frame.
#[derive(Clone, Debug)]
pub struct DesktopViewportController {
    active: DesktopViewportSnapshot,
    pending: Option<(u32, u32, f64)>,
    mode: DesktopDashViewportMode,
}

impl DesktopViewportController {
    /// Create a controller seeded with a safe default snapshot until the window is created.
    pub fn new(mode: DesktopDashViewportMode) -> Self {
        Self {
            active: DesktopViewportSnapshot::from_physical(960, 540, 1.0, mode),
            pending: None,
            mode,
        }
    }

    /// Active snapshot used by rendering, hit-testing, clip, IME, and surface cache.
    #[inline]
    pub fn active(&self) -> DesktopViewportSnapshot {
        self.active
    }

    /// True while a queued resize/DPI event has not yet been committed for the next frame.
    #[inline]
    pub fn has_pending_update(&self) -> bool {
        self.pending.is_some()
    }

    /// True when the latest observed physical size is 0 in either axis (minimized).
    #[inline]
    pub fn is_suspended(&self) -> bool {
        self.pending
            .map_or(self.active.suspended, |(w, h, _)| w == 0 || h == 0)
    }

    /// Apply initial dimensions immediately (window creation in `resumed`).
    pub fn apply_immediate(
        &mut self,
        physical_w: u32,
        physical_h: u32,
        scale_factor: f64,
    ) -> ViewportCommitResult {
        self.pending = Some((physical_w, physical_h, sanitize_scale_factor(scale_factor)));
        self.commit_pending()
    }

    /// Queue a `WindowEvent::Resized` update without triggering immediate relayout.
    pub fn queue_resize(&mut self, physical_w: u32, physical_h: u32) {
        let scale = self.pending.map_or(self.active.scale_factor, |(_, _, s)| s);
        self.pending = Some((physical_w, physical_h, scale));
    }

    /// Queue a `WindowEvent::ScaleFactorChanged` update without triggering immediate relayout.
    pub fn queue_scale_factor(&mut self, scale_factor: f64, fallback_physical: Option<(u32, u32)>) {
        let scale = sanitize_scale_factor(scale_factor);
        let (w, h) = self
            .pending
            .map(|(pw, ph, _)| (pw, ph))
            .or(fallback_physical)
            .unwrap_or((self.active.physical_w, self.active.physical_h));
        self.pending = Some((w, h, scale));
    }

    /// Commit at most one coalesced snapshot update for the current frame.
    pub fn commit_pending(&mut self) -> ViewportCommitResult {
        let Some((w, h, scale)) = self.pending.take() else {
            return ViewportCommitResult {
                changed: false,
                physical_changed: false,
                logical_changed: false,
                suspended: self.active.suspended,
            };
        };
        let prev = self.active;
        let next = DesktopViewportSnapshot::from_physical(w, h, scale, self.mode);
        let physical_changed = prev.physical_w != next.physical_w
            || prev.physical_h != next.physical_h
            || prev.suspended != next.suspended;
        let logical_changed = prev.suspended != next.suspended
            || (prev.canvas_w - next.canvas_w).abs() > 1e-4
            || (prev.canvas_h - next.canvas_h).abs() > 1e-4
            || (prev.scale_factor - next.scale_factor).abs() > 1e-6;
        let changed = physical_changed || logical_changed;
        self.active = next;
        ViewportCommitResult {
            changed,
            physical_changed,
            logical_changed,
            suspended: next.suspended,
        }
    }
}
