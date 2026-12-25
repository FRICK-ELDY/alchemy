//! Settings → Voice category: talk mode, mic test, and input/output device pickers.

use super::super::*;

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

pub(super) fn paint_settings_voice(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    use super::super::metrics::{
        SETTINGS_VOICE_DEFAULT_ROW_H, SETTINGS_VOICE_DEVICE_ROW_H, SETTINGS_VOICE_SECTION_GAP,
        SETTINGS_VOICE_SECTION_LABEL_H, SETTINGS_VOICE_TITLE_H, SETTINGS_VOICE_TOGGLE_H,
    };
    use crate::system_ui::voice_ui::MAX_SETTINGS_DEVICE_ROWS;
    use crate::voice::control::TalkMode;

    let v = &state.voice;
    let mut y = y0;
    view.push_label(Rect::new(cx + 24.0, y, cw - 48.0, 22.0), "Voice", TEXT, 1.8);
    y += SETTINGS_VOICE_TITLE_H;

    let talk_label = match v.talk_mode {
        TalkMode::Toggle => "Talk mode: Toggle (click mic) - click for Hold (V / XR context)",
        TalkMode::Hold => "Talk mode: Hold to talk (V / XR context) - click for Toggle",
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
        "Mic test: ON (local loopback - not sent)"
    } else {
        "Mic test: OFF - click to hear yourself locally"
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
