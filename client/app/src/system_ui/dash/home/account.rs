//! Home account shell: split left profile rail + Login/Register/Hub main pane.

use super::super::*;
use super::affiliation::{push_left_pane_affiliation, push_main_pane_affiliation};
use super::create::build_home_create_view;

/// Home Login/Register checkbox row widths (Register inlines both when `fw` allows).
const REMEMBER_W: f32 = 220.0;
const TOS_W: f32 = 280.0;
/// Horizontal gap between the Remember me and ToS checkboxes (Register).
const CHECK_GAP: f32 = 8.0;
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
    let body = page_body_rect(state);
    let cx = body.x;
    let cy0 = body.y;
    let cw = body.w;
    let ch = body.h;
    if state.connection.home_logged_in_as.is_some() && state.room.home_create_open {
        build_home_create_view(out, state, cx, cy0, cw, ch);
        return;
    }

    let panel_h = ch.min(420.0);
    let body_panel = Rect::new(cx, cy0, cw, panel_h);
    let (split, left, main) = home_split_rects(body_panel);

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
        build_home_main_pane(view, state, step2, main, !split);
    });
}

/// Profile + auth entry + friends stub (friends list is a later slice).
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
        y += 44.0;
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
            y = push_left_pane_affiliation(view, state, x, y, iw);
        } else {
            // Form (Login/Register tabs) already lives on the main board for Step2 / Dash Home.
            // Avoid a second CTA that forces `home_mode = Login` and wipes Register edits.
            view.push_label(
                Rect::new(x, y, iw, 32.0),
                "Use the form on the right to sign in",
                MUTED,
                0.9,
            );
            y += 40.0;
        }
    }

    view.push_rect(Rect::new(x, y, iw, 1.0), Color::rgba(0.28, 0.30, 0.36, 1.0));
    y += 12.0;
    view.push_label(Rect::new(x, y, iw, 18.0), "Friends", TEXT, 1.3);
    y += 22.0;
    view.push_label(
        Rect::new(x, y, iw, 36.0),
        "Friend list coming soon",
        MUTED,
        1.0,
    );
}

/// `show_auth_entry_inline`: left rail collapsed — keep logout on the main board.
fn build_home_main_pane(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    step2: bool,
    panel: Rect,
    show_auth_entry_inline: bool,
) {
    let pad = HOME_PANE_PAD;
    let cx = panel.x;
    let cy0 = panel.y;
    let cw = panel.w;
    let content_w = (cw - pad * 2.0).max(1.0);

    let title = if step2 {
        "LOGIN & REGISTRATION"
    } else {
        "Home"
    };
    let title_w = if step2 {
        (content_w - 100.0).max(120.0)
    } else {
        content_w
    };
    view.push_label(
        Rect::new(cx + pad, cy0 + pad, title_w, 24.0),
        title,
        TEXT,
        2.5,
    );
    if step2 {
        let back = Rect::new(cx + cw - pad - 88.0, cy0 + 12.0, 88.0, 32.0);
        view.push_rect(back, state.interact(WidgetId::Step2Back, BTN));
        view.push_label(
            Rect::new(back.x + 22.0, back.y + 8.0, 48.0, 18.0),
            "Back",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::Step2Back, back);
    }
    view.push_label(
        Rect::new(cx + pad, cy0 + pad + 28.0, content_w, 18.0),
        &state.connection.home_status,
        MUTED,
        1.0,
    );

    let x = cx + pad;
    let mut y = cy0 + pad + 56.0;
    let fw = content_w.min(520.0);

    if let Some(name) = state.connection.home_logged_in_as.as_ref() {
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
        let hub_w = 240.0_f32.min(fw);
        let create_w = 200.0_f32.min(fw);
        let side_by_side = fw >= hub_w + 16.0 + create_w;
        let hub = Rect::new(x, y, hub_w, 48.0);
        view.push_rect(hub, state.interact(WidgetId::HomeOpenWorlds, ACCENT));
        view.push_label(
            Rect::new(x + 16.0, y + 14.0, (hub_w - 32.0).max(0.0), 22.0),
            "Open Main hub",
            TEXT,
            1.5,
        );
        view.register_hit(WidgetId::HomeOpenWorlds, hub);

        let create = if side_by_side {
            Rect::new(x + hub_w + 16.0, y, create_w, 48.0)
        } else {
            Rect::new(x, y + 56.0, create_w, 48.0)
        };
        view.push_rect(create, state.interact(WidgetId::HomeNewWorld, BTN));
        view.push_label(
            Rect::new(
                create.x + 16.0,
                create.y + 14.0,
                (create_w - 32.0).max(0.0),
                22.0,
            ),
            "Create world",
            TEXT,
            1.5,
        );
        view.register_hit(WidgetId::HomeNewWorld, create);
        y += if side_by_side { 64.0 } else { 112.0 };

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
        if state.session_shell_active() {
            view.push_label(
                Rect::new(cx, panel.y + panel.h - 28.0, cw, 20.0),
                "In room - open the Room tab for Leave / host controls.",
                MUTED,
                1.0,
            );
        }
        return;
    }

    if state.connection.home_affiliation.is_operator_mismatch() {
        y = push_main_pane_affiliation(view, state, x, y, fw);
    }
    let mode_w = 120.0;
    let login_r = Rect::new(x, y, mode_w, 32.0);
    let reg_r = Rect::new(x + mode_w + 8.0, y, mode_w, 32.0);
    let login_base = if state.connection.home_mode == HomeMode::Login {
        ACCENT
    } else {
        BTN
    };
    let reg_base = if state.connection.home_mode == HomeMode::Register {
        ACCENT
    } else {
        BTN
    };
    view.push_rect(login_r, state.interact(WidgetId::HomeModeLogin, login_base));
    view.push_label(
        Rect::new(login_r.x + 16.0, login_r.y + 8.0, mode_w - 32.0, 18.0),
        "Login",
        TEXT,
        1.2,
    );
    view.register_hit(WidgetId::HomeModeLogin, login_r);
    view.push_rect(reg_r, state.interact(WidgetId::HomeModeRegister, reg_base));
    view.push_label(
        Rect::new(reg_r.x + 8.0, reg_r.y + 8.0, mode_w - 16.0, 18.0),
        "Register",
        TEXT,
        1.2,
    );
    view.register_hit(WidgetId::HomeModeRegister, reg_r);
    y += 44.0;

    match state.connection.home_mode {
        HomeMode::Login => {
            y = view.push_field(
                state,
                x,
                y,
                fw,
                "Username or email",
                HomeField::Identifier,
                WidgetId::HomeFieldIdentifier,
            );
            y = view.push_field(
                state,
                x,
                y,
                fw,
                "Password",
                HomeField::Password,
                WidgetId::HomeFieldPassword,
            );
        }
        // Two columns so Register fits default 960×540 panel without scroll (x00fc).
        HomeMode::Register => {
            // Never exceed `fw`: floor widths would overflow when canvas is narrow.
            let col_gap = 8.0;
            let col_w = (fw - col_gap).max(0.0) * 0.5;
            let y_user = view.push_field(
                state,
                x,
                y,
                col_w,
                "Username *",
                HomeField::Username,
                WidgetId::HomeFieldUsername,
            );
            let y_email = view.push_field(
                state,
                x + col_w + col_gap,
                y,
                col_w,
                "Email *",
                HomeField::Email,
                WidgetId::HomeFieldEmail,
            );
            y = y_user.max(y_email);
            let y_pass = view.push_field(
                state,
                x,
                y,
                col_w,
                "Password *",
                HomeField::Password,
                WidgetId::HomeFieldPassword,
            );
            // #503: re-entry catches typos before they become an unrecoverable account.
            let y_confirm = view.push_field(
                state,
                x + col_w + col_gap,
                y,
                col_w,
                "Confirm password *",
                HomeField::PasswordConfirm,
                WidgetId::HomeFieldPasswordConfirm,
            );
            y = y_pass.max(y_confirm);
            y = view.push_field(
                state,
                x,
                y,
                col_w,
                "Birthday * (YYYY-MM-DD)",
                HomeField::Birthday,
                WidgetId::HomeFieldBirthday,
            );
        }
    }

    // Remember me row. Register puts the ToS checkbox on the same row so the extra
    // Confirm password row still fits the default 960x540 panel (x00fc / #503).
    let register = matches!(state.connection.home_mode, HomeMode::Register);
    let remember = Rect::new(x, y, REMEMBER_W.min(fw), 28.0);
    let rem_label = if state.connection.home_remember_me {
        "[x] Remember me"
    } else {
        "[ ] Remember me"
    };
    view.push_rect(remember, state.interact(WidgetId::HomeRememberMe, BTN));
    view.push_label(
        Rect::new(x + 8.0, y + 6.0, (remember.w - 16.0).max(0.0), 18.0),
        rem_label,
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::HomeRememberMe, remember);

    if register {
        // Never overlaps Remember me; only the default 960x540 canvas is guaranteed to keep
        // the full label inside the box (narrower canvases clip per panel, not per box).
        let tos_x = x + remember.w + CHECK_GAP;
        let tos_w = (fw - remember.w - CHECK_GAP).clamp(0.0, TOS_W);
        let tos = Rect::new(tos_x, y, tos_w, 28.0);
        let tos_label = if state.connection.home_tos_agreed {
            "[x] I agree to the Terms of Service"
        } else {
            "[ ] I agree to the Terms of Service"
        };
        view.push_rect(tos, state.interact(WidgetId::HomeTosAgreed, BTN));
        view.push_label(
            Rect::new(tos.x + 8.0, y + 6.0, (tos_w - 20.0).max(0.0), 18.0),
            tos_label,
            TEXT,
            1.0,
        );
        view.register_hit(WidgetId::HomeTosAgreed, tos);
    }
    y += 40.0;
    let submit = Rect::new(x, y, 200.0_f32.min(fw), 44.0);
    let submit_label = if step2 {
        match state.connection.home_mode {
            HomeMode::Login => "Start",
            HomeMode::Register => "Create & Start",
        }
    } else {
        match state.connection.home_mode {
            HomeMode::Login => "Sign in",
            HomeMode::Register => "Create account",
        }
    };
    view.push_rect(submit, state.interact(WidgetId::HomeSubmit, ACCENT));
    view.push_label(
        Rect::new(x + 16.0, y + 12.0, (submit.w - 32.0).max(0.0), 22.0),
        submit_label,
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::HomeSubmit, submit);

    if !step2 {
        view.push_label(
            Rect::new(x + 220.0, y + 14.0, (fw - 220.0).max(0.0), 18.0),
            "Type while field focused (Tab cycles)",
            MUTED,
            1.0,
        );
    }
}
