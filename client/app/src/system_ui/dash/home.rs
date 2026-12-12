//! Home / Exit page body paint (x00fc / x011a).
//!
//! Guarantees: build_home_* / build_exit_view reachability for page overlay;
//! Home left pane hosts profile + login/logout/register entry (friends stub).
//! Non-guarantees: create-panel art swap; friends list / storage meter.

use super::*;

/// Home Login/Register checkbox row widths (Register inlines both when `fw` allows).
const REMEMBER_W: f32 = 220.0;
const TOS_W: f32 = 280.0;
/// Horizontal gap between the Remember me and ToS checkboxes (Register).
const CHECK_GAP: f32 = 8.0;
/// Profile / social rail width on Home / MainHub (mock: ~25%; friends land here later).
pub(super) const HOME_LEFT_W: f32 = 240.0;
pub(super) const HOME_PANE_GAP: f32 = 12.0;
/// Content inset shared by left rail and main board (Home / MainHub).
pub(crate) const HOME_PANE_PAD: f32 = 16.0;
/// Minimum main-board width before the left rail is dropped (auth form / hub CTAs).
const HOME_MAIN_MIN_W: f32 = 360.0;

/// Shared Home / MainHub split: `(split, left_rect, main_rect)` in `body` coordinates.
/// When `split` is false, `left_rect.w == 0` and `main_rect == body`.
pub(super) fn home_split_rects(body: Rect) -> (bool, Rect, Rect) {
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

pub(crate) fn build_exit_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let cx = body.x;
    let cy0 = body.y;
    let cw = body.w;
    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, body);

    view.push_label(
        Rect::new(cx, cy0, cw, 28.0),
        "Exit Alchemy",
        Color::rgba(0.70, 0.45, 0.95, 1.0),
        3.0,
    );

    let btn_h = 64.0;
    let btn_y = cy0 + 56.0;
    let btn_w = cw.min(420.0);
    let exit_btn = Rect::new(cx, btn_y, btn_w, btn_h);
    view.push_rect(
        exit_btn,
        state.interact(WidgetId::ExitClientAndHost, BTN_DANGER),
    );
    debug_assert!(DashRoot::is_pinned(facet_of(WidgetId::ExitClientAndHost)));
    view.push_icon(
        Rect::new(cx + 16.0, btn_y + 16.0, 32.0, 32.0),
        "exit_to_app",
    );
    view.push_label(
        Rect::new(cx + 56.0, btn_y + 22.0, btn_w - 70.0, 24.0),
        "Exit",
        TEXT,
        2.0,
    );
    view.register_hit(WidgetId::ExitClientAndHost, exit_btn);
    view.push_label(
        Rect::new(cx, btn_y + btn_h + 32.0, cw, 40.0),
        "Stops this client's supervised host only (if Start session spawned one). External/CI hosts are untouched. Leave/Logout keep host.",
        MUTED,
        1.0,
    );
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
pub(super) fn build_home_left_pane(view: &mut PageViewBuilder<'_>, state: &DashState, pane: Rect) {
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
            y += 28.0;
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
            y += 36.0;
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

/// x0148: display name for a rating band (kept out of the wire module `content_rating`).
fn rating_label(rating: ContentRating) -> &'static str {
    match rating {
        ContentRating::AllAges => "All ages",
        ContentRating::AdultSocial => "Adult social",
        ContentRating::Nsfw => "NSFW",
    }
}

fn build_home_create_view(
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
