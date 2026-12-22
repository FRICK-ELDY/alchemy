//! Pre-auth display & lightweight preferences panel (s-987).
//!
//! Guarantees:
//! - Exposes only pre-auth display preferences (reduced motion, lightweight display, close)
//!   without opening post-auth Settings categories or altering connection endpoints.
//! - Covers the full canvas with a translucent backdrop so background Welcome / Sign-in controls
//!   cannot be accidentally triggered while the panel is open.
//! - Keeps all hit targets inside `[0, canvas_w] × [0, canvas_h]` and preserves `hit == paint`.
//!
//! Non-guarantees:
//! - Post-auth Settings categories (Locomotion, Laser, Voice, Connection, Server Operator, Safety,
//!   Debug).
//! - Optional garden scenery staging internals (consumed by `gateway_scene/scenery/`, s-985).

use super::super::*;

const PANEL_MAX_W: f32 = 440.0;
const PANEL_MIN_W: f32 = 280.0;
const PANEL_H: f32 = 264.0;
const PAD: f32 = 20.0;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 12.0;

fn push_prefs_button(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    rect: Rect,
    id: WidgetId,
    base: Color,
    label: &str,
) {
    let color = state.interact(id, base);
    if state.gateway_prefs_focus == Some(id) {
        view.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::card_selected_payload()),
            Some(crate::spatial_lens::glass::select_ring_border_packed()),
        );
    } else {
        view.push_control(rect, color);
    }
    view.push_label(
        Rect::new(
            rect.x + 14.0,
            rect.y + (rect.h - 20.0) * 0.5,
            (rect.w - 28.0).max(1.0),
            20.0,
        ),
        label,
        TEXT,
        1.25,
    );
    view.register_hit(id, rect);
}

/// Build the pre-auth display preferences modal overlay (`PageOverlayKind::GatewayPrefs`).
pub(crate) fn build_gateway_prefs_view(out: &mut AdaptedLayout, state: &DashState) {
    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    let mut view = PageViewBuilder::new(out);

    let full = Rect::new(0.0, 0.0, w, h);
    view.push_rect(full, Color::rgba(0.02, 0.03, 0.05, 0.72));
    view.register_hit(WidgetId::GatewayPrefsBackdrop, full);

    let avail_w = (w - 24.0).max(1.0);
    let avail_h = (h - 24.0).max(1.0);
    let pw = avail_w.min(PANEL_MAX_W).max(avail_w.min(PANEL_MIN_W));
    let ph = avail_h.min(PANEL_H);
    let px = ((w - pw) * 0.5).max(0.0);
    let py = ((h - ph) * 0.45).max(0.0);
    let panel = Rect::new(px, py, pw, ph);
    view.push_shell(panel, BG);
    view.register_hit(WidgetId::GatewayPrefsPanel, panel);

    let pad = PAD.min(pw * 0.08);
    let inner_w = (pw - pad * 2.0).max(1.0);
    let x = px + pad;
    let mut y = py + 18.0;

    let locale = state.locale;
    view.with_clip(panel, |view| {
        view.push_label(
            Rect::new(x, y, inner_w, 24.0),
            gateway_i18n::prefs_title(locale),
            TEXT,
            1.8,
        );
        y += 28.0;
        view.push_label(
            Rect::new(x, y, inner_w, 18.0),
            gateway_i18n::prefs_subtitle(locale),
            MUTED,
            0.95,
        );
        y += 26.0;

        let motion_rect = Rect::new(x, y, inner_w, ROW_H);
        let motion_base = if state.reduced_motion { ACCENT } else { BTN };
        let motion_label = gateway_i18n::prefs_reduced_motion(locale, state.reduced_motion);
        push_prefs_button(
            view,
            state,
            motion_rect,
            WidgetId::GatewayPrefsReducedMotion,
            motion_base,
            motion_label,
        );
        y += ROW_H + ROW_GAP;

        let light_rect = Rect::new(x, y, inner_w, ROW_H);
        let light_base = if state.lightweight_display {
            ACCENT
        } else {
            BTN
        };
        let light_label =
            gateway_i18n::prefs_lightweight_display(locale, state.lightweight_display);
        push_prefs_button(
            view,
            state,
            light_rect,
            WidgetId::GatewayPrefsLightweightDisplay,
            light_base,
            light_label,
        );
        y += ROW_H + ROW_GAP + 6.0;

        let close_w = 148.0_f32.min(inner_w);
        let close_h = 40.0_f32.min((py + ph - y - 12.0).max(28.0));
        let close_rect = Rect::new(x + inner_w - close_w, y, close_w, close_h);
        push_prefs_button(
            view,
            state,
            close_rect,
            WidgetId::GatewayPrefsClose,
            BTN,
            gateway_i18n::prefs_close(locale),
        );
    });
}
