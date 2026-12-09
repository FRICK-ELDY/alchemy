//! Settings page view (Laser / Connection profile / Server Operator / Hierarchy).

use super::metrics::{
    laser_show_reset_widths, settings_connection_profile_y, settings_content_height,
    settings_server_operator_y, SETTINGS_CONN_SWITCH_GAP, SETTINGS_CONN_SWITCH_ROW_H,
    SETTINGS_LASER_ROWS_TOP, SETTINGS_LASER_ROW_H, SETTINGS_LASER_Y,
};
use super::*;
use crate::operator_prefs::{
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

fn laser_float_widgets(param: LaserFloatParam) -> (WidgetId, WidgetId) {
    match param {
        LaserFloatParam::SmoothSpeed => (WidgetId::LaserSmoothDec, WidgetId::LaserSmoothInc),
        LaserFloatParam::ModulateStartAngle => {
            (WidgetId::LaserModStartDec, WidgetId::LaserModStartInc)
        }
        LaserFloatParam::ModulateEndAngle => (WidgetId::LaserModEndDec, WidgetId::LaserModEndInc),
        LaserFloatParam::ModulateExponent => (WidgetId::LaserModExpDec, WidgetId::LaserModExpInc),
        LaserFloatParam::ModulateSpeedMultiplier => {
            (WidgetId::LaserModMulDec, WidgetId::LaserModMulInc)
        }
        LaserFloatParam::Stickiness => (WidgetId::LaserStickDec, WidgetId::LaserStickInc),
        LaserFloatParam::ShowPrimaryMin => {
            (WidgetId::LaserPrimaryMinDec, WidgetId::LaserPrimaryMinInc)
        }
    }
}

const HIERARCHY_ROW_IDS: [WidgetId; 8] = [
    WidgetId::HierarchyRow0,
    WidgetId::HierarchyRow1,
    WidgetId::HierarchyRow2,
    WidgetId::HierarchyRow3,
    WidgetId::HierarchyRow4,
    WidgetId::HierarchyRow5,
    WidgetId::HierarchyRow6,
    WidgetId::HierarchyRow7,
];

const SETTINGS_INPUT_DEVICE_IDS: [WidgetId; 8] = [
    WidgetId::SettingsInputDevice0,
    WidgetId::SettingsInputDevice1,
    WidgetId::SettingsInputDevice2,
    WidgetId::SettingsInputDevice3,
    WidgetId::SettingsInputDevice4,
    WidgetId::SettingsInputDevice5,
    WidgetId::SettingsInputDevice6,
    WidgetId::SettingsInputDevice7,
];

const SETTINGS_OUTPUT_DEVICE_IDS: [WidgetId; 8] = [
    WidgetId::SettingsOutputDevice0,
    WidgetId::SettingsOutputDevice1,
    WidgetId::SettingsOutputDevice2,
    WidgetId::SettingsOutputDevice3,
    WidgetId::SettingsOutputDevice4,
    WidgetId::SettingsOutputDevice5,
    WidgetId::SettingsOutputDevice6,
    WidgetId::SettingsOutputDevice7,
];

/// Index of a Settings input-device row widget.
pub(crate) fn settings_input_device_index(id: WidgetId) -> Option<usize> {
    SETTINGS_INPUT_DEVICE_IDS.iter().position(|w| *w == id)
}

/// Index of a Settings output-device row widget.
pub(crate) fn settings_output_device_index(id: WidgetId) -> Option<usize> {
    SETTINGS_OUTPUT_DEVICE_IDS.iter().position(|w| *w == id)
}

fn paint_settings_voice(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    use super::metrics::{
        SETTINGS_VOICE_DEFAULT_ROW_H, SETTINGS_VOICE_DEVICE_ROW_H, SETTINGS_VOICE_SECTION_GAP,
        SETTINGS_VOICE_SECTION_LABEL_H, SETTINGS_VOICE_TITLE_H, SETTINGS_VOICE_TOGGLE_H,
    };
    use crate::system_ui::voice_ui::MAX_SETTINGS_DEVICE_ROWS;
    use crate::voice_control::TalkMode;

    let v = &state.voice;
    let mut y = y0;
    view.push_label(Rect::new(cx + 24.0, y, cw - 48.0, 22.0), "Voice", TEXT, 1.8);
    y += SETTINGS_VOICE_TITLE_H;

    let talk_label = match v.talk_mode {
        TalkMode::Toggle => "Talk mode: Toggle (click mic) — click for Hold (V / XR context)",
        TalkMode::Hold => "Talk mode: Hold to talk (V / XR context) — click for Toggle",
    };
    let talk = Rect::new(cx + 24.0, y, (cw - 48.0).min(640.0), 36.0);
    view.push_rect(
        talk,
        state.interact(WidgetId::SettingsTalkModeToggle, ACCENT),
    );
    view.push_label(
        Rect::new(talk.x + 14.0, talk.y + 9.0, talk.w - 28.0, 18.0),
        talk_label,
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::SettingsTalkModeToggle, talk);
    y += SETTINGS_VOICE_TOGGLE_H;

    let test_label = if v.mic_test {
        "Mic test: ON (local loopback — not sent)"
    } else {
        "Mic test: OFF — click to hear yourself locally"
    };
    let test = Rect::new(cx + 24.0, y, (cw - 48.0).min(520.0), 36.0);
    view.push_rect(test, state.interact(WidgetId::SettingsMicTestToggle, BTN));
    view.push_label(
        Rect::new(test.x + 14.0, test.y + 9.0, test.w - 28.0, 18.0),
        test_label,
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::SettingsMicTestToggle, test);
    y += SETTINGS_VOICE_TOGGLE_H;

    view.push_label(
        Rect::new(cx + 24.0, y, cw - 48.0, 18.0),
        "Input device (switch closes the mic until you unmute again)",
        MUTED,
        1.0,
    );
    y += SETTINGS_VOICE_SECTION_LABEL_H;
    let def_in = Rect::new(cx + 24.0, y, (cw - 48.0).min(420.0), 28.0);
    let in_selected_default = v.devices.prefer_default_input;
    view.push_rect(
        def_in,
        if in_selected_default {
            ACCENT
        } else {
            state.interact(WidgetId::SettingsInputDefault, BTN)
        },
    );
    view.push_label(
        Rect::new(def_in.x + 12.0, def_in.y + 6.0, def_in.w - 24.0, 16.0),
        "Default input",
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::SettingsInputDefault, def_in);
    y += SETTINGS_VOICE_DEFAULT_ROW_H;
    for (row, id) in v
        .devices
        .inputs
        .iter()
        .zip(SETTINGS_INPUT_DEVICE_IDS)
        .take(MAX_SETTINGS_DEVICE_ROWS)
    {
        let rect = Rect::new(cx + 24.0, y, (cw - 48.0).min(520.0), 26.0);
        let selected =
            !in_selected_default && v.devices.selected_input_id.as_deref() == Some(row.id.as_str());
        let label = if row.is_default {
            format!("{} (default)", row.name)
        } else {
            row.name.clone()
        };
        view.push_rect(
            rect,
            if selected {
                ACCENT
            } else {
                state.interact(id, BTN)
            },
        );
        view.push_label(
            Rect::new(rect.x + 12.0, rect.y + 5.0, rect.w - 24.0, 16.0),
            label,
            TEXT,
            1.0,
        );
        view.register_hit(id, rect);
        y += SETTINGS_VOICE_DEVICE_ROW_H;
    }

    y += SETTINGS_VOICE_SECTION_GAP;
    view.push_label(
        Rect::new(cx + 24.0, y, cw - 48.0, 18.0),
        "Output device",
        MUTED,
        1.0,
    );
    y += SETTINGS_VOICE_SECTION_LABEL_H;
    let def_out = Rect::new(cx + 24.0, y, (cw - 48.0).min(420.0), 28.0);
    let out_selected_default = v.devices.prefer_default_output;
    view.push_rect(
        def_out,
        if out_selected_default {
            ACCENT
        } else {
            state.interact(WidgetId::SettingsOutputDefault, BTN)
        },
    );
    view.push_label(
        Rect::new(def_out.x + 12.0, def_out.y + 6.0, def_out.w - 24.0, 16.0),
        "Default output",
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::SettingsOutputDefault, def_out);
    y += SETTINGS_VOICE_DEFAULT_ROW_H;
    for (row, id) in v
        .devices
        .outputs
        .iter()
        .zip(SETTINGS_OUTPUT_DEVICE_IDS)
        .take(MAX_SETTINGS_DEVICE_ROWS)
    {
        let rect = Rect::new(cx + 24.0, y, (cw - 48.0).min(520.0), 26.0);
        let selected = !out_selected_default
            && v.devices.selected_output_id.as_deref() == Some(row.id.as_str());
        let label = if row.is_default {
            format!("{} (default)", row.name)
        } else {
            row.name.clone()
        };
        view.push_rect(
            rect,
            if selected {
                ACCENT
            } else {
                state.interact(id, BTN)
            },
        );
        view.push_label(
            Rect::new(rect.x + 12.0, rect.y + 5.0, rect.w - 24.0, 16.0),
            label,
            TEXT,
            1.0,
        );
        view.register_hit(id, rect);
        y += SETTINGS_VOICE_DEVICE_ROW_H;
    }
}

pub(crate) fn build_settings_view(out: &mut AdaptedLayout, state: &DashState) {
    let panel = state.settings_panel_rect();
    let panel_h = panel.h;
    let content_h = settings_content_height(state);
    let max_scroll = (content_h - panel_h).max(0.0);
    let scroll = state.settings_scroll.clamp(0.0, max_scroll);
    let cx = panel.x;
    let cy0 = panel.y;
    let cw = panel.w;
    let y0 = cy0 - scroll;
    let mut view = PageViewBuilder::new(out);

    view.push_center_board(state, panel);
    view.with_clip(panel, |view| {
        view.push_label(
            Rect::new(cx + 24.0, y0 + 16.0, cw - 48.0, 24.0),
            "Locomotion",
            TEXT,
            2.0,
        );
        view.push_label(
            Rect::new(cx + 24.0, y0 + 48.0, cw - 48.0, 22.0),
            &state.max_speed_label,
            TEXT,
            1.5,
        );

        let toggle = Rect::new(cx + 24.0, y0 + 80.0, (cw - 48.0).min(420.0), 40.0);
        view.push_rect(toggle, state.interact(WidgetId::TurnModeToggle, ACCENT));
        view.push_label(
            Rect::new(toggle.x + 16.0, toggle.y + 10.0, toggle.w - 32.0, 22.0),
            &state.turn_mode_label,
            TEXT,
            1.4,
        );
        view.register_hit(WidgetId::TurnModeToggle, toggle);

        view.push_label(
            Rect::new(cx + 24.0, y0 + 132.0, cw - 48.0, 18.0),
            &state.snap_degrees_label,
            TEXT,
            1.2,
        );
        view.push_label(
            Rect::new(cx + 24.0, y0 + 154.0, cw - 48.0, 18.0),
            &state.smooth_turn_label,
            TEXT,
            1.2,
        );

        let hs = Rect::new(cx + 24.0, y0 + 184.0, (cw - 48.0).min(520.0), 40.0);
        let hs_color = if state.hotswitch_available {
            state.interact(WidgetId::HotswitchAutoToggle, ACCENT)
        } else {
            Color::rgba(0.25, 0.26, 0.28, 1.0)
        };
        view.push_rect(hs, hs_color);
        view.push_label(
            Rect::new(hs.x + 16.0, hs.y + 10.0, hs.w - 32.0, 22.0),
            &state.hotswitch_label,
            TEXT,
            1.4,
        );
        if state.hotswitch_available {
            view.register_hit(WidgetId::HotswitchAutoToggle, hs);
        }

        let laser_y = y0 + SETTINGS_LASER_Y;
        view.push_label(
            Rect::new(cx + 24.0, laser_y, cw - 48.0, 22.0),
            "Laser",
            TEXT,
            1.8,
        );
        view.push_label(
            Rect::new(cx + 24.0, laser_y + 22.0, cw - 48.0, 16.0),
            "XR: ShowPrimaryMin + Smooth/Modulate. Stick -> Desktop Lens (XR Stick -> later).",
            MUTED,
            0.95,
        );
        let row_w = (cw - 48.0).max(0.0);
        let (show_w, gap, reset_w) = laser_show_reset_widths(row_w);
        let show_d = Rect::new(cx + 24.0, laser_y + 40.0, show_w, 36.0);
        if show_w > 0.0 {
            view.push_rect(
                show_d,
                state.interact(WidgetId::LaserShowInDesktopToggle, ACCENT),
            );
            view.push_label(
                Rect::new(
                    show_d.x + 12.0,
                    show_d.y + 8.0,
                    (show_d.w - 24.0).max(0.0),
                    20.0,
                ),
                if state.laser.show_lasers_in_desktop_mode {
                    "ShowInDesktop: ON (-> L3)"
                } else {
                    "ShowInDesktop: OFF"
                },
                TEXT,
                1.2,
            );
            view.register_hit(WidgetId::LaserShowInDesktopToggle, show_d);
        }
        if reset_w > 0.0 {
            let reset = Rect::new(show_d.x + show_d.w + gap, laser_y + 40.0, reset_w, 36.0);
            view.push_rect(reset, state.interact(WidgetId::LaserResetDefaults, BTN));
            view.push_label(
                Rect::new(
                    reset.x + 10.0,
                    reset.y + 8.0,
                    (reset.w - 20.0).max(0.0),
                    20.0,
                ),
                "Reset defaults",
                TEXT,
                1.15,
            );
            view.register_hit(WidgetId::LaserResetDefaults, reset);
        }
        let mut row_y = laser_y + SETTINGS_LASER_ROWS_TOP;
        for param in LaserFloatParam::ALL {
            let label = state.laser.format_float_label(param);
            view.push_label(
                Rect::new(cx + 24.0, row_y, cw - 48.0, 18.0),
                label,
                TEXT,
                1.1,
            );
            let (dec_id, inc_id) = laser_float_widgets(param);
            let dec = Rect::new(cx + 24.0, row_y + 20.0, 44.0, 28.0);
            let inc = Rect::new(cx + 76.0, row_y + 20.0, 44.0, 28.0);
            view.push_rect(dec, state.interact(dec_id, BTN));
            view.push_label(
                Rect::new(dec.x + 14.0, dec.y + 6.0, 20.0, 16.0),
                "-",
                TEXT,
                1.3,
            );
            view.register_hit(dec_id, dec);
            view.push_rect(inc, state.interact(inc_id, BTN));
            view.push_label(
                Rect::new(inc.x + 14.0, inc.y + 6.0, 20.0, 16.0),
                "+",
                TEXT,
                1.3,
            );
            view.register_hit(inc_id, inc);
            row_y += SETTINGS_LASER_ROW_H;
        }

        // --- Connection profile (x0129): distinct from Server Operator ---
        let conn_y0 = y0 + settings_connection_profile_y();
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
            "auth {}  ·  world {}\nassets {}  ·  relay {}",
            current_ep.auth_url,
            current_ep.world_url,
            current_ep.assets_url,
            current_ep.zenoh_connect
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
        let row_w = (cw - 48.0).max(0.0);
        let label_w = (row_w - SETTINGS_CONN_USE_W - SETTINGS_CONN_GAP).max(80.0);
        // FRICK public
        {
            let row = Rect::new(cx + 24.0, conn_y, row_w, SETTINGS_CONN_SWITCH_ROW_H);
            view.push_card(row, CARD);
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 4.0, label_w - 12.0, 16.0),
                FRICK_PUBLIC_DISPLAY_NAME,
                TEXT,
                1.15,
            );
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 20.0, label_w - 12.0, 14.0),
                FRICK_PUBLIC_DISPLAY_HOST,
                MUTED,
                0.9,
            );
            let use_btn = Rect::new(
                row.x + label_w + SETTINGS_CONN_GAP,
                row.y + 4.0,
                SETTINGS_CONN_USE_W,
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
        let recent_slots = state.connection_profiles.len().min(RECENT_PROFILE_UI_SLOTS);
        for i in 0..recent_slots {
            let Some(profile) = state.connection_profiles.get(i) else {
                break;
            };
            let Some(use_id) = settings_conn_recent_id(i) else {
                break;
            };
            let row = Rect::new(cx + 24.0, conn_y, row_w, SETTINGS_CONN_SWITCH_ROW_H);
            view.push_card(row, CARD);
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 4.0, label_w - 12.0, 16.0),
                &profile.display_name,
                TEXT,
                1.15,
            );
            // The blocked Recent row explains itself in place (Edit row may be off-screen).
            let (sub_text, sub_color) =
                match state.cleartext_remote_warning_for(&profile.endpoints()) {
                    Some(warning) => (warning, DANGER),
                    None => (profile.auth_url.as_str(), MUTED),
                };
            view.push_label(
                Rect::new(row.x + 12.0, row.y + 20.0, label_w - 12.0, 14.0),
                sub_text,
                sub_color,
                0.9,
            );
            let use_btn = Rect::new(
                row.x + label_w + SETTINGS_CONN_GAP,
                row.y + 4.0,
                SETTINGS_CONN_USE_W,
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
        let host_field_w = (row_w - SETTINGS_CONN_APPLY_W - SETTINGS_CONN_GAP).max(120.0);
        let host_field = Rect::new(cx + 24.0, conn_y, host_field_w, 36.0);
        let apply_btn = Rect::new(
            host_field.x + host_field.w + SETTINGS_CONN_GAP,
            conn_y,
            SETTINGS_CONN_APPLY_W,
            36.0,
        );
        let host_focused = state.custom_host_focus;
        let host_selected = host_focused && state.field_select_all;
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
        let mut host_shown = state.custom_host.clone();
        if host_focused && !state.ime_preedit_paint.is_empty() {
            host_shown.push_str(&state.ime_preedit_paint);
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
            if state.custom_host.is_empty() && !host_focused {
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
        let adv_label = if state.custom_advanced_open {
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

        if state.custom_advanced_open {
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
                let focused = state.custom_endpoint_focus == Some(field);
                let selected = focused && state.field_select_all;
                let fc = if selected {
                    FIELD_SELECT
                } else if focused {
                    FIELD_FOCUS
                } else {
                    FIELD
                };
                view.push_control(row_field, state.interact(wid, fc));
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
            if state.custom_endpoints_manual {
                view.push_label(
                    Rect::new(cx + 24.0, conn_y, cw - 48.0, 16.0),
                    "Individual mode - Apply uses these four URLs",
                    MUTED,
                    0.95,
                );
                conn_y += 18.0;
            }
        } else {
            let preview_ep = if state.custom_endpoints_manual {
                state.custom_endpoints()
            } else {
                expand_custom(&state.custom_host)
            };
            let preview = format!(
                "auth {}  ·  world {}  ·  assets {}  ·  relay {}",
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

        let so_y = y0 + settings_server_operator_y(state);
        view.push_label(
            Rect::new(cx + 24.0, so_y, cw - 48.0, 22.0),
            "Server Operator",
            TEXT,
            1.8,
        );
        view.push_label(
            Rect::new(cx + 24.0, so_y + 26.0, cw - 48.0, 36.0),
            "Hosts a world on this PC (CPU/GPU load). Not recommended on weak machines.",
            MUTED,
            1.0,
        );
        let so = Rect::new(cx + 24.0, so_y + 68.0, (cw - 48.0).min(520.0), 40.0);
        view.push_rect(so, state.interact(WidgetId::ServerOperatorToggle, ACCENT));
        view.push_label(
            Rect::new(so.x + 16.0, so.y + 10.0, so.w - 32.0, 22.0),
            if state.server_operator {
                "Server Operator: ON - Organizing enabled"
            } else {
                "Server Operator: OFF - join only"
            },
            TEXT,
            1.4,
        );
        view.register_hit(WidgetId::ServerOperatorToggle, so);

        let mut adv_y = so_y + 124.0;
        if state.session_shell_active() && !state.home_status.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, so_y + 116.0, cw - 48.0, 28.0),
                &state.home_status,
                Color::rgba(0.95, 0.75, 0.35, 1.0),
                1.1,
            );
            adv_y = so_y + 152.0;
        }

        view.push_label(
            Rect::new(cx + 24.0, adv_y, cw - 48.0, 22.0),
            "Hierarchy (Epoch)",
            TEXT,
            1.8,
        );
        let hier_up = Rect::new(cx + 24.0, adv_y + 26.0, 72.0, 28.0);
        let hier_dn = Rect::new(cx + 104.0, adv_y + 26.0, 72.0, 28.0);
        view.push_rect(hier_up, state.interact(WidgetId::HierarchyScrollUp, BTN));
        view.push_label(
            Rect::new(hier_up.x + 12.0, hier_up.y + 6.0, 48.0, 16.0),
            "Up",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::HierarchyScrollUp, hier_up);
        view.push_rect(hier_dn, state.interact(WidgetId::HierarchyScrollDown, BTN));
        view.push_label(
            Rect::new(hier_dn.x + 8.0, hier_dn.y + 6.0, 56.0, 16.0),
            "Down",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::HierarchyScrollDown, hier_dn);
        let collapse_armed = state
            .hierarchy_selected
            .and_then(|id| {
                state
                    .hierarchy_rows
                    .iter()
                    .find(|r| r.row_id == id)
                    .map(|r| r.has_children)
            })
            .unwrap_or(false);
        let hier_col = Rect::new(cx + 184.0, adv_y + 26.0, 110.0, 28.0);
        if collapse_armed {
            view.push_rect(hier_col, state.interact(WidgetId::HierarchyCollapse, BTN));
            view.push_label(
                Rect::new(hier_col.x + 8.0, hier_col.y + 6.0, 94.0, 16.0),
                "Collapse",
                TEXT,
                1.2,
            );
            view.register_hit(WidgetId::HierarchyCollapse, hier_col);
        } else {
            view.push_rect(hier_col, BTN);
            view.push_label(
                Rect::new(hier_col.x + 8.0, hier_col.y + 6.0, 94.0, 16.0),
                "Collapse",
                MUTED,
                1.2,
            );
        }

        let mut hier_y = adv_y + 60.0;
        let hier_row_h = 26.0;
        if state.hierarchy_rows.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, hier_y, cw - 48.0, 18.0),
                "No Epoch rows yet (join a Live room).",
                MUTED,
                1.0,
            );
            hier_y += 28.0;
        } else {
            for (i, row) in state.hierarchy_rows.iter().take(8).enumerate() {
                let id = HIERARCHY_ROW_IDS[i];
                let row_r = Rect::new(cx + 24.0, hier_y, cw - 48.0, hier_row_h);
                let selected = state.hierarchy_selected == Some(row.row_id);
                let base = if selected {
                    Color::rgba(0.22, 0.36, 0.30, 1.0)
                } else {
                    BTN
                };
                view.push_rect(row_r, state.interact(id, base));
                view.push_label(
                    Rect::new(cx + 36.0, hier_y + 4.0, cw - 72.0, 18.0),
                    row.label(),
                    TEXT,
                    0.95,
                );
                view.register_hit(id, row_r);
                hier_y += hier_row_h + 3.0;
            }
        }
        adv_y = hier_y + 8.0;

        if !state.epoch_xray_text.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, adv_y, cw - 48.0, 22.0),
                "Tape X-Ray",
                TEXT,
                1.8,
            );
            view.push_label(
                Rect::new(cx + 24.0, adv_y + 26.0, cw - 48.0, 88.0),
                &state.epoch_xray_text,
                MUTED,
                0.95,
            );
            adv_y += 120.0;
        }

        view.push_label(
            Rect::new(cx + 24.0, adv_y, cw - 48.0, 22.0),
            "Advanced room (debug)",
            TEXT,
            1.8,
        );
        view.push_label(
            Rect::new(cx + 24.0, adv_y + 26.0, cw - 48.0, 28.0),
            "Prefer Main hub for catalog Join/Host. These use a fixed ROOM_ID (env retarget).",
            MUTED,
            1.0,
        );

        let room_field = Rect::new(cx + 24.0, adv_y + 60.0, (cw - 48.0).min(420.0), 36.0);
        let room_editable = state.home_logged_in_as.is_some();
        let room_focused = room_editable && state.home_focus == Some(HomeField::RoomId);
        let room_selected = room_focused && state.field_select_all;
        view.push_rect(
            room_field,
            if room_selected {
                FIELD_SELECT
            } else if room_focused {
                FIELD_FOCUS
            } else if room_editable {
                state.interact(WidgetId::SettingsRoomId, BTN)
            } else {
                BTN
            },
        );
        let room_label = if !room_editable {
            if state.home_room_id.is_empty() {
                "room_id (sign in to edit)".into()
            } else {
                format!("room_id: {} (sign in to edit)", state.home_room_id)
            }
        } else if state.home_room_id.is_empty() {
            "room_id (click + type)".into()
        } else {
            format!("room_id: {}", state.home_room_id)
        };
        view.push_label(
            Rect::new(
                room_field.x + 12.0,
                room_field.y + 8.0,
                room_field.w - 24.0,
                20.0,
            ),
            room_label,
            if room_editable { TEXT } else { MUTED },
            1.2,
        );
        if room_editable {
            view.register_hit(WidgetId::SettingsRoomId, room_field);
        }

        let btn_y = adv_y + 108.0;
        let join = Rect::new(cx + 24.0, btn_y, 160.0, 40.0);
        let start = Rect::new(cx + 200.0, btn_y, 180.0, 40.0);
        // Join / Start are PCVR-delegable (x0123 Start · x0124 Join); Desktop owns HTTP.
        let signed_in = state.home_logged_in_as.is_some();
        let not_in_session = !state.session_shell_active();
        let join_ok = signed_in && not_in_session;
        let start_ok = signed_in && not_in_session;
        if join_ok {
            view.push_rect(join, state.interact(WidgetId::SettingsJoinRoom, BTN));
            view.push_label(
                Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 20.0),
                "Join room",
                TEXT,
                1.3,
            );
            view.register_hit(WidgetId::SettingsJoinRoom, join);
        } else {
            let join_l = if state.session_shell_active() {
                "Join (Leave first)"
            } else if state.home_logged_in_as.is_none() {
                "Join (sign in)"
            } else {
                "Join (Desktop)"
            };
            view.push_rect(join, BTN);
            view.push_label(
                Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 20.0),
                join_l,
                MUTED,
                1.2,
            );
        }
        if start_ok {
            view.push_rect(
                start,
                state.interact(WidgetId::SettingsStartSession, ACCENT),
            );
            view.push_label(
                Rect::new(start.x + 12.0, start.y + 10.0, start.w - 24.0, 20.0),
                "Start session",
                TEXT,
                1.3,
            );
            view.register_hit(WidgetId::SettingsStartSession, start);
        } else {
            let start_l = if state.session_shell_active() {
                "Start (Leave first)"
            } else {
                "Start (sign in)"
            };
            view.push_rect(start, BTN);
            view.push_label(
                Rect::new(start.x + 12.0, start.y + 10.0, start.w - 24.0, 20.0),
                start_l,
                MUTED,
                1.2,
            );
        }
        view.push_label(
            Rect::new(cx + 24.0, btn_y + 48.0, cw - 48.0, 18.0),
            &state.home_status,
            MUTED,
            1.0,
        );

        // Safety (x0154): report someone met recently, also after leaving the room.
        let safety_y = btn_y + 76.0;
        view.push_label(
            Rect::new(cx + 24.0, safety_y, cw - 48.0, 22.0),
            "Safety",
            TEXT,
            1.8,
        );
        let entry = &state.report.entry;
        let can_report = entry.recents > 0;
        let report_btn = Rect::new(cx + 24.0, safety_y + 28.0, (cw - 48.0).min(420.0), 36.0);
        view.push_rect(
            report_btn,
            if can_report {
                state.interact(WidgetId::SettingsReportOpen, BTN_DANGER)
            } else {
                Color::rgba(0.18, 0.18, 0.20, 0.85)
            },
        );
        view.push_label(
            Rect::new(
                report_btn.x + 14.0,
                report_btn.y + 9.0,
                report_btn.w - 28.0,
                18.0,
            ),
            "Report a recent participant...",
            if can_report { TEXT } else { MUTED },
            1.2,
        );
        if can_report {
            view.register_hit(WidgetId::SettingsReportOpen, report_btn);
        }
        let safety_hint = match &entry.draft {
            Some((who, secs)) => format!(
                "Kept audio of {who}: {} left (memory only).",
                crate::voice_report::clock(*secs)
            ),
            None if can_report => {
                "Works after leaving a room, with or without audio. Names only are remembered."
                    .to_owned()
            }
            None => "Nobody to report yet (people you meet in a room appear here).".to_owned(),
        };
        view.push_label(
            Rect::new(cx + 24.0, safety_y + 70.0, cw - 48.0, 18.0),
            safety_hint,
            MUTED,
            1.0,
        );

        // Voice (x0152 Phase 2): talk mode, mic test, device pickers (RAM only).
        let voice_y = safety_y + super::metrics::SETTINGS_SAFETY_H;
        paint_settings_voice(view, state, cx, voice_y, cw);
    });

    // Resonite-style scrollbar (outside content clip so the thumb stays visible).
    if let Some(bar) = super::metrics::settings_scrollbar_geom(panel, content_h, scroll) {
        let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
        let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
        let pill = |r: Rect| {
            let radius = 0.5 * r.w.min(r.h);
            crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
        };
        view.push_rect_styled(
            bar.track,
            state.interact(WidgetId::SettingsScrollTrack, track_base),
            Some(pill(bar.track)),
            None,
        );
        view.register_hit(WidgetId::SettingsScrollTrack, bar.track);
        view.push_rect_styled(
            bar.thumb,
            state.interact(WidgetId::SettingsScrollThumb, thumb_base),
            Some(pill(bar.thumb)),
            None,
        );
        view.register_hit(WidgetId::SettingsScrollThumb, bar.thumb);
    }
}
