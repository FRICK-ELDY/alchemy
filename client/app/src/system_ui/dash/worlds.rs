//! Step1 connection list / Federation stub / MainHub (Participation | Organizing) views.

use super::*;

/// Compact Step1 metrics (x0132 layout density).
const STEP1_CONNECT_W: f32 = 96.0;
/// Row / field leading MSDF icon (link / server · x0136).
/// Keep ≥ raster threshold (20px) so Step1 icons sample MSDF, not soft raster.
const STEP1_ICON: f32 = 22.0;
const STEP1_ICON_GAP: f32 = 8.0;
/// Keep 72 (not the denser 64) so "Delete" stays readable under laser (x0132).
const STEP1_DELETE_W: f32 = 72.0;
const STEP1_GAP: f32 = 10.0;
const STEP1_BTN_H: f32 = 32.0;
const STEP1_ROW_H: f32 = 52.0;
const STEP1_PAD: f32 = 10.0;
const STEP1_AFTER_HOST_GAP: f32 = 6.0;
const STEP1_ADV_TOGGLE_H: f32 = 18.0;
/// Fits `"Advanced (hide)"` without measuring glyphs (x0132).
const STEP1_ADV_TOGGLE_W: f32 = 168.0;
/// Must be **≥** [`STEP1_ADV_TOGGLE_H`] so open fields clear the toggle hit/label.
const STEP1_ADV_FIELDS_TOP: f32 = 20.0;
const STEP1_ADV_FIELD_H: f32 = 26.0;
const STEP1_ADV_FIELD_STRIDE: f32 = 30.0;
const STEP1_ADV_NOTE_H: f32 = 16.0;
/// Offset from Advanced toggle row to closed preview label.
const STEP1_CLOSED_PREVIEW_TOP: f32 = STEP1_ADV_TOGGLE_H;
const STEP1_CLOSED_PREVIEW_H: f32 = 14.0;

fn recent_connect_id(index: usize) -> Option<WidgetId> {
    match index {
        0 => Some(WidgetId::OperatorRecentConnect0),
        1 => Some(WidgetId::OperatorRecentConnect1),
        2 => Some(WidgetId::OperatorRecentConnect2),
        3 => Some(WidgetId::OperatorRecentConnect3),
        4 => Some(WidgetId::OperatorRecentConnect4),
        5 => Some(WidgetId::OperatorRecentConnect5),
        6 => Some(WidgetId::OperatorRecentConnect6),
        7 => Some(WidgetId::OperatorRecentConnect7),
        _ => None,
    }
}

fn recent_delete_id(index: usize) -> Option<WidgetId> {
    match index {
        0 => Some(WidgetId::OperatorRecentDelete0),
        1 => Some(WidgetId::OperatorRecentDelete1),
        2 => Some(WidgetId::OperatorRecentDelete2),
        3 => Some(WidgetId::OperatorRecentDelete3),
        4 => Some(WidgetId::OperatorRecentDelete4),
        5 => Some(WidgetId::OperatorRecentDelete5),
        6 => Some(WidgetId::OperatorRecentDelete6),
        7 => Some(WidgetId::OperatorRecentDelete7),
        _ => None,
    }
}

pub(crate) fn build_step1_operator_view(out: &mut AdaptedLayout, state: &DashState) {
    let shell = step1_float_shell_rect(state);
    let body = step1_content_rect(shell);
    let mut view = PageViewBuilder::new(out);
    // Outer floating glass board (x0135); row cards stay nested inside.
    view.push_shell(shell, BG);
    build_step1_operator_view_inner(&mut view, state, body.x, body.y, body.w, body.h);
}

/// Step1 panel header: brand + centered stepper + far-right locale mock (x0137 / x0138).
/// Returns the y just below the header for title/content.
fn push_step1_header(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
) -> f32 {
    const MARK: f32 = 40.0;
    const HEADER_H: f32 = 44.0;
    const GAP: f32 = 10.0;
    const LOCALE_W: f32 = 44.0;
    const LOCALE_H: f32 = 28.0;
    view.push_brand_mark(Rect::new(cx, cy0 + (HEADER_H - MARK) * 0.5, MARK, MARK));
    view.push_label(
        Rect::new(cx + MARK + GAP, cy0 + 12.0, 100.0, 22.0),
        "Alchemy",
        TEXT,
        1.55,
    );
    // Mock layout: stepper centered in the panel, locale at the far right (not left of steps).
    let step_w = 72.0;
    let step_gap = 10.0;
    let steps_w = step_w * 3.0 + step_gap * 2.0;
    let sx0 = cx + (cw - steps_w) * 0.5;
    let steps = [("1 Server", true), ("2 Sign in", false), ("3 Home", false)];
    for (i, (label, active)) in steps.iter().enumerate() {
        let x = sx0 + i as f32 * (step_w + step_gap);
        view.push_label(
            Rect::new(x, cy0 + 13.0, step_w, 18.0),
            *label,
            if *active { ACCENT } else { MUTED },
            1.05,
        );
    }
    let locale = Rect::new(
        cx + cw - LOCALE_W,
        cy0 + (HEADER_H - LOCALE_H) * 0.5,
        LOCALE_W,
        LOCALE_H,
    );
    view.push_control(locale, state.interact(WidgetId::Step1LocaleToggle, BTN));
    view.push_label(
        Rect::new(locale.x + 8.0, locale.y + 5.0, LOCALE_W - 16.0, 18.0),
        if state.step1_locale_ja { "JA" } else { "EN" },
        TEXT,
        1.15,
    );
    view.register_hit(WidgetId::Step1LocaleToggle, locale);
    cy0 + HEADER_H + 10.0
}

/// Shorten endpoint preview for the closed Advanced strip (x0132).
fn step1_preview_host(s: &str) -> &str {
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let s = s
        .strip_prefix("tls/")
        .or_else(|| s.strip_prefix("tcp/"))
        .unwrap_or(s);
    s
}

fn build_step1_operator_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    let content_y = push_step1_header(view, state, cx, cy0, cw);

    view.push_label(
        Rect::new(cx, content_y, cw, 26.0),
        "Choose where to connect",
        TEXT,
        2.3,
    );
    view.push_label(
        Rect::new(cx, content_y + 28.0, cw, 18.0),
        "You can change this later in Settings.",
        MUTED,
        1.05,
    );

    // Direct sits at the same hierarchy as Connections (no heavy section title · x0132).
    let mut y = content_y + 54.0;

    let advanced_open = state.custom_advanced_open;
    let preview_ep = if state.custom_endpoints_manual {
        state.custom_endpoints()
    } else {
        expand_custom(&state.custom_host)
    };
    // Card height from the same offsets used when painting (x0132).
    // Open path: FIELDS_TOP already clears the toggle row (see const comment).
    let fields_top = STEP1_ADV_FIELDS_TOP.max(STEP1_ADV_TOGGLE_H);
    let below_host = if advanced_open {
        if state.custom_endpoints_manual {
            // Note sits at fields_top + 4*stride (after the loop counter).
            fields_top + 4.0 * STEP1_ADV_FIELD_STRIDE + STEP1_ADV_NOTE_H
        } else {
            // Last field: fields_top + 3*stride, height FIELD_H.
            fields_top + 3.0 * STEP1_ADV_FIELD_STRIDE + STEP1_ADV_FIELD_H
        }
    } else {
        STEP1_CLOSED_PREVIEW_TOP + STEP1_CLOSED_PREVIEW_H
    };
    let direct_h = STEP1_PAD + STEP1_BTN_H + STEP1_AFTER_HOST_GAP + below_host + STEP1_PAD;
    let direct = Rect::new(cx, y, cw, direct_h);
    let direct_selected = state.operator == OperatorKind::Custom;
    if direct_selected {
        view.push_card_selected(direct, CARD);
    } else {
        view.push_card(direct, CARD);
    }

    let field = Rect::new(
        cx + STEP1_PAD,
        y + STEP1_PAD,
        (cw - STEP1_PAD * 2.0 - STEP1_CONNECT_W - STEP1_GAP).max(120.0),
        STEP1_BTN_H,
    );
    let connect_custom = Rect::new(
        field.x + field.w + STEP1_GAP,
        y + STEP1_PAD,
        STEP1_CONNECT_W,
        STEP1_BTN_H,
    );
    let focused = state.custom_host_focus;
    let field_selected = focused && state.field_select_all;
    let fc = if field_selected {
        FIELD_SELECT
    } else if focused {
        FIELD_FOCUS
    } else {
        FIELD
    };
    view.push_control(field, state.interact(WidgetId::OperatorCustomHost, fc));
    let mut shown = state.custom_host.clone();
    if focused && !state.ime_preedit_paint.is_empty() {
        shown.push_str(&state.ime_preedit_paint);
    }
    if shown.is_empty() {
        shown = if focused {
            "_".into()
        } else {
            CUSTOM_DEFAULT_HOST.into()
        };
    } else if focused && !field_selected {
        shown.push('_');
    }
    let host_icon_x = field.x + 8.0;
    let host_icon_y = field.y + (STEP1_BTN_H - STEP1_ICON) * 0.5;
    view.push_icon(
        Rect::new(host_icon_x, host_icon_y, STEP1_ICON, STEP1_ICON),
        "link",
    );
    let host_text_x = host_icon_x + STEP1_ICON + STEP1_ICON_GAP;
    view.push_label(
        Rect::new(
            host_text_x,
            field.y + 7.0,
            (field.x + field.w - 8.0 - host_text_x).max(40.0),
            18.0,
        ),
        &shown,
        TEXT,
        1.15,
    );
    view.register_hit(WidgetId::OperatorCustomHost, field);

    view.push_control(
        connect_custom,
        state.interact(WidgetId::OperatorCustom, ACCENT),
    );
    view.push_label(
        Rect::new(
            connect_custom.x + 12.0,
            connect_custom.y + 7.0,
            connect_custom.w - 24.0,
            18.0,
        ),
        "Connect",
        TEXT,
        1.2,
    );
    view.register_hit(WidgetId::OperatorCustom, connect_custom);

    let adv_y = y + STEP1_PAD + STEP1_BTN_H + STEP1_AFTER_HOST_GAP;
    let adv_toggle = Rect::new(
        cx + STEP1_PAD,
        adv_y,
        STEP1_ADV_TOGGLE_W,
        STEP1_ADV_TOGGLE_H,
    );
    let adv_label = if advanced_open {
        "Advanced (hide)"
    } else {
        "Advanced"
    };
    view.push_label(
        adv_toggle,
        adv_label,
        state.interact(WidgetId::OperatorCustomAdvanced, MUTED),
        1.0,
    );
    view.register_hit(WidgetId::OperatorCustomAdvanced, adv_toggle);

    if advanced_open {
        let fields = [
            (
                CustomEndpointField::Auth,
                state.custom_auth_url.as_str(),
                "https://example.com",
            ),
            (
                CustomEndpointField::World,
                state.custom_world_url.as_str(),
                "https://example.com",
            ),
            (
                CustomEndpointField::Assets,
                state.custom_assets_url.as_str(),
                "https://example.com",
            ),
            (
                CustomEndpointField::Relay,
                state.custom_zenoh_connect.as_str(),
                "tls/relay.example.com:7447",
            ),
        ];
        let mut row_y = adv_y + fields_top;
        for (field, value, placeholder) in fields {
            let label_w = 56.0;
            view.push_label(
                Rect::new(cx + STEP1_PAD, row_y + 5.0, label_w, 16.0),
                field.label(),
                MUTED,
                0.95,
            );
            let row_field = Rect::new(
                cx + STEP1_PAD + label_w + 6.0,
                row_y,
                (cw - STEP1_PAD * 2.0 - label_w - 6.0).max(80.0),
                STEP1_ADV_FIELD_H,
            );
            let focused = state.custom_endpoint_focus == Some(field);
            let selected = focused && state.field_select_all;
            let fc = if selected {
                FIELD_SELECT
            } else if focused {
                FIELD_FOCUS
            } else {
                FIELD
            };
            view.push_control(row_field, state.interact(field.widget_id(), fc));
            let mut shown = value.to_string();
            if focused && !state.ime_preedit_paint.is_empty() {
                shown.push_str(&state.ime_preedit_paint);
            }
            if shown.is_empty() {
                shown = if focused {
                    "_".into()
                } else {
                    placeholder.into()
                };
            } else if focused && !selected {
                shown.push('_');
            }
            view.push_label(
                Rect::new(
                    row_field.x + 6.0,
                    row_field.y + 4.0,
                    row_field.w - 12.0,
                    16.0,
                ),
                &shown,
                if value.is_empty() && !focused {
                    MUTED
                } else {
                    TEXT
                },
                0.95,
            );
            view.register_hit(field.widget_id(), row_field);
            row_y += STEP1_ADV_FIELD_STRIDE;
        }
        if state.custom_endpoints_manual {
            view.push_label(
                Rect::new(
                    cx + STEP1_PAD,
                    row_y,
                    cw - STEP1_PAD * 2.0,
                    STEP1_ADV_NOTE_H,
                ),
                "Individual mode - Connect uses these four URLs",
                MUTED,
                0.9,
            );
        }
    } else {
        // One-line host-only preview (full URLs live under Advanced · x0132).
        // Recent rows still show raw auth_url (identity); that is intentional.
        let preview = format!(
            "{} · {} · {} · {}",
            step1_preview_host(&preview_ep.auth_url),
            step1_preview_host(&preview_ep.world_url),
            step1_preview_host(&preview_ep.assets_url),
            step1_preview_host(&preview_ep.zenoh_connect)
        );
        view.push_label(
            Rect::new(
                cx + STEP1_PAD,
                adv_y + STEP1_CLOSED_PREVIEW_TOP,
                cw - STEP1_PAD * 2.0,
                STEP1_CLOSED_PREVIEW_H,
            ),
            &preview,
            MUTED,
            0.8,
        );
    }
    y += direct_h + 14.0;

    view.push_label(Rect::new(cx, y, cw, 16.0), "Connections", MUTED, 1.1);
    y += 20.0;

    let row_h = STEP1_ROW_H;
    let row = Rect::new(cx, y, cw, row_h);
    // FRICK preset has Connect only; Recent rows reserve Delete width so labels align.
    // Icon column (x0136) shares the label budget.
    let icon_col = STEP1_ICON + STEP1_ICON_GAP;
    let frick_label_w = (cw - STEP1_PAD * 2.0 - STEP1_CONNECT_W - STEP1_GAP - icon_col).max(100.0);
    let recent_label_w =
        (cw - STEP1_PAD * 2.0 - STEP1_CONNECT_W - STEP1_DELETE_W - STEP1_GAP * 2.0 - icon_col)
            .max(80.0);
    let frick_selected = state.operator == OperatorKind::Official;
    if frick_selected {
        view.push_card_selected(row, CARD);
    } else {
        view.push_card(row, CARD);
    }
    let frick_icon_x = cx + STEP1_PAD;
    let frick_icon_y = y + (row_h - STEP1_ICON) * 0.5;
    view.push_icon(
        Rect::new(frick_icon_x, frick_icon_y, STEP1_ICON, STEP1_ICON),
        "server",
    );
    let frick_text_x = frick_icon_x + icon_col;
    view.push_label(
        Rect::new(frick_text_x, y + 8.0, frick_label_w, 18.0),
        FRICK_PUBLIC_DISPLAY_NAME,
        TEXT,
        1.35,
    );
    view.push_label(
        Rect::new(frick_text_x, y + 28.0, frick_label_w, 16.0),
        FRICK_PUBLIC_DISPLAY_HOST,
        MUTED,
        1.0,
    );
    let connect_frick = Rect::new(
        cx + cw - STEP1_PAD - STEP1_CONNECT_W,
        y + (row_h - STEP1_BTN_H) * 0.5,
        STEP1_CONNECT_W,
        STEP1_BTN_H,
    );
    view.push_control(
        connect_frick,
        state.interact(WidgetId::OperatorOfficial, ACCENT),
    );
    view.push_label(
        Rect::new(
            connect_frick.x + 12.0,
            connect_frick.y + 7.0,
            connect_frick.w - 24.0,
            18.0,
        ),
        "Connect",
        TEXT,
        1.2,
    );
    view.register_hit(WidgetId::OperatorOfficial, connect_frick);
    y += row_h + 8.0;

    // No Step1 scroll yet: only paint rows that fit above the Federation footer.
    // Count by first-row height then stride (x0138/x0139: header + bottom bar shrink space).
    let browse_top = cy0 + ch - 28.0;
    let row_stride = row_h + 8.0;
    let space_for_recent = (browse_top - 4.0 - y).max(0.0);
    let fit_slots = if space_for_recent + 1e-3 < row_h {
        0
    } else {
        1 + ((space_for_recent - row_h) / row_stride).floor() as usize
    };
    let recent_slots = state
        .connection_profiles
        .len()
        .min(crate::operator_prefs::RECENT_PROFILE_UI_SLOTS)
        .min(fit_slots);
    for i in 0..recent_slots {
        let Some(profile) = state.connection_profiles.get(i) else {
            break;
        };
        let Some(connect_id) = recent_connect_id(i) else {
            break;
        };
        let Some(delete_id) = recent_delete_id(i) else {
            break;
        };
        let row = Rect::new(cx, y, cw, row_h);
        let selected = state.operator == OperatorKind::Custom
            && state.custom_auth_url == profile.auth_url
            && state.custom_world_url == profile.world_url
            && state.custom_assets_url == profile.assets_url
            && state.custom_zenoh_connect == profile.zenoh_connect;
        if selected {
            view.push_card_selected(row, CARD);
        } else {
            view.push_card(row, CARD);
        }
        let recent_icon_x = cx + STEP1_PAD;
        let recent_icon_y = y + (row_h - STEP1_ICON) * 0.5;
        view.push_icon(
            Rect::new(recent_icon_x, recent_icon_y, STEP1_ICON, STEP1_ICON),
            "server",
        );
        let recent_text_x = recent_icon_x + icon_col;
        view.push_label(
            Rect::new(recent_text_x, y + 8.0, recent_label_w, 18.0),
            &profile.display_name,
            TEXT,
            1.35,
        );
        view.push_label(
            Rect::new(recent_text_x, y + 28.0, recent_label_w, 16.0),
            &profile.auth_url,
            MUTED,
            1.0,
        );
        let btn_y = y + (row_h - STEP1_BTN_H) * 0.5;
        let delete = Rect::new(
            cx + cw - STEP1_PAD - STEP1_CONNECT_W - STEP1_GAP - STEP1_DELETE_W,
            btn_y,
            STEP1_DELETE_W,
            STEP1_BTN_H,
        );
        let connect = Rect::new(
            cx + cw - STEP1_PAD - STEP1_CONNECT_W,
            btn_y,
            STEP1_CONNECT_W,
            STEP1_BTN_H,
        );
        view.push_control(delete, state.interact(delete_id, BTN));
        view.push_label(
            Rect::new(delete.x + 8.0, delete.y + 7.0, delete.w - 16.0, 18.0),
            "Delete",
            TEXT,
            1.1,
        );
        view.register_hit(delete_id, delete);
        view.push_control(connect, state.interact(connect_id, ACCENT));
        view.push_label(
            Rect::new(connect.x + 12.0, connect.y + 7.0, connect.w - 24.0, 18.0),
            "Connect",
            TEXT,
            1.2,
        );
        view.register_hit(connect_id, connect);
        y += row_stride;
    }

    let browse = Rect::new(cx, browse_top, cw.min(320.0), 28.0);
    view.push_control(browse, state.interact(WidgetId::OperatorFederation, BTN));
    view.push_label(
        Rect::new(browse.x + 10.0, browse.y + 6.0, browse.w - 20.0, 16.0),
        "Browse federation (Coming soon)",
        MUTED,
        1.0,
    );
    view.register_hit(WidgetId::OperatorFederation, browse);
}

pub(crate) fn build_federation_stub_view(out: &mut AdaptedLayout, state: &DashState) {
    let shell = step1_float_shell_rect(state);
    let body = step1_content_rect(shell);
    let mut view = PageViewBuilder::new(out);
    view.push_shell(shell, BG);
    build_federation_stub_view_inner(&mut view, state, body.x, body.y, body.w, body.h);
}

fn build_federation_stub_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    let content_y = push_step1_header(view, state, cx, cy0, cw);
    view.push_label(
        Rect::new(cx, content_y, cw, 22.0),
        "Browse federation",
        MUTED,
        1.2,
    );
    view.push_label(
        Rect::new(cx, content_y + 36.0, cw, 24.0),
        "Federation directory (Coming soon)",
        TEXT,
        2.0,
    );
    let panels_top = content_y + 72.0;
    let panels_h = (ch - (content_y - cy0) - 140.0).max(80.0);
    let panel = Rect::new(cx, panels_top, cw * 0.62, panels_h);
    view.push_rect(panel, Color::rgba(0.12, 0.13, 0.18, 1.0));
    view.push_label(
        Rect::new(panel.x + 16.0, panel.y + 16.0, panel.w - 32.0, 20.0),
        "Search or enter URL... (unavailable)",
        MUTED,
        1.0,
    );
    view.push_label(
        Rect::new(panel.x + 16.0, panel.y + 56.0, panel.w - 32.0, 60.0),
        "No federation hubs listed yet.\nComing soon.",
        TEXT,
        1.3,
    );
    let detail = Rect::new(cx + cw * 0.66, panels_top, cw * 0.34, panels_h);
    view.push_rect(detail, Color::rgba(0.10, 0.11, 0.15, 1.0));
    view.push_label(
        Rect::new(detail.x + 12.0, detail.y + 16.0, detail.w - 24.0, 40.0),
        "alchemy-node-info.json\n(stub)",
        MUTED,
        1.0,
    );
    view.push_label(
        Rect::new(
            detail.x + 12.0,
            detail.y + detail.h - 80.0,
            detail.w - 24.0,
            40.0,
        ),
        "CONNECT disabled",
        MUTED,
        1.2,
    );
    let back = Rect::new(cx + cw - 140.0, cy0 + ch - 52.0, 120.0, 40.0);
    view.push_rect(back, state.interact(WidgetId::FederationStubBack, BTN));
    view.push_label(
        Rect::new(back.x + 28.0, back.y + 10.0, 80.0, 20.0),
        "BACK",
        TEXT,
        1.5,
    );
    view.register_hit(WidgetId::FederationStubBack, back);
}

const MAIN_PUBLIC_ROW_IDS: [WidgetId; 8] = [
    WidgetId::MainPublicRow0,
    WidgetId::MainPublicRow1,
    WidgetId::MainPublicRow2,
    WidgetId::MainPublicRow3,
    WidgetId::MainPublicRow4,
    WidgetId::MainPublicRow5,
    WidgetId::MainPublicRow6,
    WidgetId::MainPublicRow7,
];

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

pub(crate) fn build_main_hub_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let cx = body.x;
    let cy0 = body.y;
    let cw = body.w;
    let ch = body.h;
    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, body);
    build_main_hub_view_inner(&mut view, state, cx, cy0, cw, ch);
}

fn build_main_hub_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    view.push_label(Rect::new(cx, cy0, cw, 18.0), &state.home_status, MUTED, 1.0);

    let tab_y = cy0 + 28.0;
    let tab_h = 36.0;
    let tab_w = (cw * 0.5 - 6.0).max(120.0);
    let part = Rect::new(cx, tab_y, tab_w, tab_h);
    let org = Rect::new(cx + tab_w + 12.0, tab_y, tab_w, tab_h);
    let part_c = if state.main_hub_tab == MainHubTab::Participation {
        ACCENT
    } else {
        BTN
    };
    let org_c = if !state.server_operator {
        Color::rgba(0.22, 0.23, 0.26, 1.0)
    } else if state.main_hub_tab == MainHubTab::Organizing {
        ACCENT
    } else {
        BTN
    };
    view.push_rect(part, state.interact(WidgetId::MainTabParticipation, part_c));
    view.push_label(
        Rect::new(part.x + 12.0, part.y + 10.0, part.w - 24.0, 16.0),
        "Participation",
        TEXT,
        1.3,
    );
    view.register_hit(WidgetId::MainTabParticipation, part);
    view.push_rect(
        org,
        if state.server_operator {
            state.interact(WidgetId::MainTabOrganizing, org_c)
        } else {
            org_c
        },
    );
    view.push_label(
        Rect::new(org.x + 12.0, org.y + 10.0, org.w - 24.0, 16.0),
        if state.server_operator {
            "Organizing"
        } else {
            "Organizing (Settings)"
        },
        if state.server_operator { TEXT } else { MUTED },
        1.3,
    );
    // Always hittable so off-state can show the Settings tip.
    view.register_hit(WidgetId::MainTabOrganizing, org);

    let body_y = tab_y + tab_h + 16.0;
    let body_h = (ch - (body_y - cy0)).max(80.0);
    // Gate body even if chrome sync / create-back left Organizing while flag is OFF.
    let hub_tab = if state.server_operator {
        state.main_hub_tab
    } else {
        MainHubTab::Participation
    };
    match hub_tab {
        MainHubTab::Participation => {
            build_main_hub_participation_view(view, state, cx, body_y, cw, body_h);
        }
        MainHubTab::Organizing => {
            build_main_hub_organizing_view(view, state, cx, body_y, cw, body_h);
        }
    }
}

fn build_main_hub_participation_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    _ch: f32,
) {
    let mut y = y0;
    view.push_label(
        Rect::new(cx, y, cw, 18.0),
        "Friends & Following - Active sessions",
        TEXT,
        1.4,
    );
    y += 24.0;
    // Compact stub so Public sessions keeps more rows at 960×540.
    view.push_rect(
        Rect::new(cx, y, cw, 32.0),
        Color::rgba(0.10, 0.11, 0.14, 1.0),
    );
    view.push_label(
        Rect::new(cx + 12.0, y + 8.0, cw - 24.0, 16.0),
        "Friends coming soon.",
        MUTED,
        1.0,
    );
    y += 40.0;

    view.push_label(
        Rect::new(cx, y, cw * 0.55, 18.0),
        "Public sessions",
        TEXT,
        1.4,
    );
    let refresh = Rect::new(cx + cw - 100.0, y - 4.0, 100.0, 28.0);
    view.push_rect(refresh, state.interact(WidgetId::MainHubRefresh, BTN));
    view.push_label(
        Rect::new(refresh.x + 16.0, refresh.y + 6.0, 68.0, 16.0),
        "Refresh",
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::MainHubRefresh, refresh);
    y += 28.0;

    let list_h = state.worlds_catalog_list_h();
    let list = Rect::new(cx, y, cw, list_h);
    view.push_rect(list, Color::rgba(0.10, 0.11, 0.14, 1.0));

    // Catalog API already returns visible/joinable rooms only (x007c).
    let page_label;
    if state.worlds_rooms.is_empty() {
        page_label = None;
        let empty_hint = if state.server_operator {
            "No public sessions yet. Refresh, or create one under Organizing."
        } else {
            "No public sessions yet. Refresh, or enable Server Operator in Settings to create."
        };
        view.push_label(
            Rect::new(cx + 12.0, y + 20.0, cw - 24.0, 40.0),
            empty_hint,
            MUTED,
            1.1,
        );
    } else {
        let row_h = 36.0;
        let gap = 4.0;
        let visible = DashState::worlds_catalog_visible_rows(list_h);
        let max_scroll = state.worlds_rooms.len().saturating_sub(visible);
        let start = state.worlds_catalog_scroll.min(max_scroll);
        let end = (start + visible).min(state.worlds_rooms.len());
        view.with_clip(list, |view| {
            for (vis_i, &id) in MAIN_PUBLIC_ROW_IDS.iter().enumerate().take(visible) {
                let room_i = start + vis_i;
                let Some((room_id, visibility, _role, _owner)) = state.worlds_rooms.get(room_i)
                else {
                    break;
                };
                let ry = y + 8.0 + vis_i as f32 * (row_h + gap);
                let r = Rect::new(cx + 8.0, ry, cw - 16.0, row_h);
                let selected = state.worlds_selected.as_deref() == Some(room_id.as_str());
                let base = if selected { ACCENT } else { BTN };
                view.push_rect(r, state.interact(id, base));
                view.push_label(
                    Rect::new(r.x + 8.0, r.y + 10.0, r.w - 16.0, 16.0),
                    format!("{room_id} - {visibility}"),
                    TEXT,
                    1.1,
                );
                view.register_hit(id, r);
            }
        });
        page_label = if max_scroll > 0 {
            Some(format!(
                "{start}-{end}/{n}",
                start = start + 1,
                n = state.worlds_rooms.len()
            ))
        } else {
            None
        };
    }

    let join_y = y + list_h + 8.0;
    let join = Rect::new(cx, join_y, cw.min(280.0), 36.0);
    let join_enabled = state
        .worlds_selected
        .as_ref()
        .is_some_and(|sel| state.worlds_rooms.iter().any(|(id, ..)| id == sel));
    let join_c = if join_enabled { ACCENT } else { BTN };
    view.push_rect(join, state.interact(WidgetId::MainHubJoin, join_c));
    view.push_label(
        Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 16.0),
        "Join",
        TEXT,
        1.3,
    );
    if join_enabled {
        view.register_hit(WidgetId::MainHubJoin, join);
    }
    if let Some(page) = page_label.as_ref() {
        let page_w = 88.0;
        view.push_label(
            Rect::new(cx + cw - page_w, join_y + 10.0, page_w, 16.0),
            page,
            MUTED,
            0.9,
        );
    }
    if !state.worlds_status.is_empty() {
        let status_w = if page_label.is_some() {
            (cw - join.w - 12.0 - 96.0).max(40.0)
        } else {
            (cw - join.w - 12.0).max(40.0)
        };
        view.push_label(
            Rect::new(cx + join.w + 12.0, join_y + 10.0, status_w, 16.0),
            &state.worlds_status,
            MUTED,
            1.0,
        );
    }
}

fn build_main_hub_organizing_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    ch: f32,
) {
    let body = Rect::new(cx, y0, cw, ch);
    // Outer float shell already paints the board; skip flat fill so corners stay (x0142).
    if !state.shell.float_chrome_bars() {
        view.push_rect(body, Color::rgba(0.12, 0.13, 0.16, 1.0));
    }

    let content_h = organizing_content_height(state);
    let max_body_scroll = (content_h - ch).max(0.0);
    let scroll = state.organizing_scroll.clamp(0.0, max_body_scroll);
    let mut y = y0 - scroll;

    // Primary overflow mask: scissor body like Settings (Host / Create stay reachable).
    view.with_clip(body, |view| {
        view.push_label(Rect::new(cx, y, cw, 18.0), "Popular worlds", TEXT, 1.4);
        y += 24.0;
        view.push_rect(
            Rect::new(cx, y, cw, 56.0),
            Color::rgba(0.10, 0.11, 0.14, 1.0),
        );
        view.push_label(
            Rect::new(cx + 12.0, y + 12.0, cw - 24.0, 16.0),
            "Popular catalog is not connected yet.",
            MUTED,
            1.1,
        );
        view.push_label(
            Rect::new(cx + 12.0, y + 32.0, cw - 24.0, 16.0),
            "Coming soon - templates to host from will appear here.",
            MUTED,
            1.0,
        );
        y += 68.0;

        view.push_label(Rect::new(cx, y, cw * 0.55, 18.0), "My worlds", TEXT, 1.4);
        let refresh = Rect::new(cx + cw - 100.0, y - 4.0, 100.0, 28.0);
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
        let max_scroll = state.worlds_rooms.len().saturating_sub(visible);
        let start = state.worlds_catalog_scroll.min(max_scroll);
        let shown = state.worlds_rooms.len().min(visible).max(1);
        let list_h = 8.0 + shown as f32 * (row_h + gap) + 4.0;
        let list = Rect::new(cx, y, cw, list_h);
        view.push_rect(list, Color::rgba(0.10, 0.11, 0.14, 1.0));
        if state.worlds_rooms.is_empty() {
            view.push_label(
                Rect::new(cx + 12.0, y + 20.0, cw - 24.0, 40.0),
                "No owned worlds yet. Create one below, or Refresh after Hosting.",
                MUTED,
                1.1,
            );
        } else {
            for (vis_i, &id) in MAIN_MY_WORLD_ROW_IDS.iter().enumerate().take(visible) {
                let room_i = start + vis_i;
                let Some((room_id, visibility, _role, _owner)) = state.worlds_rooms.get(room_i)
                else {
                    break;
                };
                let ry = y + 8.0 + vis_i as f32 * (row_h + gap);
                let r = Rect::new(cx + 8.0, ry, cw - 16.0, row_h);
                let selected = state.worlds_selected.as_deref() == Some(room_id.as_str());
                let base = if selected { ACCENT } else { BTN };
                view.push_rect(r, state.interact(id, base));
                view.push_label(
                    Rect::new(r.x + 8.0, r.y + 8.0, r.w - 16.0, 16.0),
                    format!("{room_id} - {visibility}"),
                    TEXT,
                    1.0,
                );
                view.register_hit(id, r);
            }
            if max_scroll > 0 {
                view.push_label(
                    Rect::new(cx + 12.0, y + list_h - 18.0, cw - 24.0, 14.0),
                    format!(
                        "{}-{} / {} (row scroll)",
                        start + 1,
                        (start + visible).min(state.worlds_rooms.len()),
                        state.worlds_rooms.len()
                    ),
                    MUTED,
                    0.9,
                );
            }
        }
        y += list_h + 8.0;

        let host = Rect::new(cx, y, cw.min(280.0), 36.0);
        // tuple: (room_id, visibility, role_hint, owner_sub)
        let host_enabled = state.worlds_selected.as_ref().is_some_and(|sel| {
            state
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

        let create = Rect::new(cx, y, cw.min(320.0), 44.0);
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

    // Scroll affordance (wheel on Desktop; buttons for XR / no-wheel).
    if max_body_scroll > 1.0 {
        let up = Rect::new(cx + cw - 44.0, y0 + 8.0, 36.0, 28.0);
        let down = Rect::new(cx + cw - 44.0, y0 + ch - 36.0, 36.0, 28.0);
        view.push_rect(up, state.interact(WidgetId::OrganizingScrollUp, BTN));
        view.push_label(
            Rect::new(up.x + 10.0, up.y + 6.0, 16.0, 16.0),
            "^",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::OrganizingScrollUp, up);
        view.push_rect(down, state.interact(WidgetId::OrganizingScrollDown, BTN));
        view.push_label(
            Rect::new(down.x + 10.0, down.y + 6.0, 16.0, 16.0),
            "v",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::OrganizingScrollDown, down);
    }
}
