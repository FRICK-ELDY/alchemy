//! Pre-auth display & lightweight preferences panel and diagnostic FPS default tests (s-987).
//!
//! Guarantees verified:
//! - Welcome and Sign-in can open/close the pre-auth display preferences panel (reduced motion,
//!   lightweight display, close) without exposing post-auth Settings categories.
//! - Closing the panel returns to the exact prior screen and restores prior focus (text, secret,
//!   or control focus) while keeping typed input untouched.
//! - Toggling display preferences emits `UiAction::DisplayPrefsChanged` only (no network action
//!   and no connection/endpoint mutation) and round-trips through `OnboardingPrefs` + `SharedDashLogic`.
//! - Diagnostic FPS readout is hidden by default and only shown when explicitly enabled.

use super::*;
use crate::prefs::operator::{OnboardingPrefs, OperatorKind};

const VIEWPORT_MATRIX: [(f32, f32); 5] = [
    (480.0, 800.0),
    (960.0, 540.0),
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (3440.0, 1440.0),
];

fn click_center(ui: &mut SystemUi, r: Rect) -> UiAction {
    ui.on_click(r.x + r.w * 0.5, r.y + r.h * 0.5)
}

fn rect_in_bounds(r: Rect, w: f32, h: f32) -> bool {
    r.w > 1.0
        && r.h > 1.0
        && r.x >= -0.5
        && r.y >= -0.5
        && r.x + r.w <= w + 0.5
        && r.y + r.h <= h + 0.5
}

fn welcome_ui(w: f32, h: f32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = w;
    ui.state.canvas_h = h;
    ui.state.fps_label = "60 FPS".into();
    ui.state.time_label = "12:34".into();
    ui.rebuild();
    ui
}

fn signin_ui(w: f32, h: f32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Login;
    ui.state.canvas_w = w;
    ui.state.canvas_h = h;
    ui.state.fps_label = "60 FPS".into();
    ui.state.time_label = "12:34".into();
    ui.rebuild();
    ui
}

#[test]
fn welcome_opens_and_closes_display_prefs_across_matrix_without_exposing_full_settings() {
    for (w, h) in VIEWPORT_MATRIX {
        let mut ui = welcome_ui(w, h);
        let initial_operator = ui.state.connection.operator;
        let initial_endpoints = ui.state.current_connection_endpoints();

        let Some(open_btn) = chrome_hit_rect(&ui, WidgetId::GatewayPrefsOpen) else {
            panic!("viewport {w}x{h}: Welcome utility bar must expose GatewayPrefsOpen");
        };
        assert!(
            rect_in_bounds(open_btn, w, h),
            "viewport {w}x{h}: GatewayPrefsOpen out of bounds: {open_btn:?}"
        );
        assert_eq!(click_center(&mut ui, open_btn), UiAction::None);
        assert!(ui.state.gateway_prefs_open);
        assert!(ui.state.step1_shows_welcome());
        assert_eq!(ui.state.tab, DashTab::Home);
        assert!(!ui.accepts_text_input());

        assert_overlay_hits_match_paint(&ui, &format!("gateway-prefs-welcome-{w}x{h}"));

        // Only pre-auth display preferences controls are exposed; post-auth Settings categories are absent.
        for expected in [
            WidgetId::GatewayPrefsReducedMotion,
            WidgetId::GatewayPrefsLightweightDisplay,
            WidgetId::GatewayPrefsClose,
        ] {
            let Some(rect) = page_hit_rect(&ui, expected) else {
                panic!("viewport {w}x{h}: missing {expected:?} in pre-auth preferences panel");
            };
            assert!(
                rect_in_bounds(rect, w, h),
                "viewport {w}x{h}: {expected:?} out of bounds: {rect:?}"
            );
        }
        for forbidden in [
            WidgetId::SettingsCatLocomotion,
            WidgetId::SettingsCatInterface,
            WidgetId::SettingsCatLaser,
            WidgetId::SettingsCatVoice,
            WidgetId::SettingsCatConnection,
            WidgetId::SettingsCatServerOperator,
            WidgetId::SettingsCatSafety,
            WidgetId::SettingsCatDebug,
            WidgetId::ServerOperatorToggle,
            WidgetId::SettingsConnApply,
        ] {
            assert!(
                !page_has_hit(&ui, forbidden),
                "viewport {w}x{h}: post-auth Settings widget {forbidden:?} must not appear pre-auth"
            );
        }

        // Toggle both settings: emits local DisplayPrefsChanged only, never alters endpoints.
        let Some(motion_btn) = page_hit_rect(&ui, WidgetId::GatewayPrefsReducedMotion) else {
            panic!("missing GatewayPrefsReducedMotion");
        };
        assert_eq!(
            click_center(&mut ui, motion_btn),
            UiAction::DisplayPrefsChanged
        );
        assert!(ui.state.reduced_motion);

        let Some(light_btn) = page_hit_rect(&ui, WidgetId::GatewayPrefsLightweightDisplay) else {
            panic!("missing GatewayPrefsLightweightDisplay");
        };
        assert_eq!(
            click_center(&mut ui, light_btn),
            UiAction::DisplayPrefsChanged
        );
        assert!(ui.state.lightweight_display);
        assert_eq!(ui.state.connection.operator, initial_operator);
        assert_eq!(ui.state.current_connection_endpoints(), initial_endpoints);

        // Close returns directly to Welcome with no stray focus.
        let Some(close_btn) = page_hit_rect(&ui, WidgetId::GatewayPrefsClose) else {
            panic!("missing GatewayPrefsClose");
        };
        assert_eq!(click_center(&mut ui, close_btn), UiAction::None);
        assert!(!ui.state.gateway_prefs_open);
        assert!(ui.state.step1_shows_welcome());
        assert_eq!(ui.state.connection.home_focus, None);
        assert_eq!(ui.state.auth_control_focus, None);
        assert!(page_has_hit(&ui, WidgetId::WelcomeStart));
    }
}

#[test]
fn signin_opens_display_prefs_and_restores_screen_and_focus_on_close() {
    // 1. Restore text field focus (Identifier) and typed input.
    let mut ui = signin_ui(1280.0, 720.0);
    let Some(id_field) = page_hit_rect(&ui, WidgetId::HomeFieldIdentifier) else {
        panic!("Sign-in must expose HomeFieldIdentifier");
    };
    assert_eq!(click_center(&mut ui, id_field), UiAction::None);
    ui.on_text_input("alice@example.com");
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Identifier));
    assert!(ui.accepts_text_input());

    let Some(open_btn) = page_hit_rect(&ui, WidgetId::GatewayPrefsOpen) else {
        panic!("Sign-in header must expose GatewayPrefsOpen");
    };
    assert_eq!(click_center(&mut ui, open_btn), UiAction::None);
    assert!(ui.state.gateway_prefs_open);
    // While modal is open, background text field must reject text input.
    assert!(!ui.accepts_text_input());
    ui.on_text_input("should-not-leak");
    assert_eq!(ui.state.connection.home_identifier, "alice@example.com");

    // Closing via button restores Step2Auth + Identifier focus.
    let Some(close_btn) = page_hit_rect(&ui, WidgetId::GatewayPrefsClose) else {
        panic!("missing GatewayPrefsClose");
    };
    assert_eq!(click_center(&mut ui, close_btn), UiAction::None);
    assert!(!ui.state.gateway_prefs_open);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Identifier));
    assert!(ui.accepts_text_input());

    // 2. Restore secret field focus (Password) via Esc close path.
    let Some(pw_field) = page_hit_rect(&ui, WidgetId::HomeFieldPassword) else {
        panic!("Sign-in must expose HomeFieldPassword");
    };
    assert_eq!(click_center(&mut ui, pw_field), UiAction::None);
    ui.on_text_input("s3cr3t");
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    assert!(!ui.wants_ime());

    let Some(open_btn2) = page_hit_rect(&ui, WidgetId::GatewayPrefsOpen) else {
        panic!("missing GatewayPrefsOpen");
    };
    assert_eq!(click_center(&mut ui, open_btn2), UiAction::None);
    assert!(ui.state.gateway_prefs_open);
    assert!(ui.close_gateway_prefs_panel());
    assert!(!ui.state.gateway_prefs_open);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    assert_eq!(ui.state.connection.home_password, "s3cr3t");
    assert!(!ui.wants_ime());

    // 3. Keyboard-only open/toggle/close from Sign-in control focus restores that control focus.
    ui.state.connection.home_focus = None;
    ui.state.auth_control_focus = Some(WidgetId::GatewayPrefsOpen);
    ui.rebuild();
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert!(ui.state.gateway_prefs_open);
    assert_eq!(
        ui.state.gateway_prefs_focus,
        Some(WidgetId::GatewayPrefsReducedMotion)
    );
    assert_eq!(ui.on_home_space_key(), UiAction::DisplayPrefsChanged);
    assert!(ui.state.reduced_motion);
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.gateway_prefs_focus,
        Some(WidgetId::GatewayPrefsLightweightDisplay)
    );
    assert_eq!(ui.on_home_enter(), UiAction::DisplayPrefsChanged);
    assert!(ui.state.lightweight_display);
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.gateway_prefs_focus,
        Some(WidgetId::GatewayPrefsClose)
    );
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert!(!ui.state.gateway_prefs_open);
    assert_eq!(
        ui.state.auth_control_focus,
        Some(WidgetId::GatewayPrefsOpen)
    );
}

#[test]
fn display_prefs_persist_across_restart_and_never_mutate_connection_or_network() {
    let mut prefs = OnboardingPrefs::default();
    assert!(!prefs.reduced_motion);
    assert!(!prefs.lightweight_display);
    assert!(!prefs.show_fps_hud);

    let initial_operator = prefs.operator;
    let initial_endpoints = prefs.endpoints();

    // Legacy JSON without the new display fields deserializes safely with defaults off.
    let legacy_json = r#"{
        "operator_chosen": false,
        "operator": "official",
        "custom_host": "127.0.0.1",
        "auth_url": "http://127.0.0.1:4001",
        "world_url": "http://127.0.0.1:4003",
        "assets_url": "http://127.0.0.1:4002",
        "zenoh_connect": "tcp/127.0.0.1:7447"
    }"#;
    let legacy_parsed: OnboardingPrefs = match serde_json::from_str(legacy_json) {
        Ok(v) => v,
        Err(err) => panic!("legacy OnboardingPrefs JSON must parse: {err}"),
    };
    assert!(!legacy_parsed.reduced_motion);
    assert!(!legacy_parsed.lightweight_display);
    assert!(!legacy_parsed.show_fps_hud);

    // Persisting display prefs survives JSON roundtrip (simulating client restart) without
    // modifying operator or endpoints.
    prefs.reduced_motion = true;
    prefs.lightweight_display = true;
    prefs.show_fps_hud = false;
    let raw = match serde_json::to_string_pretty(&prefs) {
        Ok(v) => v,
        Err(err) => panic!("OnboardingPrefs serialize failed: {err}"),
    };
    let reloaded: OnboardingPrefs = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(err) => panic!("OnboardingPrefs deserialize failed: {err}"),
    };
    assert!(reloaded.reduced_motion);
    assert!(reloaded.lightweight_display);
    assert!(!reloaded.show_fps_hud);
    assert_eq!(reloaded.operator, initial_operator);
    assert_eq!(reloaded.endpoints(), initial_endpoints);

    // SharedDashLogic sync carries display prefs across Desktop <-> XR.
    let mut src = SystemUi::new();
    src.state.reduced_motion = true;
    src.state.lightweight_display = true;
    src.state.show_fps_hud = true;
    src.state.connection.operator = OperatorKind::Custom;
    let logic = SharedDashLogic::from_state(&src.state);
    let mut dst = DashState::default();
    assert!(logic.apply_chrome_to(&mut dst));
    assert!(dst.reduced_motion);
    assert!(dst.lightweight_display);
    assert!(dst.show_fps_hud);
}

#[test]
fn fps_diagnostic_hud_is_hidden_by_default_and_toggled_via_settings_interface() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Interface;
    ui.state.canvas_w = 1280.0;
    ui.state.canvas_h = 720.0;
    ui.state.time_label = "14:30".into();
    ui.state.fps_label = "60 FPS".into();
    ui.rebuild();

    let hud_has_fps = |ui: &SystemUi| {
        ui.hud_overlay().is_some_and(|hud| {
            hud.meta.iter().any(|m| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str() == "60 FPS")
            })
        })
    };

    // Default: FPS diagnostic readout is hidden.
    assert!(!ui.state.show_fps_hud);
    assert!(!hud_has_fps(&ui));

    // Explicitly enabling via Settings -> Interface shows FPS readout and returns DisplayPrefsChanged.
    let Some(fps_btn) = page_hit_rect(&ui, WidgetId::SettingsShowFpsHudToggle) else {
        panic!("Settings -> Interface must expose SettingsShowFpsHudToggle");
    };
    assert_eq!(
        click_center(&mut ui, fps_btn),
        UiAction::DisplayPrefsChanged
    );
    assert!(ui.state.show_fps_hud);
    assert!(hud_has_fps(&ui));

    // Toggling off hides it again.
    let Some(fps_btn2) = page_hit_rect(&ui, WidgetId::SettingsShowFpsHudToggle) else {
        panic!("Settings -> Interface must keep SettingsShowFpsHudToggle");
    };
    assert_eq!(
        click_center(&mut ui, fps_btn2),
        UiAction::DisplayPrefsChanged
    );
    assert!(!ui.state.show_fps_hud);
    assert!(!hud_has_fps(&ui));
}

#[test]
fn dash_toggle_close_clears_gateway_prefs_modal_state() {
    let mut ui = welcome_ui(1280.0, 720.0);
    let Some(open_btn) = chrome_hit_rect(&ui, WidgetId::GatewayPrefsOpen) else {
        panic!("Welcome must expose GatewayPrefsOpen");
    };
    assert_eq!(click_center(&mut ui, open_btn), UiAction::None);
    assert!(ui.state.gateway_prefs_open);

    // Closing Dash via toggle() clears transient modal & saved focus so reopening starts clean.
    ui.toggle();
    assert!(!ui.state.open);
    assert!(!ui.state.gateway_prefs_open);
    assert_eq!(ui.state.gateway_prefs_focus, None);
    assert_eq!(ui.state.gateway_prefs_return_focus, None);
}

#[test]
fn gateway_prefs_card_padding_click_stays_open_while_backdrop_click_closes() {
    let mut ui = welcome_ui(1280.0, 720.0);
    let Some(open_btn) = chrome_hit_rect(&ui, WidgetId::GatewayPrefsOpen) else {
        panic!("Welcome must expose GatewayPrefsOpen");
    };
    assert_eq!(click_center(&mut ui, open_btn), UiAction::None);
    assert!(ui.state.gateway_prefs_open);

    // Clicking inside the modal card header/padding (not on a button) must not dismiss it.
    let Some(panel) = page_hit_rect(&ui, WidgetId::GatewayPrefsPanel) else {
        panic!("GatewayPrefs must register GatewayPrefsPanel hit sink");
    };
    assert_eq!(ui.on_click(panel.x + 6.0, panel.y + 6.0), UiAction::None);
    assert!(ui.state.gateway_prefs_open);

    // Clicking outside the card on the backdrop closes the modal and returns to Welcome.
    assert_eq!(ui.on_click(4.0, 4.0), UiAction::None);
    assert!(!ui.state.gateway_prefs_open);
    assert!(ui.state.step1_shows_welcome());
}
