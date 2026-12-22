//! Responsive primary Welcome screen tests (s-976) and `step1-primary-picker` retirement checks.

use super::*;
use crate::api::auth::AffiliationState;
use crate::prefs::operator::{
    ConnectionProfile, OperatorKind, FRICK_PUBLIC_DISPLAY_HOST, FRICK_PUBLIC_DISPLAY_NAME,
};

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

fn rect_in_bounds(r: Rect, w: f32, h: f32) -> bool {
    r.w > 1.0
        && r.h > 1.0
        && r.x >= -0.5
        && r.y >= -0.5
        && r.x + r.w <= w + 0.5
        && r.y + r.h <= h + 0.5
}

fn rects_disjoint(a: Rect, b: Rect) -> bool {
    a.x + a.w <= b.x + 0.5
        || b.x + b.w <= a.x + 0.5
        || a.y + a.h <= b.y + 0.5
        || b.y + b.h <= a.y + 0.5
}

#[test]
fn first_run_welcome_primary_click_and_enter_match_frick_public() {
    // Even if stale Custom / localhost state was seeded, Welcome click and Enter must
    // both advance to FRICK public (Official) and never silently connect to localhost.
    let mut click_ui = welcome_ui(1280.0, 720.0);
    click_ui.state.connection.operator = OperatorKind::Custom;
    click_ui.state.connection.custom_host = "127.0.0.1".into();
    click_ui.state.refresh_custom_endpoints_from_host();
    click_ui.rebuild();

    assert!(click_ui.state.step1_shows_welcome());
    assert!(page_label_contains(&click_ui, FRICK_PUBLIC_DISPLAY_NAME));
    assert!(page_label_contains(&click_ui, FRICK_PUBLIC_DISPLAY_HOST));
    assert!(page_label_contains(&click_ui, "はじめる"));
    assert!(page_label_contains(&click_ui, "別のサーバーに接続"));

    let Some(start) = page_hit_rect(&click_ui, WidgetId::WelcomeStart) else {
        panic!("Welcome must expose WelcomeStart primary CTA");
    };
    assert_eq!(
        click_ui.on_click(start.x + 2.0, start.y + 2.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(click_ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(click_ui.state.connection.operator, OperatorKind::Official);
    let click_ep = click_ui.state.current_connection_endpoints();

    let mut enter_ui = welcome_ui(1280.0, 720.0);
    enter_ui.state.connection.operator = OperatorKind::Custom;
    enter_ui.state.connection.custom_host = "127.0.0.1".into();
    enter_ui.state.refresh_custom_endpoints_from_host();
    enter_ui.rebuild();

    assert_eq!(enter_ui.on_home_enter(), UiAction::ApplyOperatorEndpoints);
    assert_eq!(enter_ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(enter_ui.state.connection.operator, OperatorKind::Official);
    assert_eq!(enter_ui.state.current_connection_endpoints(), click_ep);
}

#[test]
fn welcome_other_server_and_back_preserves_connection_settings() {
    let mut ui = welcome_ui(1280.0, 720.0);
    let initial_operator = ui.state.connection.operator;
    let initial_host = ui.state.connection.custom_host.clone();
    let initial_ep = ui.state.current_connection_endpoints();

    let Some(other) = page_hit_rect(&ui, WidgetId::WelcomeOtherServer) else {
        panic!("Welcome must expose WelcomeOtherServer");
    };
    assert_eq!(ui.on_click(other.x + 2.0, other.y + 2.0), UiAction::None);
    assert!(!ui.state.step1_shows_welcome());
    assert!(ui.state.step1_can_return_to_welcome());
    assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomToggle));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustomHost));

    // Expand Direct connect and edit host inside the picker without pressing Connect.
    let Some(toggle_rect) = page_hit_rect(&ui, WidgetId::OperatorCustomToggle) else {
        panic!("Picker must expose OperatorCustomToggle");
    };
    assert_eq!(
        ui.on_click(toggle_rect.x + 2.0, toggle_rect.y + 2.0),
        UiAction::None
    );
    assert!(page_has_hit(&ui, WidgetId::OperatorCustom));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomHost));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomAdvanced));

    let Some(host_rect) = page_hit_rect(&ui, WidgetId::OperatorCustomHost) else {
        panic!("Picker must expose OperatorCustomHost");
    };
    assert_eq!(
        ui.on_click(host_rect.x + 2.0, host_rect.y + 2.0),
        UiAction::None
    );
    ui.on_text_input("http://edited.example");
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    assert_eq!(ui.state.connection.custom_host, "http://edited.example");

    // Pressing Back returns to Welcome without applying or mutating connection settings.
    let Some(back) = page_hit_rect(&ui, WidgetId::Step1Back) else {
        panic!("Picker opened from Welcome must expose Step1Back");
    };
    assert_eq!(ui.on_click(back.x + 2.0, back.y + 2.0), UiAction::None);
    assert!(ui.state.step1_shows_welcome());
    assert_eq!(ui.state.connection.operator, initial_operator);
    assert_eq!(ui.state.connection.custom_host, initial_host);
    assert_eq!(ui.state.current_connection_endpoints(), initial_ep);
    assert!(!ui.accepts_text_input());
    assert!(!ui.wants_ime());
}

#[test]
fn returning_users_with_history_or_restored_auth_skip_welcome() {
    // 1. Saved connection history skips Welcome directly to the connection picker.
    let mut with_history = welcome_ui(1280.0, 720.0);
    with_history.state.connection.connection_profiles = vec![ConnectionProfile {
        id: "auth:https://hub.example".into(),
        display_name: "hub".into(),
        auth_url: "https://hub.example".into(),
        world_url: "https://hub.example".into(),
        assets_url: "https://hub.example".into(),
        zenoh_connect: "tls/hub.example:7447".into(),
        last_used: 1,
        confirmed_operator_id: None,
        confirmed_handle_domain: None,
    }];
    with_history.rebuild();
    assert!(!with_history.state.step1_shows_welcome());
    assert!(!with_history.state.step1_can_return_to_welcome());
    assert!(page_has_hit(
        &with_history,
        WidgetId::OperatorRecentConnect0
    ));
    assert!(!page_has_hit(&with_history, WidgetId::WelcomeStart));
    assert!(!page_has_hit(&with_history, WidgetId::Step1Back));

    // 2. Restored authentication (MainHub) or selected operator (Step2Auth) never shows Welcome.
    for shell in [OnboardingShell::Step2Auth, OnboardingShell::MainHub] {
        let mut ui = welcome_ui(1280.0, 720.0);
        ui.state.connection.shell = shell;
        if shell == OnboardingShell::MainHub {
            ui.state.connection.home_logged_in_as = Some("alice".into());
        }
        ui.rebuild();
        assert!(!ui.state.step1_shows_welcome());
        assert!(!page_has_hit(&ui, WidgetId::WelcomeStart));
    }
}

#[test]
fn welcome_responsive_matrix_layout_warnings_exit_and_no_hidden_hits() {
    let mismatch = AffiliationState::OperatorMismatch {
        endpoint: "https://auth.example".into(),
        expected_operator_id: "op-old".into(),
        observed_operator_id: "op-new".into(),
        observed_display_name: "New".into(),
        observed_handle_domain: "new.example".into(),
    };

    // Required viewport matrix + breakpoint boundary (639 vs 640dp).
    let viewports: [(f32, f32, bool); 7] = [
        (480.0, 800.0, true),
        (639.0, 720.0, true),
        (640.0, 720.0, false),
        (960.0, 540.0, false),
        (1280.0, 720.0, false),
        (1920.0, 1080.0, false),
        (3440.0, 1440.0, false),
    ];

    for (w, h, expect_narrow) in viewports {
        let layout = super::dash::welcome_layout_rects(w, h);
        assert_eq!(layout.narrow, expect_narrow, "viewport {w}x{h}");
        assert!(
            rect_in_bounds(layout.card, w, h),
            "card out of bounds at {w}x{h}: {:?}",
            layout.card
        );
        assert!(
            rect_in_bounds(layout.garden, w, h),
            "garden out of bounds at {w}x{h}: {:?}",
            layout.garden
        );
        assert!(
            rect_in_bounds(layout.utility_bar, w, h),
            "utility_bar out of bounds at {w}x{h}: {:?}",
            layout.utility_bar
        );
        assert!(
            rects_disjoint(layout.card, layout.garden),
            "card and garden overlap at {w}x{h}"
        );
        assert!(
            rects_disjoint(layout.card, layout.utility_bar),
            "card and utility_bar overlap at {w}x{h}"
        );
        if expect_narrow {
            assert!(
                layout.garden.y + layout.garden.h <= layout.card.y + 0.5,
                "narrow {w}x{h}: garden must sit above card"
            );
        } else {
            assert!(
                layout.card.x + layout.card.w <= layout.garden.x + 0.5,
                "wide {w}x{h}: card must sit left of garden"
            );
            assert!(
                layout.card.w <= 440.5,
                "wide {w}x{h}: card width must stay bounded, got {}",
                layout.card.w
            );
        }

        let mut ui = welcome_ui(w, h);
        ui.state.connection.home_affiliation = mismatch.clone();
        ui.state.connection.custom_host_focus = true;
        ui.rebuild();

        // Hidden picker fields must never accept text or IME on Welcome.
        assert!(
            !ui.accepts_text_input(),
            "Welcome must reject text at {w}x{h}"
        );
        assert!(!ui.wants_ime(), "Welcome must keep IME off at {w}x{h}");

        // Hit == paint invariant on Welcome page.
        assert_overlay_hits_match_paint(&ui, &format!("welcome-{w}x{h}"));

        // Required reachable controls: primary CTA, other server, mismatch reset, Exit, locale.
        for id in [
            WidgetId::WelcomeStart,
            WidgetId::WelcomeOtherServer,
            WidgetId::OperatorMismatchReset,
        ] {
            let Some(rect) = page_hit_rect(&ui, id) else {
                panic!("viewport {w}x{h}: missing page hit {id:?}");
            };
            assert!(
                rect_in_bounds(rect, w, h),
                "viewport {w}x{h}: {id:?} out of bounds: {rect:?}"
            );
        }
        for id in [WidgetId::TabExit, WidgetId::Step1LocaleToggle] {
            let Some(rect) = chrome_hit_rect(&ui, id) else {
                panic!("viewport {w}x{h}: missing chrome hit {id:?}");
            };
            assert!(
                rect_in_bounds(rect, w, h),
                "viewport {w}x{h}: {id:?} out of bounds: {rect:?}"
            );
        }

        // No hidden pre-auth tabs / voice / settings / picker controls retain hit targets.
        for hidden_chrome in [
            WidgetId::TabHome,
            WidgetId::TabInventory,
            WidgetId::TabRoom,
            WidgetId::TabSettings,
            WidgetId::MicModeOpen,
            WidgetId::Volume,
            WidgetId::Hearing,
        ] {
            assert!(
                !chrome_has_hit(&ui, hidden_chrome),
                "viewport {w}x{h}: hidden chrome hit {hidden_chrome:?} must be absent"
            );
        }
        for hidden_page in [
            WidgetId::OperatorOfficial,
            WidgetId::OperatorCustom,
            WidgetId::OperatorCustomHost,
            WidgetId::OperatorCustomAdvanced,
            WidgetId::OperatorFederation,
            WidgetId::Step1Back,
        ] {
            assert!(
                !page_has_hit(&ui, hidden_page),
                "viewport {w}x{h}: hidden picker hit {hidden_page:?} must be absent"
            );
        }

        // No stepper, no OFFICIAL badge, no Coming soon, no FPS HUD on Welcome.
        for forbidden in ["1 Server", "2 Sign in", "3 Home", "OFFICIAL", "Coming soon"] {
            assert!(
                !page_label_contains(&ui, forbidden),
                "viewport {w}x{h}: forbidden Welcome copy {forbidden:?}"
            );
        }
        if let Some(hud) = ui.hud_overlay() {
            assert!(
                hud.paint.prims.is_empty(),
                "viewport {w}x{h}: Welcome must omit FPS / meter / clock HUD"
            );
        }

        // Exit control actually navigates to the Exit page.
        let Some(exit_rect) = chrome_hit_rect(&ui, WidgetId::TabExit) else {
            panic!("viewport {w}x{h}: missing TabExit");
        };
        assert_eq!(
            ui.on_click(exit_rect.x + 2.0, exit_rect.y + 2.0),
            UiAction::None
        );
        assert_eq!(ui.state.connection.shell, OnboardingShell::Dash);
        assert_eq!(ui.state.tab, DashTab::Exit);
    }
}

#[test]
fn welcome_reaches_all_legacy_connection_paths_for_retirement() {
    // Retirement condition for `step1-primary-picker`: from Welcome, user can reach preset,
    // direct connect (progressively disclosed), advanced 4 fields, exit, and warning display.
    // Unimplemented Federation stub is omitted from the primary picker path (s-977).
    let mut ui = welcome_ui(1280.0, 720.0);
    let Some(other) = page_hit_rect(&ui, WidgetId::WelcomeOtherServer) else {
        panic!("missing WelcomeOtherServer");
    };
    assert_eq!(ui.on_click(other.x + 2.0, other.y + 2.0), UiAction::None);

    // Preset + progressive Direct toggle reachable; Federation stub excluded.
    assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomToggle));
    assert!(!page_has_hit(&ui, WidgetId::OperatorFederation));
    let Some(toggle) = page_hit_rect(&ui, WidgetId::OperatorCustomToggle) else {
        panic!("missing OperatorCustomToggle");
    };
    assert_eq!(ui.on_click(toggle.x + 2.0, toggle.y + 2.0), UiAction::None);
    assert!(page_has_hit(&ui, WidgetId::OperatorCustom));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomHost));
    let Some(adv) = page_hit_rect(&ui, WidgetId::OperatorCustomAdvanced) else {
        panic!("missing OperatorCustomAdvanced");
    };
    assert_eq!(ui.on_click(adv.x + 2.0, adv.y + 2.0), UiAction::None);
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomAuth));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomWorld));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomAssets));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomRelay));
}

#[test]
fn step2_back_then_picker_edit_and_step1_back_restores_connection_settings() {
    // Regression: returning from Step2Auth via Step2Back opens the picker; editing and
    // pressing Step1Back must restore the connection snapshot instead of keeping edits.
    let mut ui = welcome_ui(1280.0, 720.0);
    let Some(start) = page_hit_rect(&ui, WidgetId::WelcomeStart) else {
        panic!("missing WelcomeStart");
    };
    assert_eq!(
        ui.on_click(start.x + 2.0, start.y + 2.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    let saved_operator = ui.state.connection.operator;
    let saved_host = ui.state.connection.custom_host.clone();
    let saved_ep = ui.state.current_connection_endpoints();

    let Some(step2_back) = page_hit_rect(&ui, WidgetId::Step2Back) else {
        panic!("missing Step2Back");
    };
    assert_eq!(
        ui.on_click(step2_back.x + 2.0, step2_back.y + 2.0),
        UiAction::None
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(ui.state.step1_can_return_to_welcome());

    let Some(toggle) = page_hit_rect(&ui, WidgetId::OperatorCustomToggle) else {
        panic!("missing OperatorCustomToggle");
    };
    assert_eq!(ui.on_click(toggle.x + 2.0, toggle.y + 2.0), UiAction::None);
    let Some(host_rect) = page_hit_rect(&ui, WidgetId::OperatorCustomHost) else {
        panic!("missing OperatorCustomHost");
    };
    assert_eq!(
        ui.on_click(host_rect.x + 2.0, host_rect.y + 2.0),
        UiAction::None
    );
    ui.on_text_input("http://unsaved.example");
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);

    let Some(back) = page_hit_rect(&ui, WidgetId::Step1Back) else {
        panic!("missing Step1Back");
    };
    assert_eq!(ui.on_click(back.x + 2.0, back.y + 2.0), UiAction::None);
    assert!(ui.state.step1_shows_welcome());
    assert_eq!(ui.state.connection.operator, saved_operator);
    assert_eq!(ui.state.connection.custom_host, saved_host);
    assert_eq!(ui.state.current_connection_endpoints(), saved_ep);
}

#[test]
fn welcome_layout_stays_in_bounds_on_tiny_viewports() {
    for (w, h) in [(10.0, 10.0), (100.0, 100.0), (320.0, 140.0)] {
        let layout = super::dash::welcome_layout_rects(w, h);
        for r in [layout.utility_bar, layout.card, layout.garden] {
            assert!(r.x >= -0.5 && r.y >= -0.5, "{w}x{h}: negative origin {r:?}");
            assert!(
                r.x + r.w <= w + 0.5 && r.y + r.h <= h + 0.5,
                "{w}x{h}: out of bounds {r:?}"
            );
        }
    }
}
