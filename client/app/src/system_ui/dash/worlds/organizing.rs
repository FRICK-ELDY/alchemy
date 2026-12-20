//! MainHub Organizing tab (Popular worlds stub, My worlds list, Host/Create, scrollbar).

use super::super::*;

const MAIN_MY_WORLD_ROW_IDS: [WidgetId; 8] = [
    WidgetId::MainMyWorldRow0,
    WidgetId::MainMyWorldRow1,
    WidgetId::MainMyWorldRow2,
    WidgetId::MainMyWorldRow3,
    WidgetId::MainMyWorldRow4,
    WidgetId::MainMyWorldRow5,
    WidgetId::MainMyWorldRow6,
    WidgetId::MainMyWorldRow7,
];

pub(super) fn build_main_hub_organizing_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    ch: f32,
) {
    let body = Rect::new(cx, y0, cw, ch);
    // Outer float shell already paints the board; skip flat fill so corners stay (x0142).
    if !state.connection.shell.float_chrome_bars() {
        view.push_rect(body, Color::rgba(0.12, 0.13, 0.16, 1.0));
    }

    let content_h = organizing_content_height(state);
    let max_body_scroll = (content_h - ch).max(0.0);
    let scroll = state.organizing_scroll.clamp(0.0, max_body_scroll);
    let bar = super::super::metrics::settings_scrollbar_geom(body, content_h, scroll);
    // Reserve right gutter when the scrollbar is shown so cards / Refresh never sit under it.
    let content_w = if bar.is_some() {
        (cw - super::super::metrics::SETTINGS_SCROLLBAR_W
            - super::super::metrics::SETTINGS_SCROLLBAR_MARGIN * 2.0)
            .max(1.0)
    } else {
        cw
    };
    let mut y = y0 - scroll;

    // Primary overflow mask: scissor body like Settings (Host / Create stay reachable).
    view.with_clip(body, |view| {
        view.push_label(
            Rect::new(cx, y, content_w, 18.0),
            "Popular worlds",
            TEXT,
            1.4,
        );
        y += 24.0;
        view.push_rect(
            Rect::new(cx, y, content_w, 56.0),
            Color::rgba(0.10, 0.11, 0.14, 1.0),
        );
        view.push_label(
            Rect::new(cx + 12.0, y + 12.0, (content_w - 24.0).max(0.0), 16.0),
            "Popular catalog is not connected yet.",
            MUTED,
            1.1,
        );
        view.push_label(
            Rect::new(cx + 12.0, y + 32.0, (content_w - 24.0).max(0.0), 16.0),
            "Coming soon - templates to host from will appear here.",
            MUTED,
            1.0,
        );
        y += 68.0;

        view.push_label(
            Rect::new(cx, y, content_w * 0.55, 18.0),
            "My worlds",
            TEXT,
            1.4,
        );
        let refresh = Rect::new(cx + content_w - 100.0, y - 4.0, 100.0, 28.0);
        view.push_rect(refresh, state.interact(WidgetId::MainHubRefresh, BTN));
        view.push_label(
            Rect::new(refresh.x + 16.0, refresh.y + 6.0, 68.0, 16.0),
            "Refresh",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::MainHubRefresh, refresh);
        y += 28.0;

        let row_h = 32.0;
        let gap = 4.0;
        let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
        debug_assert_eq!(visible, MAIN_MY_WORLD_ROW_IDS.len());
        let max_scroll = state.room.worlds_rooms.len().saturating_sub(visible);
        let start = state.room.worlds_catalog_scroll.min(max_scroll);
        let shown = state.room.worlds_rooms.len().min(visible).max(1);
        let list_h = 8.0 + shown as f32 * (row_h + gap) + 4.0;
        let list = Rect::new(cx, y, content_w, list_h);
        view.push_rect(list, Color::rgba(0.10, 0.11, 0.14, 1.0));
        if state.room.worlds_rooms.is_empty() {
            view.push_label(
                Rect::new(cx + 12.0, y + 20.0, (content_w - 24.0).max(0.0), 40.0),
                "No owned worlds yet. Create one below, or Refresh after Hosting.",
                MUTED,
                1.1,
            );
        } else {
            for (vis_i, &id) in MAIN_MY_WORLD_ROW_IDS.iter().enumerate().take(visible) {
                let room_i = start + vis_i;
                let Some((room_id, visibility, _role, _owner)) =
                    state.room.worlds_rooms.get(room_i)
                else {
                    break;
                };
                let ry = y + 8.0 + vis_i as f32 * (row_h + gap);
                let r = Rect::new(cx + 8.0, ry, (content_w - 16.0).max(0.0), row_h);
                let selected = state.room.worlds_selected.as_deref() == Some(room_id.as_str());
                let base = if selected { ACCENT } else { BTN };
                view.push_rect(r, state.interact(id, base));
                view.push_label(
                    Rect::new(r.x + 8.0, r.y + 8.0, (r.w - 16.0).max(0.0), 16.0),
                    format!("{room_id} - {visibility}"),
                    TEXT,
                    1.0,
                );
                view.register_hit(id, r);
            }
            if max_scroll > 0 {
                view.push_label(
                    Rect::new(
                        cx + 12.0,
                        y + list_h - 18.0,
                        (content_w - 24.0).max(0.0),
                        14.0,
                    ),
                    format!(
                        "{}-{} / {} (row scroll)",
                        start + 1,
                        (start + visible).min(state.room.worlds_rooms.len()),
                        state.room.worlds_rooms.len()
                    ),
                    MUTED,
                    0.9,
                );
            }
        }
        y += list_h + 8.0;

        let host = Rect::new(cx, y, content_w.min(280.0), 36.0);
        // tuple: (room_id, visibility, role_hint, owner_sub)
        let host_enabled = state.room.worlds_selected.as_ref().is_some_and(|sel| {
            state
                .room
                .worlds_rooms
                .iter()
                .any(|(id, _, role, _)| id == sel && role == "owner")
        });
        let host_c = if host_enabled { ACCENT } else { BTN };
        view.push_rect(host, state.interact(WidgetId::WorldsHostRoom, host_c));
        view.push_label(
            Rect::new(host.x + 12.0, host.y + 10.0, host.w - 24.0, 16.0),
            "Host this room",
            TEXT,
            1.3,
        );
        if host_enabled {
            view.register_hit(WidgetId::WorldsHostRoom, host);
        }
        y += 48.0;

        let create = Rect::new(cx, y, content_w.min(320.0), 44.0);
        view.push_rect(create, state.interact(WidgetId::MainHubCreateWorld, ACCENT));
        view.push_label(
            Rect::new(create.x + 14.0, create.y + 8.0, create.w - 28.0, 16.0),
            "Create new world",
            TEXT,
            1.4,
        );
        view.push_label(
            Rect::new(create.x + 14.0, create.y + 26.0, create.w - 28.0, 14.0),
            "Grid space and templates",
            MUTED,
            1.0,
        );
        view.register_hit(WidgetId::MainHubCreateWorld, create);
    });

    // Resonite-style scrollbar (outside content clip so the thumb stays visible).
    if let Some(bar) = bar {
        let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
        let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
        let pill = |r: Rect| {
            let radius = 0.5 * r.w.min(r.h);
            crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
        };
        view.push_rect_styled(
            bar.track,
            state.interact(WidgetId::OrganizingScrollTrack, track_base),
            Some(pill(bar.track)),
            None,
        );
        view.register_hit(WidgetId::OrganizingScrollTrack, bar.track);
        view.push_rect_styled(
            bar.thumb,
            state.interact(WidgetId::OrganizingScrollThumb, thumb_base),
            Some(pill(bar.thumb)),
            None,
        );
        view.register_hit(WidgetId::OrganizingScrollThumb, bar.thumb);
    }
}
