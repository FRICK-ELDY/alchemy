//! Responsive single-column signed-out authentication view (s-978).
//!
//! Guarantees:
//! - Omits the signed-in left profile / Guest / Friends rail so unauthenticated users see only
//!   operator/server context, server-change/back navigation, Login/Register tabs, a single-column
//!   form, affiliation mismatch warning (when active), ToS/Remember-me controls, and the submit
//!   footer.
//! - Keeps the header (server name, Change server / Back, mode tabs, status) and footer (submit
//!   CTA) pinned so low-height viewports (e.g. 960x540) never hide the primary action.
//! - Scrolls the form body cleanly without overlapping the header, footer, or bottom tab bar,
//!   and computes exact focus Y ranges so keyboard Tab navigation keeps the active field visible.
//!
//! Non-guarantees:
//! - Auth HTTP transport, token verification, or Remember Me vault storage (owned by `session_flow`).

use super::super::metrics::{
    settings_scrollbar_geom, SETTINGS_SCROLLBAR_MARGIN, SETTINGS_SCROLLBAR_W,
};
use super::super::*;
use super::account::HOME_PANE_PAD;
use super::affiliation::{main_pane_affiliation_height, push_main_pane_affiliation};

/// Maximum logical width of the centered signed-out auth board (dp).
const AUTH_BOARD_MAX_W: f32 = 600.0;
/// Maximum logical height of the centered signed-out auth board (dp).
const AUTH_BOARD_MAX_H: f32 = 680.0;
/// Fixed header height inside the auth board (title + Back, server name, mode tabs, status, divider).
const AUTH_HEADER_H: f32 = 132.0;
/// Fixed footer height inside the auth board (divider + submit CTA + shortcut hint).
const AUTH_FOOTER_H: f32 = 64.0;
/// Standard height of one `push_field` row (label 16 + input 40 + gap 10).
const FIELD_ROW_H: f32 = 66.0;
/// Additional height when a field displays an inline validation error.
const FIELD_ERR_EXTRA_H: f32 = 14.0;
/// Checkbox row height (28px box + 8px vertical gap).
const CHECKBOX_H: f32 = 28.0;
const CHECKBOX_STEP_H: f32 = 36.0;
/// Top and bottom padding inside the scrollable form body.
const BODY_TOP_PAD: f32 = 8.0;
const BODY_BOTTOM_PAD: f32 = 12.0;

/// Outer floating/centered board rectangle for the signed-out auth view.
pub(crate) fn auth_panel_rect(state: &DashState) -> Rect {
    let body = page_body_rect(state);
    let pw = body.w.clamp(1.0, AUTH_BOARD_MAX_W);
    let ph = body.h.clamp(1.0, AUTH_BOARD_MAX_H);
    let px = body.x + (body.w - pw) * 0.5;
    let py = body.y + (body.h - ph) * 0.35;
    Rect::new(px, py, pw, ph)
}

/// Scrollable body viewport rectangle between the fixed header and fixed footer.
pub(in super::super) fn auth_scroll_viewport_rect(state: &DashState) -> Rect {
    let panel = auth_panel_rect(state);
    let body_h = (panel.h - AUTH_HEADER_H - AUTH_FOOTER_H).max(0.0);
    Rect::new(panel.x, panel.y + AUTH_HEADER_H, panel.w, body_h)
}

fn field_height(state: &DashState, field: HomeField) -> f32 {
    if state.home_field_error_for(field).is_some() {
        FIELD_ROW_H + FIELD_ERR_EXTRA_H
    } else {
        FIELD_ROW_H
    }
}

fn active_auth_fields(mode: HomeMode) -> &'static [HomeField] {
    match mode {
        HomeMode::Login => &[HomeField::Identifier, HomeField::Password],
        HomeMode::Register => &[
            HomeField::Username,
            HomeField::Email,
            HomeField::Password,
            HomeField::PasswordConfirm,
            HomeField::Birthday,
        ],
    }
}

/// Total logical height of the scrollable auth body content (SSoT for paint & scrollbar).
pub(in super::super) fn auth_scroll_content_height(state: &DashState) -> f32 {
    let mut h = BODY_TOP_PAD;
    if state.connection.home_affiliation.is_operator_mismatch() {
        h += main_pane_affiliation_height(state);
    }
    for &field in active_auth_fields(state.connection.home_mode) {
        h += field_height(state, field);
    }
    // Remember me row.
    h += CHECKBOX_STEP_H;
    // Register ToS checkbox row (stacked single-column so narrow widths never clip).
    if state.connection.home_mode == HomeMode::Register {
        h += CHECKBOX_STEP_H;
    }
    h + BODY_BOTTOM_PAD
}

/// Content-local `[top, bottom]` Y span of the currently focused scrollable auth control/field.
///
/// Returns `None` when focus is on a pinned header/footer control or absent.
pub(in super::super) fn auth_focus_y_range(state: &DashState) -> Option<(f32, f32)> {
    let mut y = BODY_TOP_PAD;
    if state.connection.home_affiliation.is_operator_mismatch() {
        let aff_h = main_pane_affiliation_height(state);
        if state.auth_control_focus == Some(WidgetId::OperatorMismatchReset) {
            return Some((y, y + aff_h));
        }
        y += aff_h;
    }
    for &field in active_auth_fields(state.connection.home_mode) {
        let fh = field_height(state, field);
        if state.connection.home_focus == Some(field) {
            return Some((y, y + fh));
        }
        y += fh;
    }
    if state.auth_control_focus == Some(WidgetId::HomeRememberMe) {
        return Some((y, y + CHECKBOX_STEP_H));
    }
    y += CHECKBOX_STEP_H;
    if state.connection.home_mode == HomeMode::Register
        && state.auth_control_focus == Some(WidgetId::HomeTosAgreed)
    {
        return Some((y, y + CHECKBOX_STEP_H));
    }
    None
}

fn push_focusable_control(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    rect: Rect,
    id: WidgetId,
    base: Color,
) {
    let color = state.interact(id, base);
    if state.auth_control_focus == Some(id) {
        view.push_rect_styled(
            rect,
            color,
            Some(crate::spatial_lens::glass::card_selected_payload()),
            Some(crate::spatial_lens::glass::select_ring_border_packed()),
        );
    } else {
        view.push_control(rect, color);
    }
}

/// Build the signed-out authentication page (`Step2Auth` or signed-out `DashTab::Home`).
pub(super) fn build_auth_view(out: &mut AdaptedLayout, state: &DashState, step2: bool) {
    let panel = auth_panel_rect(state);
    let viewport = auth_scroll_viewport_rect(state);
    let content_h = auth_scroll_content_height(state);
    let max_scroll = (content_h - viewport.h).max(0.0);
    let scroll = state.auth_scroll.clamp(0.0, max_scroll);
    let scrollbar = settings_scrollbar_geom(viewport, content_h, scroll);

    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, panel);

    // 1. Pinned header (title, Change server / Back, server name, Login/Register tabs, status).
    let header_rect = Rect::new(panel.x, panel.y, panel.w, AUTH_HEADER_H);
    view.with_clip(header_rect, |view| {
        paint_auth_header(view, state, panel);
    });

    // 2. Scrollable single-column body (mismatch warning, fields, checkboxes).
    let sb_reserve = if scrollbar.is_some() {
        SETTINGS_SCROLLBAR_W + SETTINGS_SCROLLBAR_MARGIN * 2.0
    } else {
        0.0
    };
    let list_x = viewport.x + HOME_PANE_PAD;
    let list_w = (viewport.w - HOME_PANE_PAD * 2.0 - sb_reserve).max(1.0);
    view.with_clip(viewport, |view| {
        paint_auth_body(
            view,
            state,
            list_x,
            viewport.y + BODY_TOP_PAD - scroll,
            list_w,
        );
    });

    // 3. Optional Resonite-style scrollbar when body overflows.
    if let Some(bar) = scrollbar {
        let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
        let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
        let pill = |r: Rect| {
            let radius = 0.5 * r.w.min(r.h);
            crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
        };
        view.push_rect_styled(
            bar.track,
            state.interact(WidgetId::AuthScrollTrack, track_base),
            Some(pill(bar.track)),
            None,
        );
        view.register_hit(WidgetId::AuthScrollTrack, bar.track);
        view.push_rect_styled(
            bar.thumb,
            state.interact(WidgetId::AuthScrollThumb, thumb_base),
            Some(pill(bar.thumb)),
            None,
        );
        view.register_hit(WidgetId::AuthScrollThumb, bar.thumb);
    }

    // 4. Pinned footer (submit CTA + keyboard shortcut hint).
    let footer_rect = Rect::new(
        panel.x,
        panel.y + panel.h - AUTH_FOOTER_H,
        panel.w,
        AUTH_FOOTER_H,
    );
    view.with_clip(footer_rect, |view| {
        paint_auth_footer(view, state, step2, footer_rect);
    });
}

fn paint_auth_header(view: &mut PageViewBuilder<'_>, state: &DashState, panel: Rect) {
    let locale = state.locale;
    let x = panel.x + HOME_PANE_PAD;
    let inner_w = (panel.w - HOME_PANE_PAD * 2.0).max(1.0);
    let y0 = panel.y + 12.0;

    let back_w = 124.0_f32.min((inner_w * 0.34).max(76.0));
    let prefs_w = 88.0_f32.min((inner_w * 0.26).max(68.0));
    let title_w = (inner_w - back_w - prefs_w - 16.0).max(64.0);
    let title = gateway_i18n::auth_title(locale, state.connection.home_mode);
    view.push_label(Rect::new(x, y0 + 2.0, title_w, 24.0), title, TEXT, 2.2);

    let prefs = Rect::new(x + inner_w - back_w - 8.0 - prefs_w, y0, prefs_w, 28.0);
    push_focusable_control(view, state, prefs, WidgetId::GatewayPrefsOpen, BTN);
    view.push_label(
        Rect::new(
            prefs.x + 8.0,
            prefs.y + 6.0,
            (prefs.w - 16.0).max(0.0),
            16.0,
        ),
        gateway_i18n::utility_display_prefs(locale),
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::GatewayPrefsOpen, prefs);

    let back = Rect::new(x + inner_w - back_w, y0, back_w, 28.0);
    push_focusable_control(view, state, back, WidgetId::Step2Back, BTN);
    view.push_label(
        Rect::new(back.x + 10.0, back.y + 6.0, (back.w - 20.0).max(0.0), 16.0),
        gateway_i18n::auth_change_server(locale),
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::Step2Back, back);

    // Operator / server summary line (display name / host is never translated).
    let server_line =
        gateway_i18n::auth_server_line(locale, &state.current_connection_display_name());
    view.push_label(
        Rect::new(x, y0 + 32.0, inner_w, 16.0),
        server_line,
        MUTED,
        0.95,
    );

    // Mode tabs (Login / Register).
    let tab_y = y0 + 54.0;
    let mode_w = 120.0_f32.min((inner_w - 8.0).max(2.0) * 0.5);
    let login_r = Rect::new(x, tab_y, mode_w, 30.0);
    let reg_r = Rect::new(x + mode_w + 8.0, tab_y, mode_w, 30.0);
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
    push_focusable_control(view, state, login_r, WidgetId::HomeModeLogin, login_base);
    view.push_label(
        Rect::new(
            login_r.x + 12.0,
            login_r.y + 7.0,
            (login_r.w - 24.0).max(0.0),
            16.0,
        ),
        gateway_i18n::auth_tab_login(locale),
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::HomeModeLogin, login_r);

    push_focusable_control(view, state, reg_r, WidgetId::HomeModeRegister, reg_base);
    view.push_label(
        Rect::new(
            reg_r.x + 12.0,
            reg_r.y + 7.0,
            (reg_r.w - 24.0).max(0.0),
            16.0,
        ),
        gateway_i18n::auth_tab_register(locale),
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::HomeModeRegister, reg_r);

    // Status / retry guidance line.
    let status_text = gateway_i18n::localize_known_status(locale, &state.connection.home_status);
    view.push_label(
        Rect::new(x, y0 + 90.0, inner_w, 18.0),
        status_text,
        MUTED,
        1.0,
    );

    // Header bottom divider.
    view.push_rect(
        Rect::new(x, panel.y + AUTH_HEADER_H - 2.0, inner_w, 1.0),
        Color::rgba(0.28, 0.30, 0.36, 1.0),
    );
}

fn paint_auth_body(view: &mut PageViewBuilder<'_>, state: &DashState, x: f32, mut y: f32, w: f32) {
    let locale = state.locale;
    if state.connection.home_affiliation.is_operator_mismatch() {
        y = push_main_pane_affiliation(view, state, x, y, w);
    }

    match state.connection.home_mode {
        HomeMode::Login => {
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_identifier(locale),
                HomeField::Identifier,
                WidgetId::HomeFieldIdentifier,
            );
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_password(locale, false),
                HomeField::Password,
                WidgetId::HomeFieldPassword,
            );
        }
        HomeMode::Register => {
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_username(locale),
                HomeField::Username,
                WidgetId::HomeFieldUsername,
            );
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_email(locale),
                HomeField::Email,
                WidgetId::HomeFieldEmail,
            );
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_password(locale, true),
                HomeField::Password,
                WidgetId::HomeFieldPassword,
            );
            // #503: re-entry catches typos before they become an unrecoverable account.
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_password_confirm(locale),
                HomeField::PasswordConfirm,
                WidgetId::HomeFieldPasswordConfirm,
            );
            y = view.push_field(
                state,
                x,
                y,
                w,
                gateway_i18n::auth_field_birthday(locale),
                HomeField::Birthday,
                WidgetId::HomeFieldBirthday,
            );
        }
    }

    let remember = Rect::new(x, y, w.min(260.0), CHECKBOX_H);
    let rem_label = gateway_i18n::auth_remember_me(locale, state.connection.home_remember_me);
    push_focusable_control(view, state, remember, WidgetId::HomeRememberMe, BTN);
    view.push_label(
        Rect::new(
            remember.x + 10.0,
            remember.y + 6.0,
            (remember.w - 20.0).max(0.0),
            16.0,
        ),
        rem_label,
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::HomeRememberMe, remember);
    y += CHECKBOX_STEP_H;

    if state.connection.home_mode == HomeMode::Register {
        let tos = Rect::new(x, y, w.min(340.0), CHECKBOX_H);
        let tos_label = gateway_i18n::auth_tos_agree(locale, state.connection.home_tos_agreed);
        push_focusable_control(view, state, tos, WidgetId::HomeTosAgreed, BTN);
        view.push_label(
            Rect::new(tos.x + 10.0, tos.y + 6.0, (tos.w - 20.0).max(0.0), 16.0),
            tos_label,
            TEXT,
            1.0,
        );
        view.register_hit(WidgetId::HomeTosAgreed, tos);
    }
}

fn paint_auth_footer(view: &mut PageViewBuilder<'_>, state: &DashState, step2: bool, footer: Rect) {
    let locale = state.locale;
    let x = footer.x + HOME_PANE_PAD;
    let inner_w = (footer.w - HOME_PANE_PAD * 2.0).max(1.0);

    view.push_rect(
        Rect::new(x, footer.y, inner_w, 1.0),
        Color::rgba(0.28, 0.30, 0.36, 1.0),
    );

    let submit_w = 200.0_f32.min(inner_w);
    let submit = Rect::new(x, footer.y + 11.0, submit_w, 42.0);
    let submit_label = gateway_i18n::auth_submit_label(locale, step2, state.connection.home_mode);
    push_focusable_control(view, state, submit, WidgetId::HomeSubmit, ACCENT);
    view.push_label(
        Rect::new(
            submit.x + 16.0,
            submit.y + 11.0,
            (submit.w - 32.0).max(0.0),
            20.0,
        ),
        submit_label,
        TEXT,
        1.4,
    );
    view.register_hit(WidgetId::HomeSubmit, submit);

    let hint_x = submit.x + submit.w + 14.0;
    let hint_w = (x + inner_w - hint_x).max(0.0);
    if hint_w >= 140.0 {
        view.push_label(
            Rect::new(hint_x, submit.y + 13.0, hint_w, 18.0),
            gateway_i18n::auth_keyboard_hint(locale),
            MUTED,
            0.9,
        );
    }
}
