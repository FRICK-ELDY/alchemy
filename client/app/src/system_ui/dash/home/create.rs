//! Create-world panel: template selection, session name, access level, and content rating.

use super::super::*;

/// x0148: display name for a rating band (kept out of the wire module `content_rating`).
fn rating_label(rating: ContentRating) -> &'static str {
    match rating {
        ContentRating::AllAges => "All ages",
        ContentRating::AdultSocial => "Adult social",
        ContentRating::Nsfw => "NSFW",
    }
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
    let panel_h = ch.min(460.0);
    let panel = Rect::new(cx, cy0, cw, panel_h);
    view.push_center_board(state, panel);
    view.with_clip(panel, |view| {
        build_home_create_body(view, state, cx, cy0, cw, panel_h);
    });
}

fn build_home_create_body(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    panel_h: f32,
) {
    let back = Rect::new(cx + 16.0, cy0 + 12.0, 88.0, 32.0);
    view.push_rect(back, state.interact(WidgetId::HomeCreateBack, BTN));
    view.push_label(
        Rect::new(back.x + 16.0, back.y + 8.0, 56.0, 18.0),
        "Back",
        TEXT,
        1.2,
    );
    view.register_hit(WidgetId::HomeCreateBack, back);

    // Create panel has no left rail; keep logout reachable (chrome auth removed).
    let logout = Rect::new(cx + cw - 16.0 - 120.0, cy0 + 12.0, 120.0, 32.0);
    view.push_rect(logout, state.interact(WidgetId::HomeLogout, BTN_DANGER));
    view.push_label(
        Rect::new(logout.x + 16.0, logout.y + 8.0, 88.0, 18.0),
        "Log out",
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::HomeLogout, logout);

    view.push_label(
        Rect::new(cx + 120.0, cy0 + 16.0, (cw - 260.0).max(80.0), 24.0),
        "Create world - pick access, then Start",
        TEXT,
        2.0,
    );
    view.push_label(
        Rect::new(cx + 24.0, cy0 + 48.0, cw - 48.0, 16.0),
        &state.connection.home_status,
        MUTED,
        1.0,
    );

    let gap = 16.0;
    let left_w = (cw - 48.0 - gap) * 0.38;
    let right_w = (cw - 48.0 - gap) - left_w;
    let left_x = cx + 24.0;
    let right_x = left_x + left_w + gap;
    let body_y = cy0 + 72.0;
    let body_h = panel_h - 88.0;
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
