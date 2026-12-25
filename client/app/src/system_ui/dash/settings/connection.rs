//! Settings → Connection profile category: current endpoints, switch list, and edit/advanced.

use super::super::metrics::{SETTINGS_CONN_SWITCH_GAP, SETTINGS_CONN_SWITCH_ROW_H};
use super::super::*;
use crate::prefs::operator::{
    expand_custom, FRICK_PUBLIC_DISPLAY_HOST, FRICK_PUBLIC_DISPLAY_NAME, RECENT_PROFILE_UI_SLOTS,
};

const SETTINGS_CONN_USE_W: f32 = 72.0;
const SETTINGS_CONN_APPLY_W: f32 = 108.0;
const SETTINGS_CONN_GAP: f32 = 12.0;

fn settings_conn_recent_id(index: usize) -> Option<WidgetId> {
    match index {
        0 => Some(WidgetId::SettingsConnRecent0),
        1 => Some(WidgetId::SettingsConnRecent1),
        2 => Some(WidgetId::SettingsConnRecent2),
        3 => Some(WidgetId::SettingsConnRecent3),
        _ => None,
    }
}

pub(super) fn paint_settings_connection(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    cx: f32,
    conn_y0: f32,
    cw: f32,
) {
    // --- Connection profile (x0129): distinct from Server Operator ---
    let mut conn_y = conn_y0;
    view.push_label(
        Rect::new(cx + 24.0, conn_y, cw - 48.0, 22.0),
        "Connection profile",
        TEXT,
        1.8,
    );
    conn_y += 26.0;
    view.push_label(
        Rect::new(cx + 24.0, conn_y, cw - 48.0, 32.0),
        "Switch or edit where you connect. Apply re-signs in (Leave room first if in session).",
        MUTED,
        1.0,
    );
    conn_y += 36.0;

    view.push_label(
        Rect::new(cx + 24.0, conn_y, cw - 48.0, 18.0),
        "Current",
        TEXT,
        1.2,
    );
    conn_y += 22.0;
    let current_name = state.current_connection_display_name();
    let current_ep = state.current_connection_endpoints();
    view.push_label(
        Rect::new(cx + 24.0, conn_y, cw - 48.0, 18.0),
        &current_name,
        TEXT,
        1.3,
    );
    conn_y += 20.0;
    let summary = format!(
        "auth {}  |  world {}\nassets {}  |  relay {}",
        current_ep.auth_url, current_ep.world_url, current_ep.assets_url, current_ep.zenoh_connect
    );
    view.push_label(
        Rect::new(cx + 24.0, conn_y, cw - 48.0, 32.0),
        &summary,
        MUTED,
        0.9,
    );
    conn_y += 36.0;

    view.push_label(
        Rect::new(cx + 24.0, conn_y, cw - 48.0, 18.0),
        "Switch",
        TEXT,
        1.2,
    );
    conn_y += 20.0;
    let row_w = (cw - 48.0).max(1.0);
    let use_w = SETTINGS_CONN_USE_W.min((row_w * 0.35).max(48.0));
    let label_w = (row_w - use_w - SETTINGS_CONN_GAP - 8.0).max(40.0);
    // FRICK public
    {
        let row = Rect::new(cx + 24.0, conn_y, row_w, SETTINGS_CONN_SWITCH_ROW_H);
        view.push_card(row, CARD);
        view.push_label(
            Rect::new(row.x + 12.0, row.y + 4.0, (label_w - 12.0).max(1.0), 16.0),
            FRICK_PUBLIC_DISPLAY_NAME,
            TEXT,
            1.15,
        );
        view.push_label(
            Rect::new(row.x + 12.0, row.y + 20.0, (label_w - 12.0).max(1.0), 14.0),
            FRICK_PUBLIC_DISPLAY_HOST,
            MUTED,
            0.9,
        );
        let use_btn = Rect::new(
            (row.x + row.w - use_w - 4.0).max(row.x + 4.0),
            row.y + 4.0,
            use_w,
            SETTINGS_CONN_SWITCH_ROW_H - 8.0,
        );
        view.push_control(
            use_btn,
            state.interact(WidgetId::SettingsConnSwitchFrick, ACCENT),
        );
        view.push_label(
            Rect::new(use_btn.x + 10.0, use_btn.y + 6.0, use_btn.w - 20.0, 16.0),
            "Use",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::SettingsConnSwitchFrick, use_btn);
        conn_y += SETTINGS_CONN_SWITCH_ROW_H + SETTINGS_CONN_SWITCH_GAP;
    }
    let recent_slots = state
        .connection
        .connection_profiles
        .len()
        .min(RECENT_PROFILE_UI_SLOTS);
    for i in 0..recent_slots {
        let Some(profile) = state.connection.connection_profiles.get(i) else {
            break;
        };
        let Some(use_id) = settings_conn_recent_id(i) else {
            break;
        };
        let row = Rect::new(cx + 24.0, conn_y, row_w, SETTINGS_CONN_SWITCH_ROW_H);
        view.push_card(row, CARD);
        view.push_label(
            Rect::new(row.x + 12.0, row.y + 4.0, (label_w - 12.0).max(1.0), 16.0),
            &profile.display_name,
            TEXT,
            1.15,
        );
        // The blocked Recent row explains itself in place (Edit row may be off-screen).
        let (sub_text, sub_color) = match state.cleartext_remote_warning_for(&profile.endpoints()) {
            Some(warning) => (warning, DANGER),
            None => (profile.auth_url.as_str(), MUTED),
        };
        view.push_label(
            Rect::new(row.x + 12.0, row.y + 20.0, (label_w - 12.0).max(1.0), 14.0),
            sub_text,
            sub_color,
            0.9,
        );
        let use_btn = Rect::new(
            (row.x + row.w - use_w - 4.0).max(row.x + 4.0),
            row.y + 4.0,
            use_w,
            SETTINGS_CONN_SWITCH_ROW_H - 8.0,
        );
        view.push_control(use_btn, state.interact(use_id, ACCENT));
        view.push_label(
            Rect::new(use_btn.x + 10.0, use_btn.y + 6.0, use_btn.w - 20.0, 16.0),
            "Use",
            TEXT,
            1.1,
        );
        view.register_hit(use_id, use_btn);
        conn_y += SETTINGS_CONN_SWITCH_ROW_H + SETTINGS_CONN_SWITCH_GAP;
    }

    view.push_label(Rect::new(cx + 24.0, conn_y, 48.0, 18.0), "Edit", TEXT, 1.2);
    // A pending remote-cleartext confirmation is drawn on the row right above Apply
    // (same row as "Edit", no reflow) so the blocked press is explained where the user
    // is looking; the Recent rows can push Apply far below the section header.
    if let Some(warning) = state.cleartext_remote_warning() {
        view.push_label(
            Rect::new(cx + 24.0 + 56.0, conn_y, (cw - 48.0 - 56.0).max(0.0), 18.0),
            warning,
            DANGER,
            1.0,
        );
    }
    conn_y += 24.0;
    let apply_w = SETTINGS_CONN_APPLY_W.min((row_w * 0.40).max(72.0));
    let host_field_w = (row_w - apply_w - SETTINGS_CONN_GAP).max(60.0);
    let host_field = Rect::new(cx + 24.0, conn_y, host_field_w, 36.0);
    let apply_btn = Rect::new(
        (cx + 24.0 + row_w - apply_w).max(host_field.x + host_field.w + 4.0),
        conn_y,
        apply_w,
        36.0,
    );
    let host_focused = state.connection.custom_host_focus;
    let host_selected = host_focused && state.connection.field_select_all;
    let host_fc = if host_selected {
        FIELD_SELECT
    } else if host_focused {
        FIELD_FOCUS
    } else {
        FIELD
    };
    view.push_control(
        host_field,
        state.interact(WidgetId::SettingsConnHost, host_fc),
    );
    let mut host_shown = state.connection.custom_host.clone();
    if host_focused && !state.connection.ime_preedit_paint.is_empty() {
        host_shown.push_str(&state.connection.ime_preedit_paint);
    }
    if host_shown.is_empty() {
        host_shown = if host_focused {
            "_".into()
        } else {
            "host / Auth URL".into()
        };
    } else if host_focused && !host_selected {
        host_shown.push('_');
    }
    view.push_label(
        Rect::new(
            host_field.x + 10.0,
            host_field.y + 8.0,
            host_field.w - 20.0,
            20.0,
        ),
        &host_shown,
        if state.connection.custom_host.is_empty() && !host_focused {
            MUTED
        } else {
            TEXT
        },
        1.15,
    );
    view.register_hit(WidgetId::SettingsConnHost, host_field);
    view.push_control(
        apply_btn,
        state.interact(WidgetId::SettingsConnApply, ACCENT),
    );
    view.push_label(
        Rect::new(
            apply_btn.x + 16.0,
            apply_btn.y + 8.0,
            apply_btn.w - 32.0,
            20.0,
        ),
        "Apply",
        TEXT,
        1.25,
    );
    view.register_hit(WidgetId::SettingsConnApply, apply_btn);
    conn_y += 44.0;

    let adv_toggle = Rect::new(cx + 24.0, conn_y, 160.0, 22.0);
    let adv_label = if state.connection.custom_advanced_open {
        "Advanced (hide)"
    } else {
        "Advanced"
    };
    view.push_label(
        adv_toggle,
        adv_label,
        state.interact(WidgetId::SettingsConnAdvanced, MUTED),
        1.1,
    );
    view.register_hit(WidgetId::SettingsConnAdvanced, adv_toggle);
    conn_y += 26.0;

    if state.connection.custom_advanced_open {
        let fields = [
            (
                CustomEndpointField::Auth,
                state.connection.custom_auth_url.as_str(),
                "https://example.com",
            ),
            (
                CustomEndpointField::World,
                state.connection.custom_world_url.as_str(),
                "https://example.com",
            ),
            (
                CustomEndpointField::Assets,
                state.connection.custom_assets_url.as_str(),
                "https://example.com",
            ),
            (
                CustomEndpointField::Relay,
                state.connection.custom_zenoh_connect.as_str(),
                "tls/relay.example.com:7447",
            ),
        ];
        for (field, value, placeholder) in fields {
            let wid = field.settings_widget_id();
            let label_w = 64.0;
            view.push_label(
                Rect::new(cx + 24.0, conn_y + 6.0, label_w, 18.0),
                field.label(),
                MUTED,
                1.0,
            );
            let row_field = Rect::new(
                cx + 24.0 + label_w + 8.0,
                conn_y,
                (row_w - label_w - 8.0).max(80.0),
                28.0,
            );
            let focused = state.connection.custom_endpoint_focus == Some(field);
            let selected = focused && state.connection.field_select_all;
            let fc = if selected {
                FIELD_SELECT
            } else if focused {
                FIELD_FOCUS
            } else {
                FIELD
            };
            view.push_control(row_field, state.interact(wid, fc));
            let mut shown = value.to_string();
            if focused && !state.connection.ime_preedit_paint.is_empty() {
                shown.push_str(&state.connection.ime_preedit_paint);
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
                    row_field.y + 5.0,
                    row_field.w - 12.0,
                    18.0,
                ),
                &shown,
                if value.is_empty() && !focused {
                    MUTED
                } else {
                    TEXT
                },
                1.0,
            );
            view.register_hit(wid, row_field);
            conn_y += 34.0;
        }
        if state.connection.custom_endpoints_manual {
            view.push_label(
                Rect::new(cx + 24.0, conn_y, cw - 48.0, 16.0),
                "Individual mode - Apply uses these four URLs",
                MUTED,
                0.95,
            );
            conn_y += 18.0;
        }
    } else {
        let preview_ep = if state.connection.custom_endpoints_manual {
            state.custom_endpoints()
        } else {
            expand_custom(&state.connection.custom_host)
        };
        let preview = format!(
            "auth {}  |  world {}  |  assets {}  |  relay {}",
            preview_ep.auth_url,
            preview_ep.world_url,
            preview_ep.assets_url,
            preview_ep.zenoh_connect
        );
        view.push_label(
            Rect::new(cx + 24.0, conn_y, cw - 48.0, 16.0),
            &preview,
            MUTED,
            0.9,
        );
        conn_y += 20.0;
    }
    let _ = conn_y; // height owned by metrics::settings_connection_profile_block_h
}
