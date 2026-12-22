//! Desktop screen-space fit/projection and XR board world-matrix pose helpers.

use glam::{Mat4, Quat, Vec3, Vec4};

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
/// Legacy fixed-canvas compatibility helper (retires in s-980).
// テスト専用 (s-980): 固定キャンバス互換ヘルパー（s-980 で撤去予定）
#[cfg_attr(not(test), allow(dead_code))]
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
/// Legacy fixed-canvas compatibility helper (retires in s-980).
// テスト専用 (s-980): 固定キャンバス互換ヘルパー（s-980 で撤去予定）
#[cfg_attr(not(test), allow(dead_code))]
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
