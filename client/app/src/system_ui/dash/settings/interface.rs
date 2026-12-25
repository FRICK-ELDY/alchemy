//! Settings Interface category: idle controls hint, reduced motion, lightweight display, and FPS HUD (s-987).

use super::super::*;

/// Height of the Interface settings category body (kept in sync with `paint_settings_interface`).
pub(crate) const SETTINGS_INTERFACE_H: f32 = 248.0;

fn paint_toggle_row(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    rect: Rect,
    id: WidgetId,
    enabled: bool,
    label: &str,
) {
    let base = if enabled { ACCENT } else { BTN };
    view.push_rect(rect, state.interact(id, base));
    view.push_label(
        Rect::new(rect.x + 16.0, rect.y + 10.0, (rect.w - 32.0).max(1.0), 22.0),
        label,
        TEXT,
        1.35,
    );
    view.register_hit(id, rect);
}

pub(super) fn paint_settings_interface(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    let btn_w = (cw - 48.0).clamp(1.0, 520.0);
    view.push_label(
        Rect::new(cx + 24.0, y0, (cw - 48.0).max(1.0), 22.0),
        "Interface",
        TEXT,
        1.8,
    );
    view.push_label(
        Rect::new(cx + 24.0, y0 + 26.0, (cw - 48.0).max(1.0), 28.0),
        "Display, motion, and optional diagnostics (saved locally; no network traffic).",
        MUTED,
        1.0,
    );

    paint_toggle_row(
        view,
        state,
        Rect::new(cx + 24.0, y0 + 60.0, btn_w, 40.0),
        WidgetId::SettingsDesktopHudHelpToggle,
        state.show_desktop_hud_help,
        if state.show_desktop_hud_help {
            "Idle controls hint (Desktop): ON"
        } else {
            "Idle controls hint (Desktop): OFF"
        },
    );
    paint_toggle_row(
        view,
        state,
        Rect::new(cx + 24.0, y0 + 108.0, btn_w, 40.0),
        WidgetId::SettingsReducedMotionToggle,
        state.reduced_motion,
        if state.reduced_motion {
            "Reduced motion: ON"
        } else {
            "Reduced motion: OFF"
        },
    );
    paint_toggle_row(
        view,
        state,
        Rect::new(cx + 24.0, y0 + 156.0, btn_w, 40.0),
        WidgetId::SettingsLightweightDisplayToggle,
        state.lightweight_display,
        if state.lightweight_display {
            "Lightweight display: ON"
        } else {
            "Lightweight display: OFF"
        },
    );
    paint_toggle_row(
        view,
        state,
        Rect::new(cx + 24.0, y0 + 204.0, btn_w, 40.0),
        WidgetId::SettingsShowFpsHudToggle,
        state.show_fps_hud,
        if state.show_fps_hud {
            "FPS diagnostic HUD: ON"
        } else {
            "FPS diagnostic HUD: OFF"
        },
    );
}
