//! Settings split shell: left category rail, category dispatch, and right-pane scrollbar.

use super::super::metrics::{settings_content_height, settings_split_rects};
use super::super::*;
use super::connection::paint_settings_connection;
use super::general::{
    paint_settings_debug, paint_settings_interface, paint_settings_laser,
    paint_settings_locomotion, paint_settings_safety, paint_settings_server_operator,
};
use super::voice::paint_settings_voice;

fn paint_settings_left_rail(view: &mut PageViewBuilder<'_>, state: &DashState, left: Rect) {
    let pad = 14.0;
    let btn_w = (left.w - pad * 2.0).max(1.0);
    let mut y = left.y + 16.0;
    view.push_label(
        Rect::new(left.x + pad, y, btn_w, 22.0),
        "Settings",
        TEXT,
        1.6,
    );
    y += 32.0;

    let btn_h = 34.0;
    let gap = 6.0;
    for cat in SettingsCategory::ALL {
        let id = cat.widget_id();
        let rect = Rect::new(left.x + pad, y, btn_w, btn_h);
        let active = state.settings_category == cat;
        let fill = if active {
            state.interact(id, ACCENT)
        } else {
            state.interact(id, BTN)
        };
        view.push_control(rect, fill);
        view.push_label(
            Rect::new(rect.x + 12.0, rect.y + 8.0, (rect.w - 24.0).max(1.0), 18.0),
            cat.label(),
            TEXT,
            1.15,
        );
        view.register_hit(id, rect);
        y += btn_h + gap;
    }
}

pub(crate) fn build_settings_view(out: &mut AdaptedLayout, state: &DashState) {
    let panel = state.settings_panel_rect();
    let (left, right) = settings_split_rects(panel);
    let content_h = settings_content_height(state);
    let max_scroll = (content_h - right.h).max(0.0);
    let scroll = state.settings_scroll.clamp(0.0, max_scroll);
    let cx = right.x;
    let cw = right.w;
    let y0 = right.y + 16.0 - scroll;
    let mut view = PageViewBuilder::new(out);

    view.push_center_board(state, left);
    view.with_clip(left, |view| {
        paint_settings_left_rail(view, state, left);
    });

    view.push_center_board(state, right);
    view.with_clip(right, |view| match state.settings_category {
        SettingsCategory::Locomotion => paint_settings_locomotion(view, state, cx, y0, cw),
        SettingsCategory::Interface => paint_settings_interface(view, state, cx, y0, cw),
        SettingsCategory::Laser => paint_settings_laser(view, state, cx, y0, cw),
        SettingsCategory::Voice => paint_settings_voice(view, state, cx, y0, cw),
        SettingsCategory::Connection => paint_settings_connection(view, state, cx, y0, cw),
        SettingsCategory::ServerOperator => {
            paint_settings_server_operator(view, state, cx, y0, cw);
        }
        SettingsCategory::Safety => paint_settings_safety(view, state, cx, y0, cw),
        SettingsCategory::Debug => paint_settings_debug(view, state, cx, y0, cw),
    });

    // Resonite-style scrollbar (outside content clip so the thumb stays visible).
    if let Some(bar) = super::super::metrics::settings_scrollbar_geom(right, content_h, scroll) {
        let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
        let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
        let pill = |r: Rect| {
            let radius = 0.5 * r.w.min(r.h);
            crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
        };
        view.push_rect_styled(
            bar.track,
            state.interact(WidgetId::SettingsScrollTrack, track_base),
            Some(pill(bar.track)),
            None,
        );
        view.register_hit(WidgetId::SettingsScrollTrack, bar.track);
        view.push_rect_styled(
            bar.thumb,
            state.interact(WidgetId::SettingsScrollThumb, thumb_base),
            Some(pill(bar.thumb)),
            None,
        );
        view.register_hit(WidgetId::SettingsScrollThumb, bar.thumb);
    }
}
