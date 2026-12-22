//! Room -> Voice panel, chrome mic / speaker, shield (x0152).

use super::*;

fn voice_room_ui() -> SystemUi {
    use voice_ui::{VoicePeerRow, VoiceView};
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Voice;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.voice = VoiceView {
        peers: vec![
            VoicePeerRow {
                sub: "aaaaaaaa-1".into(),
                ..Default::default()
            },
            VoicePeerRow {
                sub: "bbbbbbbb-2".into(),
                friend: true,
                ..Default::default()
            },
        ],
        ..VoiceView::default()
    };
    ui.rebuild();
    ui
}

#[test]
fn voice_sub_tab_lists_peers_and_arms_selection_actions_only_after_a_pick() {
    let mut ui = voice_room_ui();
    assert!(page_has_hit(&ui, WidgetId::VoiceMicToggle));
    assert!(page_has_hit(&ui, WidgetId::VoicePeerRow1));
    assert!(
        !page_has_hit(&ui, WidgetId::VoicePeerRow2),
        "only two peers"
    );
    assert!(
        !page_has_hit(&ui, WidgetId::VoiceMuteSelected),
        "no selection → inert"
    );
    assert!(
        !page_has_hit(&ui, WidgetId::VoiceShieldToggle),
        "minor default: shield locked, button inert"
    );

    let row = page_hit_rect(&ui, WidgetId::VoicePeerRow1).expect("row 1");
    assert_eq!(ui.on_click(row.x + 1.0, row.y + 1.0), UiAction::None);
    assert_eq!(ui.state.voice_selected.as_deref(), Some("bbbbbbbb-2"));
    let mute = page_hit_rect(&ui, WidgetId::VoiceMuteSelected).expect("mute armed");
    assert_eq!(
        ui.on_click(mute.x + 1.0, mute.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleMuteSelected)
    );
    let block = page_hit_rect(&ui, WidgetId::VoiceBlockSelected).expect("block armed");
    assert_eq!(
        ui.on_click(block.x + 1.0, block.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleBlockSelected)
    );

    // Clicking the picked row again clears the selection and disarms the buttons.
    let row = page_hit_rect(&ui, WidgetId::VoicePeerRow1).expect("row 1");
    ui.on_click(row.x + 1.0, row.y + 1.0);
    assert_eq!(ui.state.voice_selected, None);
    assert!(!page_has_hit(&ui, WidgetId::VoiceMuteSelected));
}

#[test]
fn a_full_peer_list_never_paints_actions_under_the_bottom_bar() {
    use voice_ui::VoicePeerRow;
    let mut ui = voice_room_ui();
    ui.state.voice.peers = (0..voice_ui::MAX_PEER_ROWS)
        .map(|i| VoicePeerRow {
            sub: format!("peer-{i:02}"),
            ..Default::default()
        })
        .collect();
    ui.state.voice.peers_hidden = 3;
    ui.state.voice_selected = Some("peer-00".into());
    ui.rebuild();

    let bar_top = chrome_hit_rect(&ui, WidgetId::TabRoom)
        .expect("bottom tab")
        .y;
    let voice_ids = [
        WidgetId::VoiceMicToggle,
        WidgetId::VoiceVolumeDec,
        WidgetId::VoiceMuteSelected,
        WidgetId::VoiceBlockSelected,
        WidgetId::VoicePeerRow0,
    ];
    for id in voice_ids {
        let r = page_hit_rect(&ui, id).unwrap_or_else(|| panic!("{id:?} must be reachable"));
        assert!(r.y + r.h <= bar_top, "{id:?} overlaps the bottom bar");
    }
    // Every painted peer row stays above the bar; rows that do not fit are not painted.
    let rows = [
        WidgetId::VoicePeerRow0,
        WidgetId::VoicePeerRow1,
        WidgetId::VoicePeerRow2,
        WidgetId::VoicePeerRow3,
        WidgetId::VoicePeerRow4,
        WidgetId::VoicePeerRow5,
    ];
    let mut painted = 0;
    for id in rows {
        if let Some(r) = page_hit_rect(&ui, id) {
            assert!(r.y + r.h <= bar_top, "{id:?} overlaps the bottom bar");
            painted += 1;
        }
    }
    assert!(painted >= 4, "a usable list fits at 960x540: {painted}");
    assert!(painted <= voice_ui::MAX_PEER_ROWS);
}

#[test]
fn voice_buttons_map_to_ops() {
    let mut ui = voice_room_ui();
    let mic = page_hit_rect(&ui, WidgetId::VoiceMicToggle).expect("mic");
    assert_eq!(
        ui.on_click(mic.x + 1.0, mic.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleMic)
    );
    let dec = page_hit_rect(&ui, WidgetId::VoiceVolumeDec).expect("vol -");
    assert_eq!(
        ui.on_click(dec.x + 1.0, dec.y + 1.0),
        UiAction::Voice(VoiceUiOp::VolumeStep(-voice_ui::VOLUME_STEP_PCT))
    );
    // Full volume: `+` is inert (no boost), `-` is live.
    assert!(!page_has_hit(&ui, WidgetId::VoiceVolumeInc));
}

#[test]
fn the_shield_button_is_live_only_for_adults() {
    let mut ui = voice_room_ui();
    ui.state.voice.shield_locked = false;
    ui.rebuild();
    let r = page_hit_rect(&ui, WidgetId::VoiceShieldToggle).expect("adult may opt out");
    assert_eq!(
        ui.on_click(r.x + 1.0, r.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleShield)
    );
}

#[test]
fn safe_mode_is_reachable_from_voice_and_chrome_shield() {
    let mut ui = voice_room_ui();
    let safe = page_hit_rect(&ui, WidgetId::VoiceSafeModeToggle).expect("safe mode");
    assert_eq!(
        ui.on_click(safe.x + 1.0, safe.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleSafeMode)
    );
    let shield = chrome_hit_rect(&ui, WidgetId::Hearing).expect("shield");
    ui.state.show_fps_hud = true;
    ui.rebuild();
    let hud = ui.hud_overlay().expect("hud");
    let fps = hud
        .meta
        .iter()
        .zip(hud.paint.prims.iter())
        .find(|(m, _)| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains("FPS"))
        })
        .map(|(_, p)| p.rect)
        .expect("fps label");
    assert!(
        shield.x + shield.w <= fps[0] + 1.0,
        "shield should sit left of FPS"
    );
    assert_eq!(
        ui.on_click(shield.x + 1.0, shield.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleSafeMode)
    );
}

#[test]
fn the_chrome_mic_mode_menu_selects_mute_normal_and_stubs_stay_gray() {
    let mut ui = voice_room_ui();
    let open = chrome_hit_rect(&ui, WidgetId::MicModeOpen).expect("mic mode");
    assert!(!ui.state.mic_mode_menu_open);
    assert_eq!(ui.on_click(open.x + 1.0, open.y + 1.0), UiAction::None);
    assert!(ui.state.mic_mode_menu_open);
    assert!(chrome_has_hit(&ui, WidgetId::MicModeMute));
    assert!(chrome_has_hit(&ui, WidgetId::MicModeNormal));
    let mute = chrome_hit_rect(&ui, WidgetId::MicModeMute).expect("mute row");
    // Row inset is 4dp inside the menu panel anchored at the mic x.
    assert!(
        (mute.x - (open.x + 4.0)).abs() < 1.0,
        "menu should open under the mic (mute.x={}, open.x={})",
        mute.x,
        open.x
    );
    assert!(
        mute.y >= open.y + open.h,
        "menu should sit below the mic (mute.y={}, open bottom={})",
        mute.y,
        open.y + open.h
    );
    assert!(
        mute.y < open.y + open.h + 48.0,
        "menu should be just under the top bar, not mid-canvas (mute.y={})",
        mute.y
    );
    // Whisper / Shout / Broadcast share MicModeStub (gray; click is a no-op).
    let stub_hits = ui
        .popup_overlay()
        .expect("popup")
        .hits
        .iter()
        .filter(|h| h.widget == WidgetId::MicModeStub)
        .count();
    assert_eq!(stub_hits, 3, "three stub modes");
    let stub = chrome_hit_rect(&ui, WidgetId::MicModeStub).expect("stub");
    assert_eq!(ui.on_click(stub.x + 1.0, stub.y + 1.0), UiAction::None);
    assert!(
        ui.state.mic_mode_menu_open,
        "stub click keeps the menu open"
    );

    // Selecting Normal while muted unmutes.
    let normal = chrome_hit_rect(&ui, WidgetId::MicModeNormal).expect("normal");
    assert_eq!(
        ui.on_click(normal.x + 1.0, normal.y + 1.0),
        UiAction::Voice(VoiceUiOp::SetMicMuted(false))
    );
    assert!(!ui.state.mic_mode_menu_open);

    // Outside a room: open menu, pick Normal → status, no voice op.
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let open = chrome_hit_rect(&ui, WidgetId::MicModeOpen).expect("icon");
    ui.on_click(open.x + 1.0, open.y + 1.0);
    let normal = chrome_hit_rect(&ui, WidgetId::MicModeNormal).expect("normal");
    assert_eq!(ui.on_click(normal.x + 1.0, normal.y + 1.0), UiAction::None);
    assert!(ui.state.connection.home_status.contains("Join a room"));
}

#[test]
fn push_meter_wave_shifts_and_drains_silence() {
    let mut ui = SystemUi::new();
    assert!(!ui.state.push_meter_wave(0), "empty silence is a no-op");
    assert!(ui.state.push_meter_wave(40));
    assert_eq!(
        ui.state.meter_wave[0], 40,
        "newest sample lands on the left"
    );
    assert!(ui.state.push_meter_wave(70));
    assert_eq!(ui.state.meter_wave[0], 70);
    assert_eq!(ui.state.meter_wave[1], 40);
    // Fill the ring with a constant pitch → further identical pushes are stable.
    for _ in 0..voice_ui::INPUT_WAVE_BINS {
        ui.state.push_meter_wave(70);
    }
    assert!(
        !ui.state.push_meter_wave(70),
        "uniform ring ignores duplicate pitch"
    );
    // Silence scrolls from the left; the previous peak walks right, then off.
    assert!(ui.state.push_meter_wave(0));
    assert_eq!(ui.state.meter_wave[0], 0);
    assert_eq!(ui.state.meter_wave[1], 70);
    assert!(ui.state.push_meter_wave(0));
    assert_eq!(ui.state.meter_wave[0], 0);
    assert_eq!(ui.state.meter_wave[1], 0);
    assert_eq!(ui.state.meter_wave[2], 70);
    // After the first silence insert, `INPUT_WAVE_BINS - 1` more zeros clear the ring.
    for _ in 0..(voice_ui::INPUT_WAVE_BINS - 2) {
        assert!(ui.state.push_meter_wave(0));
    }
    assert!(ui.state.meter_wave.iter().all(|&v| v == 0));
    assert!(!ui.state.push_meter_wave(0));
}

#[test]
fn chrome_voice_meter_is_rounded_and_tinted_by_mic_mode() {
    let mut ui = voice_room_ui();
    ui.state.voice.mic_muted = true;
    ui.state.voice.input_level_pct = 45;
    ui.state.voice.gate_mark_pct = 25;
    ui.state.voice.input_pitch_pct = 60;
    // Seed a varied pitch history so the sparkline leaves the silence floor.
    for pct in [10, 40, 75, 55, 90, 30, 60, 45] {
        ui.state.push_meter_wave(pct);
    }
    ui.rebuild();

    let mic = chrome_hit_rect(&ui, WidgetId::MicModeOpen).expect("mic");
    let vol = chrome_hit_rect(&ui, WidgetId::Volume).expect("speaker");
    let hud = ui.hud_overlay().expect("hud");
    let control = crate::spatial_lens::glass::control_payload();
    let mute_border =
        crate::system_ui::paint::to_ui_color(Color::rgba(0.92, 0.28, 0.28, 1.0)).packed();

    let between_mic_vol = |p: &alchemy_ui_core::PaintPrim| {
        p.rect[0] + 0.5 >= mic.x + mic.w
            && p.rect[0] + p.rect[2] <= vol.x + 0.5
            && p.rect[3] <= 28.0
    };
    let muted_meter: Vec<_> = hud
        .meta
        .iter()
        .zip(hud.paint.prims.iter())
        .filter(|(_, p)| between_mic_vol(p))
        .collect();
    let track = muted_meter
        .iter()
        .find(|(m, p)| {
            m.rounded_payload == Some(control)
                && (p.rect[2] - dash::METER_W).abs() < 0.5
                && (p.rect[3] - dash::METER_H).abs() < 0.5
        })
        .expect("full-width rounded track");
    assert_eq!(
        track.0.border_rgba,
        Some(mute_border),
        "Mute track border should match mode tint"
    );
    let track_c = track.1.color.rgba;
    // METER_TRACK (0.52/0.54/0.58) + 22% mute red → r rises above g/b while staying mid-gray.
    assert!(
        track_c[0] > track_c[1] && track_c[0] > track_c[2] && track_c[1] > 0.40,
        "Mute track should keep a light-gray base with red wash baked in: {track_c:?}"
    );
    // Fill/gate use the border-inset span (not CONTROL_RADIUS gap). Sparkline X is tighter.
    let inset = crate::spatial_lens::glass::CONTROL_BORDER_T.max(1.0);
    let span_w = dash::METER_W - inset * 2.0;
    let span_h = dash::METER_H - inset * 2.0;
    let spark_cap = (crate::spatial_lens::glass::CONTROL_RADIUS - inset).max(1.5);
    let spark_left = track.1.rect[0] + inset + spark_cap;
    let spark_right = track.1.rect[0] + dash::METER_W - inset - spark_cap;
    let expected_fill_w = span_w * 0.45;
    let fill_radius = crate::spatial_lens::glass::CONTROL_RADIUS
        .min(expected_fill_w * 0.5)
        .min(span_h * 0.5);
    let fill_payload = crate::spatial_lens::prim::rounded_box_payload(fill_radius, 0.0, 0.0);
    let fill = muted_meter
        .iter()
        .find(|(m, p)| {
            m.rounded_payload == Some(fill_payload)
                && m.border_rgba.is_none()
                && (p.rect[2] - expected_fill_w).abs() < 2.0
                && (p.rect[3] - span_h).abs() < 0.5
                && p.color.rgba[0] > p.color.rgba[1] + 0.15
        })
        .expect("level fill should be ~45% of the inner span");
    assert!(
        (fill.1.rect[0] - (track.1.rect[0] + inset)).abs() < 0.5,
        "fill should start at the border-inset left (no radius gap)"
    );
    let expected_gate_x = track.1.rect[0] + inset + span_w * 0.25;
    assert!(
        muted_meter.iter().any(|(m, p)| {
            m.rounded_payload.is_none()
                && (p.rect[2] - 1.5).abs() < 0.3
                && (p.rect[0] + p.rect[2] * 0.5 - expected_gate_x).abs() < 1.5
        }),
        "gate mark should sit at 25% of the same span as the fill"
    );
    // Pitch sparkline: red stroke prims with varied Y (F0 contour, not a flat silence floor).
    let wave_stroke: Vec<_> = muted_meter
        .iter()
        .filter(|(_, p)| {
            p.rect[3] <= 2.0
                && p.rect[2] >= 1.0
                && p.rect[3] >= 1.0
                && p.color.rgba[0] > p.color.rgba[1] + 0.15
                && p.color.rgba[0] > p.color.rgba[2] + 0.15
        })
        .collect();
    assert!(
        wave_stroke.len() >= 8,
        "Mute pitch sparkline should paint several red-dominant strokes, got {}",
        wave_stroke.len()
    );
    let ys: Vec<f32> = wave_stroke
        .iter()
        .map(|(_, p)| p.rect[1] + p.rect[3] * 0.5)
        .collect();
    let y_min = ys.iter().cloned().fold(f32::INFINITY, f32::min);
    let y_max = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        y_max - y_min > 4.0,
        "varied pitch bins should spread the sparkline vertically, span={}",
        y_max - y_min
    );
    let xs: Vec<f32> = wave_stroke
        .iter()
        .map(|(_, p)| p.rect[0] + p.rect[2] * 0.5)
        .collect();
    let x_min = xs.iter().cloned().fold(f32::INFINITY, f32::min);
    let x_max = xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        x_min + 0.5 >= spark_left && x_max - 0.5 <= spark_right,
        "sparkline X should stay inside residual-radius pad [{spark_left}, {spark_right}], got [{x_min}, {x_max}]"
    );

    ui.state.voice.mic_muted = false;
    ui.rebuild();
    let hud = ui.hud_overlay().expect("hud");
    let live_meter: Vec<_> = hud
        .meta
        .iter()
        .zip(hud.paint.prims.iter())
        .filter(|(_, p)| between_mic_vol(p))
        .collect();
    let normal_border =
        crate::system_ui::paint::to_ui_color(Color::rgba(0.35, 0.85, 0.45, 1.0)).packed();
    assert!(
        live_meter
            .iter()
            .any(|(m, _)| m.border_rgba == Some(normal_border)),
        "Normal track border should match mode tint"
    );
    assert!(
        live_meter.iter().any(|(_, p)| {
            let c = p.color.rgba;
            p.rect[3] <= 2.0
                && p.rect[2] >= 1.0
                && p.rect[3] >= 1.0
                && c[1] > c[0] + 0.15
                && c[1] > c[2] + 0.10
        }),
        "Normal pitch sparkline stroke should be green-dominant"
    );
}

#[test]
fn the_chrome_speaker_opens_room_voice() {
    let mut ui = voice_room_ui();
    ui.state.tab = DashTab::Home;
    ui.state.room_sub_tab = RoomSubTab::Settings;
    ui.rebuild();
    let r = chrome_hit_rect(&ui, WidgetId::Volume).expect("speaker");
    assert_eq!(ui.on_click(r.x + 1.0, r.y + 1.0), UiAction::None);
    assert_eq!(ui.state.tab, DashTab::Room);
    assert_eq!(ui.state.room_sub_tab, RoomSubTab::Voice);
}

#[test]
fn open_mic_menu_dismiss_swallows_speaker_until_closed() {
    let mut ui = voice_room_ui();
    ui.state.tab = DashTab::Home;
    ui.rebuild();
    let open = chrome_hit_rect(&ui, WidgetId::MicModeOpen).expect("mic");
    ui.on_click(open.x + 1.0, open.y + 1.0);
    assert!(ui.state.mic_mode_menu_open);
    let speaker = chrome_hit_rect(&ui, WidgetId::Volume).expect("speaker");
    assert_eq!(
        ui.on_click(speaker.x + 1.0, speaker.y + 1.0),
        UiAction::None
    );
    assert!(
        !ui.state.mic_mode_menu_open,
        "speaker click hits full-canvas dismiss and closes the menu"
    );
    assert_eq!(
        ui.state.tab,
        DashTab::Home,
        "does not navigate while dismissing"
    );
}

#[test]
fn selected_peer_volume_buttons_map_to_ops() {
    let mut ui = voice_room_ui();
    ui.state.voice_selected = Some("aaaaaaaa-1".into());
    ui.state.voice.peers[0].volume_pct = 50;
    ui.rebuild();
    let dec = page_hit_rect(&ui, WidgetId::VoicePeerVolumeDec).expect("peer vol -");
    assert_eq!(
        ui.on_click(dec.x + 1.0, dec.y + 1.0),
        UiAction::Voice(VoiceUiOp::PeerVolumeStep(-voice_ui::VOLUME_STEP_PCT))
    );
    let inc = page_hit_rect(&ui, WidgetId::VoicePeerVolumeInc).expect("peer vol +");
    assert_eq!(
        ui.on_click(inc.x + 1.0, inc.y + 1.0),
        UiAction::Voice(VoiceUiOp::PeerVolumeStep(voice_ui::VOLUME_STEP_PCT))
    );
}

#[test]
fn speaking_and_muted_peers_paint_status_markers() {
    let mut ui = voice_room_ui();
    ui.state.voice.peers[0].speaking = true;
    ui.state.voice.peers[1].muted = true;
    ui.rebuild();
    assert!(
        page_label_contains(&ui, "[talking]"),
        "speaking peer must show [talking]"
    );
    assert!(
        page_label_contains(&ui, "[muted]"),
        "muted peer must show [muted]"
    );
}

#[test]
fn relay_halt_notice_paints_reason_and_restore_guidance() {
    use crate::voice::control::TransmitHaltNotice;

    let mut ui = voice_room_ui();
    ui.state.voice.transmit_halt = TransmitHaltNotice::RelayLost;
    ui.rebuild();
    assert!(
        page_label_contains(&ui, "Relay disconnected"),
        "relay loss must explain why the mic stopped (#526)"
    );

    ui.state.voice.transmit_halt = TransmitHaltNotice::RelayRestored;
    ui.rebuild();
    assert!(
        page_label_contains(&ui, "Relay is back"),
        "relay restore must invite unmute + re-approve (#526)"
    );
}

#[test]
fn settings_voice_rows_map_to_ops() {
    use crate::voice::control::{DeviceRow, DeviceSnapshot, TalkMode};

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Voice;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.voice.talk_mode = TalkMode::Toggle;
    ui.state.voice.devices = DeviceSnapshot {
        inputs: vec![DeviceRow {
            id: "in-1".into(),
            name: "Mic A".into(),
            is_default: true,
        }],
        outputs: vec![DeviceRow {
            id: "out-1".into(),
            name: "Speakers".into(),
            is_default: true,
        }],
        selected_input_id: None,
        selected_output_id: None,
        mic_test: false,
        ..DeviceSnapshot::default()
    };
    scroll_settings_until_hit(&mut ui, WidgetId::SettingsTalkModeToggle);

    let talk = page_hit_rect(&ui, WidgetId::SettingsTalkModeToggle).expect("talk mode");
    assert_eq!(
        ui.on_click(talk.x + 1.0, talk.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleTalkMode)
    );
    scroll_settings_until_hit(&mut ui, WidgetId::SettingsMicTestToggle);
    let mic_test = page_hit_rect(&ui, WidgetId::SettingsMicTestToggle).expect("mic test");
    assert_eq!(
        ui.on_click(mic_test.x + 1.0, mic_test.y + 1.0),
        UiAction::Voice(VoiceUiOp::ToggleMicTest)
    );
    scroll_settings_until_hit(&mut ui, WidgetId::SettingsInputDefault);
    assert!(page_has_hit(&ui, WidgetId::SettingsInputDefault));
    scroll_settings_until_hit(&mut ui, WidgetId::SettingsInputDevice0);
    assert!(page_has_hit(&ui, WidgetId::SettingsInputDevice0));
    scroll_settings_until_hit(&mut ui, WidgetId::SettingsOutputDefault);
    assert!(page_has_hit(&ui, WidgetId::SettingsOutputDefault));
    scroll_settings_until_hit(&mut ui, WidgetId::SettingsOutputDevice0);
    assert!(page_has_hit(&ui, WidgetId::SettingsOutputDevice0));
}
