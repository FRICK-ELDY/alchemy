//! Create-world panel: template selection, session name, access level, and content rating.

use super::super::metrics::{settings_scrollbar_geom, SETTINGS_SCROLLBAR_GUTTER};
use super::super::*;

const CREATE_HEADER_H: f32 = 68.0;
const CREATE_PAD: f32 = 16.0;

/// x0148: display name for a rating band (kept out of the wire module `content_rating`).
fn rating_label(rating: ContentRating) -> &'static str {
    match rating {
        ContentRating::AllAges => "All ages",
        ContentRating::AdultSocial => "Adult social",
        ContentRating::Nsfw => "NSFW",
    }
}

/// Scroll viewport and content height for the Create-world panel (s-979).
pub(in super::super) fn create_scroll_metrics(state: &DashState) -> (Rect, f32) {
    let body = page_body_rect(state);
    let viewport = Rect::new(
        body.x + CREATE_PAD,
        body.y + CREATE_HEADER_H,
        (body.w - CREATE_PAD * 2.0).max(1.0),
        (body.h - CREATE_HEADER_H - CREATE_PAD).max(80.0),
    );
    let content_h = if viewport.w < 600.0 {
        create_narrow_content_height(state)
    } else {
        viewport.h.max(320.0)
    };
    (viewport, content_h)
}

fn create_narrow_content_height(state: &DashState) -> f32 {
    let access_rows = AccessLevel::ALL.len().div_ceil(2) as f32;
    let rating_h = if state.content_rating_picker_visible() {
        18.0 + 26.0 + 12.0
    } else {
        0.0
    };
    // Template card (40 + 4*34 + 34 = 210) + gap(12) + Session title(30) + field(68) + room_id(22)
    // + Access header(20) + access grid(rows*28) + rating + gap(14) + Start button(44) + pad(16).
    210.0 + 12.0 + 30.0 + 68.0 + 22.0 + 20.0 + access_rows * 28.0 + rating_h + 14.0 + 44.0 + 16.0
}

pub(super) fn build_home_create_view(
    out: &mut AdaptedLayout,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    let mut view = PageViewBuilder::new(out);
    let panel = Rect::new(cx, cy0, cw, ch);
    view.push_center_board(state, panel);

    view.with_clip(panel, |view| {
        let back = Rect::new(cx + CREATE_PAD, cy0 + 12.0, 88.0, 32.0);
        view.push_rect(back, state.interact(WidgetId::HomeCreateBack, BTN));
        view.push_label(
            Rect::new(back.x + 16.0, back.y + 8.0, 56.0, 18.0),
            "Back",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::HomeCreateBack, back);

        // Create panel has no left rail; keep logout reachable (chrome auth removed).
        let logout_w = 108.0_f32.min((cw - 120.0).max(72.0));
        let logout = Rect::new(cx + cw - CREATE_PAD - logout_w, cy0 + 12.0, logout_w, 32.0);
        view.push_rect(logout, state.interact(WidgetId::HomeLogout, BTN_DANGER));
        view.push_label(
            Rect::new(
                logout.x + 12.0,
                logout.y + 8.0,
                (logout.w - 24.0).max(1.0),
                18.0,
            ),
            "Log out",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::HomeLogout, logout);

        let title_x = back.x + back.w + 12.0;
        let title_w = (logout.x - title_x - 8.0).max(40.0);
        let title_text = if title_w >= 260.0 {
            "Create world - pick access, then Start"
        } else {
            "Create world"
        };
        view.push_label(
            Rect::new(title_x, cy0 + 16.0, title_w, 24.0),
            title_text,
            TEXT,
            if title_w >= 260.0 { 2.0 } else { 1.6 },
        );
        view.push_label(
            Rect::new(
                cx + CREATE_PAD,
                cy0 + 48.0,
                (cw - CREATE_PAD * 2.0).max(1.0),
                16.0,
            ),
            &state.connection.home_status,
            MUTED,
            1.0,
        );
    });

    let (viewport, content_h) = create_scroll_metrics(state);
    let max_scroll = (content_h - viewport.h).max(0.0);
    let scroll = state.page_scroll.clamp(0.0, max_scroll);
    let bar = settings_scrollbar_geom(viewport, content_h, scroll);
    let content_w = if bar.is_some() {
        (viewport.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0)
    } else {
        viewport.w
    };

    view.with_clip(viewport, |view| {
        if viewport.w < 600.0 {
            build_home_create_narrow(view, state, viewport.x, viewport.y - scroll, content_w);
        } else {
            let body_h = viewport.h.max(320.0);
            build_home_create_wide(
                view,
                state,
                viewport.x,
                viewport.y - scroll,
                content_w,
                body_h,
            );
        }
    });

    if let Some(bar) = bar {
        push_scrollbar(
            &mut view,
            state,
            bar,
            WidgetId::PageScrollTrack,
            WidgetId::PageScrollThumb,
        );
    }
}

fn build_home_create_narrow(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    x: f32,
    y0: f32,
    w: f32,
) {
    let mut y = y0;
    let tmpl_h = 204.0;
    view.push_rect(
        Rect::new(x, y, w, tmpl_h),
        Color::rgba(0.10, 0.11, 0.14, 1.0),
    );
    view.push_label(
        Rect::new(x + 12.0, y + 10.0, w - 24.0, 20.0),
        "Template",
        TEXT,
        1.4,
    );
    let templates = [
        ("Grid", true, Some(WidgetId::HomeTemplateGrid)),
        ("Platform", false, None),
        ("Blank", false, None),
        ("DebugWorld", false, None),
    ];
    let mut ty = y + 36.0;
    for (label, selected, hit) in templates {
        let row = Rect::new(x + 12.0, ty, (w - 24.0).max(1.0), 28.0);
        let base = if selected { ACCENT } else { BTN };
        view.push_rect(
            row,
            if let Some(id) = hit {
                state.interact(id, base)
            } else {
                base
            },
        );
        let mark = if selected { "(*)" } else { "( )" };
        view.push_label(
            Rect::new(row.x + 10.0, row.y + 6.0, (row.w - 20.0).max(1.0), 18.0),
            format!("{mark} {label}"),
            if selected { TEXT } else { MUTED },
            1.1,
        );
        if let Some(id) = hit {
            view.register_hit(id, row);
        }
        ty += 34.0;
    }
    view.push_label(
        Rect::new(x + 12.0, ty + 2.0, (w - 24.0).max(1.0), 22.0),
        "Only Grid is wired (DemoScene).",
        MUTED,
        1.0,
    );
    y += tmpl_h + 12.0;

    view.push_label(Rect::new(x, y, w, 20.0), "Session", TEXT, 1.4);
    y += 26.0;
    y = view.push_field(
        state,
        x,
        y,
        w,
        "Session name (display)",
        HomeField::SessionName,
        WidgetId::HomeCreateName,
    );
    view.push_label(
        Rect::new(x, y, w, 16.0),
        format!(
            "room_id={} (DemoScene on first Start)",
            state.room.home_room_id
        ),
        MUTED,
        1.0,
    );
    y += 22.0;

    view.push_label(
        Rect::new(x, y, w, 16.0),
        "Access level (who can enter)",
        TEXT,
        1.1,
    );
    y += 20.0;
    let col_w = ((w - 8.0) * 0.5).max(1.0);
    let access_rows = AccessLevel::ALL.len().div_ceil(2);
    for (i, level) in AccessLevel::ALL.iter().copied().enumerate() {
        let id = access_widget(level);
        let selected = state.room.home_access_level == level;
        let col = i % 2;
        let row_i = i / 2;
        let row = Rect::new(
            x + col as f32 * (col_w + 8.0),
            y + row_i as f32 * 28.0,
            col_w,
            24.0,
        );
        let base = if selected { ACCENT } else { BTN };
        view.push_rect(row, state.interact(id, base));
        let mark = if selected { "(*)" } else { "( )" };
        view.push_label(
            Rect::new(row.x + 6.0, row.y + 4.0, (row.w - 12.0).max(1.0), 16.0),
            format!("{mark} {}", level.label()),
            TEXT,
            0.9,
        );
        view.register_hit(id, row);
    }
    y += access_rows as f32 * 28.0 + 6.0;

    if state.content_rating_picker_visible() {
        view.push_label(
            Rect::new(x, y, w, 16.0),
            "Content rating (adult only)",
            TEXT,
            1.1,
        );
        y += 18.0;
        let n = ContentRating::ALL.len() as f32;
        let gap = 6.0;
        let rcol_w = ((w - gap * (n - 1.0)) / n).max(40.0);
        for (i, rating) in ContentRating::selectable_for(state.room.viewer_age_tier).enumerate() {
            let id = rating_widget(rating);
            let selected = state.room.home_content_rating == rating;
            let row = Rect::new(x + i as f32 * (rcol_w + gap), y, rcol_w, 26.0);
            let base = if selected { ACCENT } else { BTN };
            view.push_rect(row, state.interact(id, base));
            let mark = if selected { "(*)" } else { "( )" };
            view.push_label(
                Rect::new(row.x + 6.0, row.y + 4.0, (row.w - 12.0).max(1.0), 16.0),
                format!("{mark} {}", rating_label(rating)),
                TEXT,
                0.9,
            );
            view.register_hit(id, row);
        }
        y += 32.0;
    }

    y += 10.0;
    let start = Rect::new(x, y, w, 40.0);
    view.push_rect(start, state.interact(WidgetId::HomeStartSession, ACCENT));
    view.push_label(
        Rect::new(
            start.x + 12.0,
            start.y + 10.0,
            (start.w - 24.0).max(1.0),
            22.0,
        ),
        "Start session",
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::HomeStartSession, start);
}

fn build_home_create_wide(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    x0: f32,
    body_y: f32,
    total_w: f32,
    body_h: f32,
) {
    let gap = 16.0;
    let left_w = (total_w - gap) * 0.38;
    let right_w = (total_w - gap) - left_w;
    let left_x = x0;
    let right_x = left_x + left_w + gap;
    let start_h = 40.0;

    view.push_rect(
        Rect::new(left_x, body_y, left_w, body_h),
        Color::rgba(0.10, 0.11, 0.14, 1.0),
    );
    view.push_label(
        Rect::new(left_x + 12.0, body_y + 12.0, left_w - 24.0, 20.0),
        "Template",
        TEXT,
        1.5,
    );
    let templates = [
        ("Grid", true, Some(WidgetId::HomeTemplateGrid)),
        ("Platform", false, None),
        ("Blank", false, None),
        ("DebugWorld", false, None),
    ];
    let mut ty = body_y + 40.0;
    for (label, selected, hit) in templates {
        let row = Rect::new(left_x + 12.0, ty, left_w - 24.0, 28.0);
        let base = if selected { ACCENT } else { BTN };
        view.push_rect(
            row,
            if let Some(id) = hit {
                state.interact(id, base)
            } else {
                base
            },
        );
        let mark = if selected { "(*)" } else { "( )" };
        let color = if selected { TEXT } else { MUTED };
        view.push_label(
            Rect::new(row.x + 10.0, row.y + 6.0, row.w - 20.0, 18.0),
            format!("{mark} {label}"),
            color,
            1.1,
        );
        if let Some(id) = hit {
            view.register_hit(id, row);
        }
        ty += 34.0;
    }
    view.push_label(
        Rect::new(left_x + 12.0, ty + 4.0, left_w - 24.0, 32.0),
        "Only Grid is wired (DemoScene).",
        MUTED,
        1.0,
    );

    let start_y = body_y + body_h - start_h - 8.0;
    let start = Rect::new(left_x + 12.0, start_y, left_w - 24.0, start_h);
    // x0123: XR (home_session_actions_enabled=false) still hits Start; surface delegates to Desktop.
    view.push_rect(start, state.interact(WidgetId::HomeStartSession, ACCENT));
    view.push_label(
        Rect::new(start.x + 12.0, start.y + 10.0, start.w - 24.0, 22.0),
        "Start session",
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::HomeStartSession, start);

    view.push_rect(
        Rect::new(right_x, body_y, right_w, body_h),
        Color::rgba(0.10, 0.11, 0.14, 1.0),
    );
    view.push_label(
        Rect::new(right_x + 12.0, body_y + 10.0, right_w - 24.0, 18.0),
        "Session",
        TEXT,
        1.4,
    );

    let mut ry = view.push_field(
        state,
        right_x + 12.0,
        body_y + 32.0,
        right_w - 24.0,
        "Session name (display)",
        HomeField::SessionName,
        WidgetId::HomeCreateName,
    );
    view.push_label(
        Rect::new(right_x + 12.0, ry, right_w - 24.0, 14.0),
        format!(
            "room_id={} (minted for this Create; DemoScene on first Start)",
            state.room.home_room_id
        ),
        MUTED,
        1.0,
    );
    ry += 20.0;

    view.push_label(
        Rect::new(right_x + 12.0, ry, right_w - 24.0, 16.0),
        "Access level (who can enter)",
        TEXT,
        1.1,
    );
    ry += 18.0;

    let access_rows = AccessLevel::ALL.len().div_ceil(2);
    // x0148: adult-only content-rating picker sits under the access grid; reserve its band so
    // the grid shrinks (row step clamps to 22..=28; `avail` floors at 24 px/row) instead of the
    // picker falling off the panel (`x0148_create_panel_picker_fits_inside_panel`).
    const RATING_ROW_H: f32 = 22.0;
    let rating_picker = state.content_rating_picker_visible();
    let rating_reserve = if rating_picker {
        18.0 + RATING_ROW_H + 6.0
    } else {
        0.0
    };
    let avail = (body_y + body_h - 8.0 - ry - rating_reserve).max(24.0 * access_rows as f32);
    let row_step = (avail / access_rows as f32).clamp(22.0, 28.0);
    let row_h = (row_step - 2.0).max(20.0);
    let col_w = (right_w - 24.0 - 8.0) * 0.5;
    for (i, level) in AccessLevel::ALL.iter().copied().enumerate() {
        let id = access_widget(level);
        let selected = state.room.home_access_level == level;
        let col = i % 2;
        let row_i = i / 2;
        let row = Rect::new(
            right_x + 12.0 + col as f32 * (col_w + 8.0),
            ry + row_i as f32 * row_step,
            col_w,
            row_h,
        );
        let base = if selected { ACCENT } else { BTN };
        view.push_rect(row, state.interact(id, base));
        let mark = if selected { "(*)" } else { "( )" };
        view.push_label(
            Rect::new(row.x + 6.0, row.y + 4.0, row.w - 12.0, 16.0),
            format!("{mark} {}", level.label()),
            TEXT,
            0.9,
        );
        view.register_hit(id, row);
    }

    if rating_picker {
        let ry = ry + access_rows as f32 * row_step + 6.0;
        view.push_label(
            Rect::new(right_x + 12.0, ry, right_w - 24.0, 16.0),
            "Content rating (adult only)",
            TEXT,
            1.1,
        );
        let ry = ry + 18.0;
        let n = ContentRating::ALL.len() as f32;
        let gap = 6.0;
        let col_w = ((right_w - 24.0 - gap * (n - 1.0)) / n).max(40.0);
        // Only bands this viewer may hold; defence in depth with `DashState` clamp.
        for (i, rating) in ContentRating::selectable_for(state.room.viewer_age_tier).enumerate() {
            let id = rating_widget(rating);
            let selected = state.room.home_content_rating == rating;
            let row = Rect::new(
                right_x + 12.0 + i as f32 * (col_w + gap),
                ry,
                col_w,
                RATING_ROW_H,
            );
            let base = if selected { ACCENT } else { BTN };
            view.push_rect(row, state.interact(id, base));
            let mark = if selected { "(*)" } else { "( )" };
            view.push_label(
                Rect::new(row.x + 6.0, row.y + 3.0, row.w - 12.0, 16.0),
                format!("{mark} {}", rating_label(rating)),
                TEXT,
                0.9,
            );
            view.register_hit(id, row);
        }
    }
}
