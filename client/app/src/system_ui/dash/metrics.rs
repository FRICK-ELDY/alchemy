//! Pure layout metrics for Dash page overlays (no paint).
//!
//! Guarantees: deterministic from DashState / constants; no I/O.

use super::*;

/// Settings Laser layout (single SSoT for rebuild + content height - x00ee).
pub(super) const SETTINGS_LASER_Y: f32 = 236.0;
/// Offset from `SETTINGS_LASER_Y` to first float row (title + ShowInDesktop + gap).
pub(super) const SETTINGS_LASER_ROWS_TOP: f32 = 80.0;
pub(super) const SETTINGS_LASER_ROW_H: f32 = 54.0;
pub(super) const SETTINGS_LASER_PAD_AFTER: f32 = 12.0;

pub(super) fn settings_laser_block_h() -> f32 {
    SETTINGS_LASER_ROWS_TOP
        + (LaserFloatParam::ALL.len() as f32) * SETTINGS_LASER_ROW_H
        + SETTINGS_LASER_PAD_AFTER
}

/// ShowInDesktop / Reset widths for one Settings row. Never panics; never overflows `row_w`.
pub(super) fn laser_show_reset_widths(row_w: f32) -> (f32, f32, f32) {
    let gap = 12.0_f32;
    if row_w <= 0.0 {
        return (0.0, gap, 0.0);
    }
    if row_w < gap + 40.0 {
        return (row_w, gap, 0.0);
    }
    let mut reset_w = if row_w < 200.0 {
        // Prefer ≤72 without `clamp(72, cap)` (cap may be <72 on narrow rows).
        (row_w * 0.4).min(72.0)
    } else {
        (row_w * 0.35).clamp(120.0, 168.0)
    };
    reset_w = reset_w.min(row_w - gap).max(0.0);
    let show_w = (row_w - reset_w - gap).clamp(0.0, 360.0);
    debug_assert!(show_w + gap + reset_w <= row_w + 1e-3);
    (show_w, gap, reset_w)
}

pub(super) fn settings_server_operator_y() -> f32 {
    SETTINGS_LASER_Y + settings_laser_block_h()
}

/// Organizing body content height (from body top). Keep in sync with
/// [`build_main_hub_organizing_view`] offsets (Popular + My worlds window + Host + Create).
pub(super) fn organizing_content_height(state: &DashState) -> f32 {
    const ROW_H: f32 = 32.0;
    const GAP: f32 = 4.0;
    let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
    let shown = state.worlds_rooms.len().min(visible).max(1);
    let list_h = 8.0 + shown as f32 * (ROW_H + GAP) + 4.0;
    // Popular title+card, My worlds header, list, Host row gap, Create, bottom pad.
    24.0 + 68.0 + 28.0 + list_h + 48.0 + 44.0 + 12.0
}

/// Local content height for Settings (from panel top). Derived from layout offsets -
/// includes optional in-session status banner under Server Operator.
pub(super) fn settings_content_height(state: &DashState) -> f32 {
    let so = settings_server_operator_y();
    let adv = if state.session_shell_active() && !state.home_status.is_empty() {
        so + 152.0
    } else {
        so + 124.0
    };
    let btn = adv + 108.0;
    let hier_rows = if state.hierarchy_rows.is_empty() {
        1.0
    } else {
        state.hierarchy_rows.len().min(8) as f32
    };
    let hierarchy = 36.0 + 32.0 + (hier_rows * 29.0) + 8.0;
    let xray = if state.epoch_xray_text.is_empty() {
        0.0
    } else {
        120.0
    };
    // join/start row + status + Hierarchy + optional X-Ray + bottom pad
    btn + 48.0 + 18.0 + hierarchy + xray + 12.0
}

/// Center body metrics shared by all page overlays (Settings / Home / Exit /
/// MainHub / Room / Inventory / Step1 / Federation stub).
pub(super) fn page_body_rect(state: &DashState) -> Rect {
    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    let show_bottom_tabs = matches!(
        state.shell,
        OnboardingShell::Dash | OnboardingShell::MainHub
    );
    let by = if show_bottom_tabs { h - BOTTOM_H } else { h };
    let cy0 = TOP_H + 24.0;
    let cy1 = by - 24.0;
    let ch = (cy1 - cy0).max(80.0);
    let cx = w * 0.12;
    let cw = w * 0.76;
    Rect::new(cx, cy0, cw, ch)
}
