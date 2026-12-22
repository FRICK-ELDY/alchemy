//! Settings overlay: connection profile, operator toggle, laser.

use super::*;

#[test]
fn settings_apply_with_remote_http_needs_second_press_and_shows_warning() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "http://lab.example".into();
    ui.state.refresh_custom_endpoints_from_host();
    // Recent rows push Apply well below the section header.
    ui.state.connection.connection_profiles = (0..3)
        .map(|i| crate::prefs::operator::ConnectionProfile {
            id: format!("auth:https://r{i}.example"),
            display_name: format!("R{i}"),
            auth_url: format!("https://r{i}.example"),
            world_url: format!("https://r{i}.example"),
            assets_url: format!("https://r{i}.example"),
            zenoh_connect: format!("tls/r{i}.example:7447"),
            last_used: i as u64,
            confirmed_operator_id: None,
            confirmed_handle_domain: None,
        })
        .collect();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.scroll_settings_by(720.0);
    ui.rebuild();
    let apply = |ui: &SystemUi| {
        ui.settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnApply)
            .map(|h| h.rect)
            .expect("apply")
    };
    let r = apply(&ui);
    assert_eq!(ui.on_click(r[0] + 1.0, r[1] + 1.0), UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Dash);
    ui.rebuild();
    // The warning must sit right above the Apply row (Recent rows can push Apply far
    // below the section header), not just exist somewhere in the page.
    let settings = ui.settings_overlay().expect("settings");
    let apply_rect = apply(&ui);
    let Some(warning) = ui.state.cleartext_remote_warning() else {
        panic!("cleartext remote warning must be active");
    };
    let near_apply = settings
        .paint
        .prims
        .iter()
        .zip(settings.meta.iter())
        .filter(|(_, m)| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains(warning))
        })
        .any(|(p, _)| {
            let gap = apply_rect[1] - p.rect[1];
            (0.0..=40.0).contains(&gap)
        });
    assert!(
        near_apply,
        "blocked Apply must show its warning within 40px above the Apply row"
    );
    let r = apply(&ui);
    assert_eq!(
        ui.on_click(r[0] + 1.0, r[1] + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
}

#[test]
fn settings_recent_use_blocked_keeps_current_and_marks_the_row() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.operator = OperatorKind::Official;
    ui.state.connection.connection_profiles = vec![crate::prefs::operator::ConnectionProfile {
        id: "auth:http://plain.example:4002".into(),
        display_name: "Plain".into(),
        auth_url: "http://plain.example:4002".into(),
        world_url: "http://plain.example:4003".into(),
        assets_url: "http://plain.example:4004".into(),
        zenoh_connect: "tcp/plain.example:7447".into(),
        last_used: 1,
        confirmed_operator_id: None,
        confirmed_handle_domain: None,
    }];
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.scroll_settings_by(720.0);
    ui.rebuild();
    let use_rect = |ui: &SystemUi| {
        ui.settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnRecent0)
            .map(|h| h.rect)
            .expect("recent use")
    };
    let before = ui.state.current_connection_endpoints();
    let r = use_rect(&ui);
    assert_eq!(ui.on_click(r[0] + 1.0, r[1] + 1.0), UiAction::None);
    assert_eq!(
        ui.state.current_connection_endpoints(),
        before,
        "a blocked Use must not change what Current shows"
    );
    assert_eq!(ui.state.connection.operator, OperatorKind::Official);
    assert!(ui.state.connection.cleartext_remote_pending.is_some());
    ui.rebuild();
    let Some(warning) = ui.state.cleartext_remote_warning() else {
        panic!("cleartext remote warning must be active");
    };
    let row_has_warning = ui
        .settings_overlay()
        .expect("settings")
        .meta
        .iter()
        .any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains(warning))
        });
    assert!(row_has_warning, "blocked Recent row must show the warning");
    let r = use_rect(&ui);
    assert_eq!(
        ui.on_click(r[0] + 1.0, r[1] + 1.0),
        UiAction::ApplyOperatorEndpoints,
        "second Use on the same row confirms"
    );
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
}

#[test]
fn settings_server_operator_toggle_persists_action() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::ServerOperator;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.server_operator = false;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    scroll_settings_until_hit(&mut ui, WidgetId::ServerOperatorToggle);
    let rect = ui
        .settings_overlay()
        .expect("settings overlay")
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::ServerOperatorToggle)
        .map(|hit| hit.rect)
        .expect("server operator toggle");
    let action = ui.on_click(rect[0] + 1.0, rect[1] + 1.0);
    assert_eq!(action, UiAction::ServerOperatorChanged);
    assert!(ui.state.server_operator);
}

#[test]
fn settings_connection_profile_switch_frick_applies_and_resigns() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://lab.example".into();
    ui.state.connection.custom_endpoints_manual = true;
    ui.state
        .set_custom_endpoints(&crate::prefs::operator::Endpoints {
            auth_url: "https://lab.example".into(),
            world_url: "https://lab.example".into(),
            assets_url: "https://lab.example".into(),
            zenoh_connect: "tls/lab.example:7447".into(),
        });
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    // Switch rows sit below the Current summary; scroll them into the clipped panel.
    ui.state.scroll_settings_by(720.0);
    ui.rebuild();
    let settings = ui.settings_overlay().expect("settings");
    assert!(
        settings
            .hits
            .iter()
            .any(|h| h.widget == WidgetId::SettingsConnSwitchFrick),
        "Connection profile FRICK Use must be hittable"
    );
    // x0131: FRICK Use + host + Apply paint as control; Switch row behind Use is card.
    let card = crate::spatial_lens::glass::card_payload();
    let control = crate::spatial_lens::glass::control_payload();
    let use_hit = settings
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnSwitchFrick)
        .expect("frick use hit");
    let use_meta = settings
        .paint
        .prims
        .iter()
        .zip(settings.meta.iter())
        .find(|(p, _)| p.rect == use_hit.rect)
        .map(|(_, m)| m)
        .expect("frick use paint");
    assert_eq!(use_meta.rounded_payload, Some(control));
    let host_hit = settings
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnHost)
        .expect("host hit");
    let host_meta = settings
        .paint
        .prims
        .iter()
        .zip(settings.meta.iter())
        .find(|(p, _)| p.rect == host_hit.rect)
        .map(|(_, m)| m)
        .expect("host paint");
    assert_eq!(host_meta.rounded_payload, Some(control));
    let apply_hit = settings
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnApply)
        .expect("apply hit");
    let apply_meta = settings
        .paint
        .prims
        .iter()
        .zip(settings.meta.iter())
        .find(|(p, _)| p.rect == apply_hit.rect)
        .map(|(_, m)| m)
        .expect("apply paint");
    assert_eq!(apply_meta.rounded_payload, Some(control));
    // Switch row card is the wider rect containing Use (same y band, larger w).
    assert!(
        settings
            .paint
            .prims
            .iter()
            .zip(settings.meta.iter())
            .any(|(p, m)| {
                m.rounded_payload == Some(card)
                    && p.rect[1] <= use_hit.rect[1] + 1.0
                    && p.rect[1] + p.rect[3] >= use_hit.rect[1] + use_hit.rect[3] - 1.0
                    && p.rect[2] > use_hit.rect[2]
            }),
        "FRICK Switch row should be a wider G0 card behind Use"
    );
    let rect = use_hit.rect;
    assert_eq!(
        ui.on_click(rect[0] + 1.0, rect[1] + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.operator, OperatorKind::Official);
    assert!(ui.state.connection.home_logged_in_as.is_none());
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(!ui.state.connection.custom_endpoints_manual);
}

#[test]
fn settings_connection_profile_recent_and_edit_share_prefs_with_step1() {
    let _g = crate::prefs::operator::prefs_env_lock_for_tests();
    let dir = std::env::temp_dir().join(format!("alchemy-x0129-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let prev_appdata = std::env::var_os("APPDATA");
    let prev_home = std::env::var_os("HOME");
    std::env::set_var("APPDATA", &dir);
    std::env::set_var("HOME", &dir);

    let ep = crate::prefs::operator::Endpoints {
        auth_url: "https://edit.example".into(),
        world_url: "https://edit.example".into(),
        assets_url: "https://edit.example".into(),
        zenoh_connect: "tls/relay.other:7447".into(),
    };
    crate::prefs::operator::update_prefs(|prefs| {
        prefs.upsert_recent_profile("edit.example".into(), &ep);
    });

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.home_logged_in_as = None;
    ui.state.reload_connection_profiles();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.scroll_settings_by(720.0);
    ui.rebuild();

    assert!(
        !ui.state.connection.connection_profiles.is_empty(),
        "Settings must see the same Recent prefs as Step1"
    );
    let recent = ui
        .settings_overlay()
        .expect("settings")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnRecent0)
        .map(|h| h.rect)
        .expect("recent use");
    assert_eq!(
        ui.on_click(recent[0] + 1.0, recent[1] + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    assert!(ui.state.connection.custom_endpoints_manual);
    assert_eq!(ui.state.connection.custom_auth_url, "https://edit.example");
    assert_eq!(
        ui.state.connection.custom_zenoh_connect,
        "tls/relay.other:7447"
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);

    // Simulate Desktop apply path writing prefs (same RMW as session_flow).
    let custom_host = ui.state.connection.custom_host.clone();
    let custom_manual = ui.state.connection.custom_endpoints_manual;
    let operator = ui.state.connection.operator;
    let applied = ui.state.current_connection_endpoints();
    crate::prefs::operator::update_prefs(|prefs| {
        prefs.operator_chosen = true;
        prefs.operator = operator;
        prefs.custom_host = custom_host.clone();
        prefs.custom_endpoints_manual = custom_manual;
        prefs.apply_endpoints(&applied);
        prefs.upsert_recent_profile(
            crate::prefs::operator::display_name_for_connection(&custom_host, &applied),
            &applied,
        );
    });

    // Step1 Recent reload must see the same Auth-keyed profile.
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.reload_connection_profiles();
    let step1 = ui
        .state
        .connection
        .connection_profiles
        .iter()
        .find(|p| p.auth_url == "https://edit.example")
        .expect("Step1 Recent must include Settings-applied profile");
    assert_eq!(step1.zenoh_connect, "tls/relay.other:7447");

    let prefs = crate::prefs::operator::load();
    assert_eq!(prefs.operator, OperatorKind::Custom);
    assert!(prefs.custom_endpoints_manual);
    assert_eq!(prefs.zenoh_connect, "tls/relay.other:7447");

    match prev_appdata {
        Some(v) => std::env::set_var("APPDATA", v),
        None => std::env::remove_var("APPDATA"),
    }
    match prev_home {
        Some(v) => std::env::set_var("HOME", v),
        None => std::env::remove_var("HOME"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_connection_profile_blocks_while_in_session() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.home_session_actions_enabled = true;
    ui.state.room.worlds_in_room = true;
    ui.state.room.worlds_waiting_host = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.scroll_settings_by(720.0);
    ui.rebuild();
    let rect = ui
        .settings_overlay()
        .expect("settings")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnSwitchFrick)
        .map(|h| h.rect)
        .expect("frick use");
    assert_eq!(ui.on_click(rect[0] + 1.0, rect[1] + 1.0), UiAction::None);
    assert!(ui.state.connection.home_status.contains("Leave"));
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    assert!(ui.state.connection.home_logged_in_as.is_some());
    // Apply must not mutate operator before the Leave-first gate.
    ui.state.connection.operator = OperatorKind::Official;
    let apply = ui
        .settings_overlay()
        .expect("settings")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnApply)
        .map(|h| h.rect)
        .expect("apply");
    assert_eq!(ui.on_click(apply[0] + 1.0, apply[1] + 1.0), UiAction::None);
    assert_eq!(ui.state.connection.operator, OperatorKind::Official);
}

#[test]
fn settings_connection_advanced_edit_accepts_text() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://lab.example".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.scroll_settings_by(720.0);
    ui.rebuild();
    let adv = ui
        .settings_overlay()
        .expect("settings")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnAdvanced)
        .map(|h| h.rect)
        .expect("advanced");
    assert_eq!(ui.on_click(adv[0] + 1.0, adv[1] + 1.0), UiAction::None);
    assert!(ui.state.connection.custom_advanced_open);
    // Focus Relay via the same path as the Advanced field hit (x0127 model).
    ui.state.focus_custom_endpoint(CustomEndpointField::Relay);
    assert!(ui.accepts_text_input());
    ui.on_text_input("tls/relay.other:7447");
    assert!(ui.state.connection.custom_endpoints_manual);
    assert_eq!(
        ui.state.connection.custom_zenoh_connect,
        "tls/relay.other:7447"
    );
    // Apply sits above the Advanced fields — keep that scroll for the hit.
    ui.rebuild();
    let apply = ui
        .settings_overlay()
        .expect("settings")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SettingsConnApply)
        .map(|h| h.rect)
        .expect("apply");
    assert_eq!(
        ui.on_click(apply[0] + 1.0, apply[1] + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(
        ui.state.connection.custom_zenoh_connect,
        "tls/relay.other:7447"
    );
    assert!(ui.state.connection.custom_endpoints_manual);
}

#[test]
fn settings_laser_show_in_desktop_and_nudge() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Laser;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let show = ui
        .settings_overlay()
        .expect("settings overlay")
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::LaserShowInDesktopToggle)
        .map(|hit| hit.rect)
        .expect("laser show in desktop");
    assert_eq!(
        ui.on_click(show[0] + 1.0, show[1] + 1.0),
        UiAction::LaserConfigChanged
    );
    assert!(ui.state.laser.show_lasers_in_desktop_mode);
    let before = ui.state.laser.laser_smooth_speed;
    let inc = ui
        .settings_overlay()
        .expect("settings overlay")
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::LaserSmoothInc)
        .map(|hit| hit.rect)
        .expect("smooth speed +");
    assert_eq!(
        ui.on_click(inc[0] + 1.0, inc[1] + 1.0),
        UiAction::LaserConfigChanged
    );
    assert!(ui.state.laser.laser_smooth_speed > before);
    let reset = ui
        .settings_overlay()
        .expect("settings overlay")
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::LaserResetDefaults)
        .map(|hit| hit.rect)
        .expect("laser reset");
    assert_eq!(
        ui.on_click(reset[0] + 1.0, reset[1] + 1.0),
        UiAction::LaserConfigChanged
    );
    assert_eq!(ui.state.laser, InteractionLaserConfig::default());
}

fn settings_ui_with_overflow() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Laser;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(
        ui.state.settings_max_scroll() > 1.0,
        "fixture needs overflow for the scrollbar"
    );
    ui
}

#[test]
fn settings_scrollbar_hits_appear_when_content_overflows() {
    let ui = settings_ui_with_overflow();
    assert!(page_has_hit(&ui, WidgetId::SettingsScrollTrack));
    assert!(page_has_hit(&ui, WidgetId::SettingsScrollThumb));
}

#[test]
fn settings_scrollbar_track_click_jumps_toward_pointer() {
    let mut ui = settings_ui_with_overflow();
    let track = page_hit_rect(&ui, WidgetId::SettingsScrollTrack).expect("track");
    let before = ui.state.settings_scroll;
    // Click near the bottom of the track → should scroll toward the end.
    let py = track.y + track.h * 0.9;
    assert_eq!(ui.on_click(track.x + 1.0, py), UiAction::None);
    assert!(
        ui.state.settings_scroll > before,
        "track click should increase scroll (before={before}, after={})",
        ui.state.settings_scroll
    );
    assert!(ui.state.settings_scroll_drag.is_none());
}

#[test]
fn settings_scrollbar_track_press_keeps_drag_after_onclick() {
    // Desktop/XR: on_pointer(primary) then on_click on the same press must not
    // clear a Track drag that pointer already started.
    let mut ui = settings_ui_with_overflow();
    let track = page_hit_rect(&ui, WidgetId::SettingsScrollTrack).expect("track");
    let py = track.y + track.h * 0.75;
    ui.on_pointer(track.x + 1.0, py, true);
    assert!(ui.state.settings_scroll_drag.is_some());
    let after_pointer = ui.state.settings_scroll;
    assert_eq!(ui.on_click(track.x + 1.0, py), UiAction::None);
    assert!(
        ui.state.settings_scroll_drag.is_some(),
        "on_click must not clear an in-progress Track drag"
    );
    assert!((ui.state.settings_scroll - after_pointer).abs() < 0.01);
    // Continue dragging toward the bottom.
    ui.on_pointer(track.x + 1.0, track.y + track.h * 0.95, true);
    assert!(
        ui.state.settings_scroll > after_pointer,
        "continued Track drag should increase scroll further"
    );
}

#[test]
fn settings_scrollbar_thumb_drag_updates_scroll() {
    let mut ui = settings_ui_with_overflow();
    let thumb = page_hit_rect(&ui, WidgetId::SettingsScrollThumb).expect("thumb");
    let track = page_hit_rect(&ui, WidgetId::SettingsScrollTrack).expect("track");
    let start_y = thumb.y + thumb.h * 0.5;
    ui.on_pointer(thumb.x + 1.0, start_y, true);
    assert!(ui.state.settings_scroll_drag.is_some());
    let before = ui.state.settings_scroll;
    // Drag toward the bottom of the track while primary stays down.
    let drag_y = track.y + track.h * 0.85;
    ui.on_pointer(thumb.x + 1.0, drag_y, true);
    assert!(
        ui.state.settings_scroll > before,
        "thumb drag should increase scroll (before={before}, after={})",
        ui.state.settings_scroll
    );
    // Release clears drag; scroll stays.
    let held = ui.state.settings_scroll;
    ui.on_pointer(thumb.x + 1.0, drag_y, false);
    assert!(ui.state.settings_scroll_drag.is_none());
    assert!((ui.state.settings_scroll - held).abs() < 0.01);
}

#[test]
fn settings_left_pane_switches_category_and_resets_scroll() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();

    // Default category is Locomotion; all category buttons are hittable on the left rail.
    assert_eq!(ui.state.settings_category, SettingsCategory::Locomotion);
    assert!(page_has_hit(&ui, WidgetId::TurnModeToggle));
    assert!(!page_has_hit(&ui, WidgetId::LaserShowInDesktopToggle));
    for cat in SettingsCategory::ALL {
        assert!(
            page_has_hit(&ui, cat.widget_id()),
            "missing left-pane button for {cat:?}"
        );
    }

    // Switch to Laser and scroll down.
    let laser_btn = page_hit_rect(&ui, WidgetId::SettingsCatLaser).expect("laser cat");
    assert_eq!(
        ui.on_click(laser_btn.x + 1.0, laser_btn.y + 1.0),
        UiAction::None
    );
    assert_eq!(ui.state.settings_category, SettingsCategory::Laser);
    assert!(page_has_hit(&ui, WidgetId::LaserShowInDesktopToggle));
    assert!(!page_has_hit(&ui, WidgetId::TurnModeToggle));
    ui.state.scroll_settings_by(120.0);
    assert!(ui.state.settings_scroll > 0.0);

    // Switch to Voice -> scroll resets to 0 and Voice controls appear.
    let voice_btn = page_hit_rect(&ui, WidgetId::SettingsCatVoice).expect("voice cat");
    assert_eq!(
        ui.on_click(voice_btn.x + 1.0, voice_btn.y + 1.0),
        UiAction::None
    );
    assert_eq!(ui.state.settings_category, SettingsCategory::Voice);
    assert_eq!(ui.state.settings_scroll, 0.0);
    assert!(page_has_hit(&ui, WidgetId::SettingsTalkModeToggle));
}

#[test]
fn settings_category_switch_drops_text_focus_and_shows_each_category() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Connection;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();

    // Connection host focus accepts text only while Connection is shown.
    ui.state.focus_custom_host();
    assert!(ui.accepts_text_input());

    // Switching category drops that focus so the hidden field stops taking text.
    let laser_btn = page_hit_rect(&ui, WidgetId::SettingsCatLaser).expect("laser cat");
    ui.on_click(laser_btn.x + 1.0, laser_btn.y + 1.0);
    assert!(!ui.state.connection.custom_host_focus);
    assert!(!ui.accepts_text_input());

    // The Advanced room_id field accepts text only on the Debug category.
    ui.state.connection.home_focus = Some(HomeField::RoomId);
    assert!(!ui.accepts_text_input(), "Laser shows no room_id field");
    let debug_btn = page_hit_rect(&ui, WidgetId::SettingsCatDebug).expect("debug cat");
    ui.on_click(debug_btn.x + 1.0, debug_btn.y + 1.0);
    ui.state.connection.home_focus = Some(HomeField::RoomId);
    assert!(ui.accepts_text_input(), "Debug shows the room_id field");
    ui.on_click(laser_btn.x + 1.0, laser_btn.y + 1.0);
    assert!(
        ui.state.connection.home_focus.is_none(),
        "leaving Debug drops room_id focus"
    );
    assert!(!ui.accepts_text_input());

    // Every category paints at least one of its own controls. Safety's report button only
    // exists once someone is recent (x0154).
    ui.state.report.entry.recents = 1;
    let probes = [
        (SettingsCategory::Locomotion, WidgetId::TurnModeToggle),
        (
            SettingsCategory::Interface,
            WidgetId::SettingsDesktopHudHelpToggle,
        ),
        (SettingsCategory::Laser, WidgetId::LaserShowInDesktopToggle),
        (SettingsCategory::Voice, WidgetId::SettingsTalkModeToggle),
        (SettingsCategory::Connection, WidgetId::SettingsConnApply),
        (
            SettingsCategory::ServerOperator,
            WidgetId::ServerOperatorToggle,
        ),
        (SettingsCategory::Safety, WidgetId::SettingsReportOpen),
        (SettingsCategory::Debug, WidgetId::SettingsRoomId),
    ];
    for (cat, probe) in probes {
        let btn = page_hit_rect(&ui, cat.widget_id()).expect("category button");
        ui.on_click(btn.x + 1.0, btn.y + 1.0);
        assert_eq!(ui.state.settings_category, cat);
        assert!(page_has_hit(&ui, probe), "{cat:?} should expose {probe:?}");
    }
}

#[test]
fn settings_desktop_hud_help_toggle_persists_action() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Interface;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    assert!(ui.state.show_desktop_hud_help);
    ui.rebuild();

    let btn = page_hit_rect(&ui, WidgetId::SettingsDesktopHudHelpToggle)
        .expect("desktop hud help toggle");
    let action = ui.on_click(btn.x + 1.0, btn.y + 1.0);
    assert_eq!(action, UiAction::DesktopHudHelpChanged);
    assert!(!ui.state.show_desktop_hud_help);

    let action2 = ui.on_click(btn.x + 1.0, btn.y + 1.0);
    assert_eq!(action2, UiAction::DesktopHudHelpChanged);
    assert!(ui.state.show_desktop_hud_help);

    // Mirrors across Desktop <-> XR via SharedDashLogic chrome sync.
    let mut peer = DashState::default();
    assert!(peer.show_desktop_hud_help);
    ui.state.show_desktop_hud_help = false;
    let mut logic = SharedDashLogic::from_state(&peer);
    assert!(!logic.chrome_eq(&ui.state));
    logic.write_chrome_from(&ui.state);
    assert!(logic.chrome_eq(&ui.state));
    assert!(logic.apply_chrome_to(&mut peer));
    assert!(!peer.show_desktop_hud_help);
}
