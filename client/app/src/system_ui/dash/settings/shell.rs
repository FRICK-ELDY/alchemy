//! Settings split shell: wide 2-pane rail+detail, narrow 1-pane list↔detail with Back, and scrollbar.

use super::super::metrics::{
    settings_content_height, settings_is_narrow, settings_scrollbar_geom, settings_split_rects,
    SETTINGS_NARROW_HEADER_H, SETTINGS_SCROLLBAR_GUTTER,
};
use super::super::*;
use super::connection::paint_settings_connection;
use super::general::{
    paint_settings_debug, paint_settings_laser, paint_settings_locomotion, paint_settings_safety,
    paint_settings_server_operator,
};
use super::interface::paint_settings_interface;
use super::voice::paint_settings_voice;

fn paint_settings_left_rail(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    left: Rect,
    scroll: f32,
) {
    let pad = 14.0;
    let btn_w = (left.w - pad * 2.0).max(1.0);
    let mut y = left.y + 16.0 - scroll;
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

fn paint_settings_category_body(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    match state.settings_category {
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
    }
}

pub(crate) fn build_settings_view(out: &mut AdaptedLayout, state: &DashState) {
    let panel = state.settings_panel_rect();
    let content_h = settings_content_height(state);
    let mut view = PageViewBuilder::new(out);

    if settings_is_narrow(panel) {
        view.push_center_board(state, panel);
        if !state.settings_narrow_detail {
            let max_scroll = (content_h - panel.h).max(0.0);
            let scroll = state.settings_scroll.clamp(0.0, max_scroll);
            let bar = settings_scrollbar_geom(panel, content_h, scroll);
            let list_w = if bar.is_some() {
                (panel.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0)
            } else {
                panel.w
            };
            let list_rect = Rect::new(panel.x, panel.y, list_w, panel.h);
            view.with_clip(panel, |view| {
                paint_settings_left_rail(view, state, list_rect, scroll);
            });
            if let Some(bar) = bar {
                push_scrollbar(
                    &mut view,
                    state,
                    bar,
                    WidgetId::SettingsScrollTrack,
                    WidgetId::SettingsScrollThumb,
                );
            }
            return;
        }

        // Narrow detail: fixed Back header + scrollable category body (s-979).
        let header = Rect::new(panel.x, panel.y, panel.w, SETTINGS_NARROW_HEADER_H);
        let back_btn = Rect::new(header.x + 12.0, header.y + 6.0, 112.0, 32.0);
        view.push_control(back_btn, state.interact(WidgetId::SettingsBack, BTN));
        view.push_label(
            Rect::new(back_btn.x + 10.0, back_btn.y + 7.0, 92.0, 18.0),
            "< Settings",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::SettingsBack, back_btn);
        let title_x = back_btn.x + back_btn.w + 12.0;
        let title_w = (header.x + header.w - title_x - 12.0).max(1.0);
        view.push_label(
            Rect::new(title_x, header.y + 11.0, title_w, 22.0),
            state.settings_category.label(),
            TEXT,
            1.4,
        );

        let detail = Rect::new(
            panel.x,
            panel.y + SETTINGS_NARROW_HEADER_H,
            panel.w,
            (panel.h - SETTINGS_NARROW_HEADER_H).max(1.0),
        );
        let max_scroll = (content_h - detail.h).max(0.0);
        let scroll = state.settings_scroll.clamp(0.0, max_scroll);
        let bar = settings_scrollbar_geom(detail, content_h, scroll);
        let cw = if bar.is_some() {
            (detail.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0)
        } else {
            detail.w
        };
        let y0 = detail.y + 16.0 - scroll;
        view.with_clip(detail, |view| {
            paint_settings_category_body(view, state, detail.x, y0, cw);
        });
        if let Some(bar) = bar {
            push_scrollbar(
                &mut view,
                state,
                bar,
                WidgetId::SettingsScrollTrack,
                WidgetId::SettingsScrollThumb,
            );
        }
        return;
    }

    let (left, right) = settings_split_rects(panel);
    let max_scroll = (content_h - right.h).max(0.0);
    let scroll = state.settings_scroll.clamp(0.0, max_scroll);
    let bar = settings_scrollbar_geom(right, content_h, scroll);
    let cw = if bar.is_some() {
        (right.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0)
    } else {
        right.w
    };
    let cx = right.x;
    let y0 = right.y + 16.0 - scroll;

    view.push_center_board(state, left);
    view.with_clip(left, |view| {
        paint_settings_left_rail(view, state, left, 0.0);
    });

    view.push_center_board(state, right);
    view.with_clip(right, |view| {
        paint_settings_category_body(view, state, cx, y0, cw);
    });

    if let Some(bar) = bar {
        push_scrollbar(
            &mut view,
            state,
            bar,
            WidgetId::SettingsScrollTrack,
            WidgetId::SettingsScrollThumb,
        );
    }
}
