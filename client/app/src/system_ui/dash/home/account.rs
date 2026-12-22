//! Home account shell: split left profile rail + signed-in Home main pane.
//!
//! Signed-out authentication delegates to [`super::auth::build_auth_view`] (s-978).

use super::super::*;
use super::affiliation::{push_left_pane_affiliation, push_main_pane_affiliation};
use super::auth::build_auth_view;
use super::create::build_home_create_view;

/// Profile / social rail width on Home / MainHub (mock: ~25%; friends land here later).
const HOME_LEFT_W: f32 = 240.0;
const HOME_PANE_GAP: f32 = 12.0;
/// Content inset shared by left rail and main board (Home / MainHub).
pub(crate) const HOME_PANE_PAD: f32 = 16.0;
/// Minimum main-board width before the left rail is dropped (auth form / hub CTAs).
const HOME_MAIN_MIN_W: f32 = 360.0;

/// Shared Home / MainHub split: `(split, left_rect, main_rect)` in `body` coordinates.
/// When `split` is false, `left_rect.w == 0` and `main_rect == body`.
pub(in super::super) fn home_split_rects(body: Rect) -> (bool, Rect, Rect) {
    let split = body.w >= HOME_LEFT_W + HOME_PANE_GAP + HOME_MAIN_MIN_W;
    if !split {
        return (false, Rect::new(body.x, body.y, 0.0, body.h), body);
    }
    let left_w = HOME_LEFT_W.min(body.w * 0.32);
    let left = Rect::new(body.x, body.y, left_w, body.h);
    let main = Rect::new(
        body.x + left_w + HOME_PANE_GAP,
        body.y,
        (body.w - left_w - HOME_PANE_GAP).max(1.0),
        body.h,
    );
    (true, left, main)
}

pub(crate) fn build_home_view(out: &mut AdaptedLayout, state: &DashState, step2: bool) {
    if state.connection.home_logged_in_as.is_none() {
        build_auth_view(out, state, step2);
        return;
    }

    let body = page_body_rect(state);
    let cx = body.x;
    let cy0 = body.y;
    let cw = body.w;
    let ch = body.h;
    if state.room.home_create_open {
        build_home_create_view(out, state, cx, cy0, cw, ch);
        return;
    }

    let body_panel = Rect::new(cx, cy0, cw, ch);
    let (split, left, main) = home_split_rects(body_panel);
    let content_h = home_signed_in_effective_height(state, main, !split);
    let max_scroll = (content_h - main.h).max(0.0);
    let scroll = state.page_scroll.clamp(0.0, max_scroll);
    let bar = super::super::metrics::settings_scrollbar_geom(main, content_h, scroll);
    let main_for_paint = if bar.is_some() {
        Rect::new(
            main.x,
            main.y,
            (main.w - super::super::metrics::SETTINGS_SCROLLBAR_GUTTER).max(1.0),
            main.h,
        )
    } else {
        main
    };

    let mut view = PageViewBuilder::new(out);
    if split {
        view.push_center_board(state, left);
        view.with_clip(left, |view| {
            build_home_left_pane(view, state, left);
        });
    }

    // Clip body to panel so overflow cannot cover bottom tabs (paint+hit; x00fc review).
    // Floating shell board for Sign in / Dash Home (x0142).
    view.push_center_board(state, main);
    view.with_clip(main, |view| {
        build_home_main_pane(view, state, main_for_paint, !split, scroll);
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

/// Scroll viewport and content height for signed-in Dash Home (s-979).
pub(in super::super) fn home_signed_in_scroll_metrics(state: &DashState) -> Option<(Rect, f32)> {
    if state.connection.home_logged_in_as.is_none() || state.room.home_create_open {
        return None;
    }
    let body = page_body_rect(state);
    let (split, _, main) = home_split_rects(body);
    let h = home_signed_in_effective_height(state, main, !split);
    Some((main, h))
}

fn home_signed_in_effective_height(
    state: &DashState,
    main: Rect,
    show_auth_entry_inline: bool,
) -> f32 {
    let h_no_bar = home_signed_in_content_height(state, main.w, show_auth_entry_inline);
    if h_no_bar > main.h {
        let w_with_bar = (main.w - super::super::metrics::SETTINGS_SCROLLBAR_GUTTER).max(1.0);
        home_signed_in_content_height(state, w_with_bar, show_auth_entry_inline)
    } else {
        h_no_bar
    }
}

fn home_signed_in_content_height(
    state: &DashState,
    panel_w: f32,
    show_auth_entry_inline: bool,
) -> f32 {
    let content_w = (panel_w - HOME_PANE_PAD * 2.0).max(1.0);
    let fw = content_w.min(520.0);
    let mut y = HOME_PANE_PAD + 56.0 + 24.0;
    // Affiliation block height estimate (Confirmed / Unconfirmed / Mismatch).
    y += match &state.connection.home_affiliation {
        crate::api::auth::AffiliationState::OperatorMismatch { .. } => 86.0,
        crate::api::auth::AffiliationState::Confirmed(_)
        | crate::api::auth::AffiliationState::Unconfirmed { .. } => 44.0,
        crate::api::auth::AffiliationState::Pending => 0.0,
    };
    y += if show_auth_entry_inline { 44.0 } else { 8.0 };
    if super::super::worlds::home_copy::active_resume_room(state).is_some() {
        y += super::super::worlds::home_copy::RESUME_CARD_H + 12.0;
    }
    let hub_w = 240.0_f32.min(fw);
    let create_w = 200.0_f32.min(fw);
    let side_by_side = fw >= hub_w + 16.0 + create_w;
    y += if side_by_side { 64.0 } else { 112.0 };
    if !state.session_shell_active() {
        y += 48.0;
    }
    // Hint + room_id + optional in-room banner + bottom pad.
    y += 40.0
        + 26.0
        + if state.session_shell_active() {
            28.0
        } else {
            0.0
        }
        + HOME_PANE_PAD;
    y
}

/// Profile + affiliation + auth entry (s-989: unimplemented friends stub removed).
/// Shared by Dash Home and MainHub so logout stays reachable after sign-in.
pub(in super::super) fn build_home_left_pane(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    pane: Rect,
) {
    let pad = HOME_PANE_PAD;
    let x = pane.x + pad;
    let mut y = pane.y + pad;
    let iw = (pane.w - pad * 2.0).max(1.0);

    view.push_label(Rect::new(x, y, iw, 22.0), "alchemy", TEXT, 2.2);
    y += 22.0;
    view.push_label(Rect::new(x, y, iw, 16.0), "CREATE TOGETHER", MUTED, 0.9);
    y += 28.0;

    // Avatar placeholder (circle approximated as square control).
    let avatar = 48.0;
    view.push_rect(
        Rect::new(x, y, avatar, avatar),
        Color::rgba(0.18, 0.20, 0.26, 1.0),
    );
    let name_x = x + avatar + 10.0;
    let name_w = (iw - avatar - 10.0).max(40.0);
    if let Some(name) = state.connection.home_logged_in_as.as_ref() {
        view.push_label(
            Rect::new(name_x, y + 6.0, name_w, 20.0),
            name.as_str(),
            TEXT,
            1.4,
        );
        view.push_label(
            Rect::new(name_x, y + 26.0, name_w, 16.0),
            "Signed in",
            MUTED,
            0.9,
        );
        y += avatar + 12.0;
        y = push_left_pane_affiliation(view, state, x, y, iw);
        let logout = Rect::new(x, y, iw, 32.0);
        view.push_rect(logout, state.interact(WidgetId::HomeLogout, BTN_DANGER));
        view.push_label(
            Rect::new(
                logout.x + 16.0,
                logout.y + 8.0,
                (logout.w - 32.0).max(0.0),
                18.0,
            ),
            "Log out",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::HomeLogout, logout);
    } else {
        view.push_label(Rect::new(name_x, y + 6.0, name_w, 20.0), "Guest", TEXT, 1.4);
        view.push_label(
            Rect::new(name_x, y + 26.0, name_w, 16.0),
            "Not signed in",
            MUTED,
            0.9,
        );
        y += avatar + 12.0;
        if state.connection.home_affiliation.is_operator_mismatch() {
            let _ = push_left_pane_affiliation(view, state, x, y, iw);
        } else {
            // Form (Login/Register tabs) already lives on the main board for Step2 / Dash Home.
            // Avoid a second CTA that forces `home_mode = Login` and wipes Register edits.
            view.push_label(
                Rect::new(x, y, iw, 32.0),
                "Use the form on the right to sign in",
                MUTED,
                0.9,
            );
        }
    }
}

/// `show_auth_entry_inline`: left rail collapsed — keep logout on the main board.
fn build_home_main_pane(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    panel: Rect,
    show_auth_entry_inline: bool,
    scroll: f32,
) {
    let Some(name) = state.connection.home_logged_in_as.as_ref() else {
        return;
    };
    let pad = HOME_PANE_PAD;
    let cx = panel.x;
    let cy0 = panel.y - scroll;
    let cw = panel.w;
    let content_w = (cw - pad * 2.0).max(1.0);

    view.push_label(
        Rect::new(cx + pad, cy0 + pad, content_w, 24.0),
        "Home",
        TEXT,
        2.5,
    );
    view.push_label(
        Rect::new(cx + pad, cy0 + pad + 28.0, content_w, 18.0),
        &state.connection.home_status,
        MUTED,
        1.0,
    );

    let x = cx + pad;
    let mut y = cy0 + pad + 56.0;
    let fw = content_w.min(520.0);

    // Profile + logout live on the left rail when split; keep a short echo here.
    if show_auth_entry_inline {
        view.push_label(
            Rect::new(x, y, fw, 22.0),
            format!("Signed in as {name}"),
            TEXT,
            1.5,
        );
        y += 24.0;
        y = push_main_pane_affiliation(view, state, x, y, fw);
        let logout = Rect::new(x, y, 140.0, 32.0);
        view.push_rect(logout, state.interact(WidgetId::HomeLogout, BTN_DANGER));
        view.push_label(
            Rect::new(logout.x + 16.0, logout.y + 8.0, 100.0, 18.0),
            "Log out",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::HomeLogout, logout);
        y += 44.0;
    } else {
        view.push_label(
            Rect::new(x, y, fw, 22.0),
            format!("Signed in as {name}"),
            TEXT,
            1.5,
        );
        y += 24.0;
        y = push_main_pane_affiliation(view, state, x, y, fw);
        y += 8.0;
    }

    // Side-by-side needs hub(240)+gap(16)+create(200)=456; else stack within `fw`.
    let locale = state.locale;
    if let Some(resume_room) = super::super::worlds::home_copy::active_resume_room(state) {
        let card = Rect::new(x, y, fw, super::super::worlds::home_copy::RESUME_CARD_H);
        super::super::worlds::home_copy::paint_resume_room_card(view, state, card, resume_room);
        y += super::super::worlds::home_copy::RESUME_CARD_H + 12.0;
    }
    let hub_w = 240.0_f32.min(fw);
    let create_w = 200.0_f32.min(fw);
    let side_by_side = fw >= hub_w + 16.0 + create_w;
    let hub = Rect::new(x, y, hub_w, 48.0);
    view.push_rect(hub, state.interact(WidgetId::HomeOpenWorlds, ACCENT));
    view.push_label(
        Rect::new(x + 16.0, y + 14.0, (hub_w - 32.0).max(0.0), 22.0),
        super::super::worlds::home_copy::home_explore_cta(locale),
        TEXT,
        1.35,
    );
    view.register_hit(WidgetId::HomeOpenWorlds, hub);

    let create = if side_by_side {
        Rect::new(x + hub_w + 16.0, y, create_w, 48.0)
    } else {
        Rect::new(x, y + 56.0, create_w, 48.0)
    };
    let create_base = if state.server_operator {
        BTN
    } else {
        Color::rgba(0.22, 0.23, 0.26, 1.0)
    };
    view.push_rect(
        create,
        if state.server_operator {
            state.interact(WidgetId::HomeNewWorld, create_base)
        } else {
            create_base
        },
    );
    view.push_label(
        Rect::new(
            create.x + 14.0,
            create.y + 14.0,
            (create_w - 28.0).max(0.0),
            22.0,
        ),
        super::super::worlds::home_copy::home_create_cta(locale, state.server_operator),
        if state.server_operator { TEXT } else { MUTED },
        1.25,
    );
    view.register_hit(WidgetId::HomeNewWorld, create);
    y += if side_by_side { 64.0 } else { 112.0 };

    if !state.session_shell_active() {
        let garden = Rect::new(x, y, 220.0_f32.min(fw), 36.0);
        view.push_rect(garden, state.interact(WidgetId::MainHubTryGarden, BTN));
        view.push_label(
            Rect::new(
                garden.x + 14.0,
                garden.y + 10.0,
                (garden.w - 28.0).max(0.0),
                16.0,
            ),
            super::super::worlds::home_copy::btn_try_garden(locale),
            TEXT,
            1.15,
        );
        view.register_hit(WidgetId::MainHubTryGarden, garden);
        y += 48.0;
    }

    view.push_label(
        Rect::new(x, y, fw, 32.0),
        "Join/Host from Main hub. Fixed ROOM_ID Join/Start -> Settings (advanced).",
        MUTED,
        1.0,
    );
    y += 40.0;
    view.push_label(
        Rect::new(x, y, fw, 18.0),
        format!(
            "current room_id={} (after Join/Host)",
            state.room.home_room_id
        ),
        MUTED,
        1.0,
    );
    y += 26.0;
    if state.session_shell_active() {
        view.push_label(
            Rect::new(x, y, fw, 20.0),
            "In room - open the Room tab for Leave / host controls.",
            MUTED,
            1.0,
        );
    }
}
