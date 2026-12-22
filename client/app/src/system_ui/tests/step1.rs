//! Step1 connection picker, Direct connect, cleartext confirmation.

use super::*;

#[test]
fn step1_enter_grants_ime_via_accepts_text_input() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.home_focus = Some(HomeField::Identifier);
    let _ = ui.on_home_enter();
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Identifier));
    assert!(
        ui.wants_ime(),
        "Enter→Step2 must enable IME without a click"
    );
}

#[test]
fn step1_shows_connection_list_without_next() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomToggle));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustom));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustomHost));
    assert!(!page_has_hit(&ui, WidgetId::OperatorFederation));
    assert!(!page_has_hit(&ui, WidgetId::Step1Next));
    assert!(page_has_hit(&ui, WidgetId::Step1Back));
    // x0139: bottom bar visible; Home/Inventory/Room locked (no hit); Exit interactive.
    // Settings gear stays on the top bar but is also locked (no hit) in Step1.
    assert!(!chrome_has_hit(&ui, WidgetId::TabHome));
    assert!(!chrome_has_hit(&ui, WidgetId::TabInventory));
    assert!(!chrome_has_hit(&ui, WidgetId::TabRoom));
    assert!(!chrome_has_hit(&ui, WidgetId::TabSettings));
    assert!(chrome_has_hit(&ui, WidgetId::TabExit));
    let overlay = ui.page_overlay().expect("step1 overlay");
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str().contains("FRICK public"))
    }));
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str().contains("frick-eldy.com"))
    }));
    assert!(overlay.meta.iter().any(|m| {
        m.label.as_ref().is_some_and(|l| {
            l.text
                .as_str()
                .contains("You can change this later in Settings.")
        })
    }));
    assert!(!overlay.meta.iter().any(|m| {
        m.label.as_ref().is_some_and(|l| {
            let t = l.text.as_str();
            t.contains("OFFICIAL SERVER")
                || t.contains("SELECT SERVER OPERATOR")
                || t.contains("Create a new connection")
        })
    }));
    // Closed Direct no longer shows a ·-joined endpoint preview; Advanced holds
    // the endpoint fields. Host field still shows the default address alone.
    assert!(
        !overlay.meta.iter().any(|m| {
            m.label.as_ref().is_some_and(|l| {
                let t = l.text.as_str();
                t.matches(" · ").count() >= 3 && t.contains("127.0.0.1")
            })
        }),
        "closed Direct must not show ·-joined endpoint preview"
    );
    assert!(
        !overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().starts_with("auth http"))
        }),
        "legacy auth http:// preview must not remain"
    );
    // x0130: default Step1 (Official selected, Advanced closed, no Recent).
    // x0135: outer floating shell_payload wraps the content.
    let card = crate::spatial_lens::glass::card_payload();
    let control = crate::spatial_lens::glass::control_payload();
    let card_selected = crate::spatial_lens::glass::card_selected_payload();
    let shell = crate::spatial_lens::glass::shell_payload(false);
    let select_border = crate::spatial_lens::glass::select_ring_border_packed();
    let shell_border = crate::spatial_lens::glass::SHELL_BORDER.packed();
    let shell_n = overlay
        .meta
        .iter()
        .filter(|m| m.rounded_payload == Some(shell) && m.border_rgba == Some(shell_border))
        .count();
    let card_idle_n = overlay
        .meta
        .iter()
        .filter(|m| m.rounded_payload == Some(card))
        .count();
    let card_sel_n = overlay
        .meta
        .iter()
        .filter(|m| {
            m.rounded_payload == Some(card_selected) && m.border_rgba == Some(select_border)
        })
        .count();
    let control_n = overlay
        .meta
        .iter()
        .filter(|m| m.rounded_payload == Some(control))
        .count();
    assert_eq!(shell_n, 1, "Step1 outer floating shell (x0135)");
    assert_eq!(
        card_idle_n, 1,
        "Collapsed Direct panel uses idle card_payload"
    );
    assert_eq!(
        card_sel_n, 1,
        "FRICK public row uses thicker cyan-border card"
    );
    assert_eq!(
        control_n, 4,
        "locale mock + Back + FRICK Connect + Direct toggle = 4 controls (no Federation strip)"
    );
    assert!(overlay
        .meta
        .iter()
        .any(|m| m.rounded_payload == Some(card) && m.border_rgba == Some(shell_border)));
    assert!(
        overlay.meta.iter().any(|m| m.icon == Some("server")),
        "FRICK public row should show server icon"
    );
    // Development address `127.0.0.1` must not appear while Direct connect is collapsed (s-977).
    assert!(
        !page_label_contains(&ui, crate::prefs::operator::CUSTOM_DEFAULT_HOST),
        "collapsed Direct connect must not show dev default host"
    );
    // x0137: brand mark + stepper labels.
    assert!(
        overlay.meta.iter().any(|m| m.brand_mark),
        "Step1 header should show Alchemy brand mark"
    );
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str() == "Alchemy")
    }));
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str() == "1 Server")
    }));
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str() == "2 Sign in")
    }));
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str() == "3 Home")
    }));
    // x0138: gray locale mock + wider shell + larger mark.
    assert!(page_has_hit(&ui, WidgetId::Step1LocaleToggle));
    assert!(overlay
        .meta
        .iter()
        .any(|m| { m.label.as_ref().is_some_and(|l| l.text.as_str() == "EN") }));
    let mark_ok = overlay
        .meta
        .iter()
        .zip(overlay.paint.prims.iter())
        .any(|(m, p)| m.brand_mark && p.rect[2] >= 36.0 && p.rect[3] >= 36.0);
    assert!(mark_ok, "brand mark should be larger than x0137 (28dp)");
    let shell_w = overlay
        .meta
        .iter()
        .zip(overlay.paint.prims.iter())
        .find(|(m, _)| m.rounded_payload == Some(shell) && m.border_rgba == Some(shell_border))
        .map(|(_, p)| p.rect[2])
        .expect("shell rect");
    assert!(
        shell_w >= 700.0,
        "Step1 shell should be wider (x0138), got {shell_w}"
    );
    // Locale is far-right; stepper is centered (not locale-then-steps).
    let locale_hit = page_hit_rect(&ui, WidgetId::Step1LocaleToggle).expect("locale");
    let step3_x = overlay
        .meta
        .iter()
        .zip(overlay.paint.prims.iter())
        .find(|(m, _)| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "3 Home")
        })
        .map(|(_, p)| p.rect[0])
        .expect("3 Home label");
    assert!(
        locale_hit.x > step3_x + 40.0,
        "locale mock must sit to the right of the stepper (mock: far-right)"
    );
    let shell_xy = overlay
        .meta
        .iter()
        .zip(overlay.paint.prims.iter())
        .find(|(m, _)| m.rounded_payload == Some(shell) && m.border_rgba == Some(shell_border))
        .map(|(_, p)| (p.rect[0], p.rect[2]))
        .expect("shell xy");
    let shell_right = shell_xy.0 + shell_xy.1;
    assert!(
        locale_hit.x + locale_hit.w >= shell_right - 40.0,
        "locale mock should hug the shell's right edge"
    );
    // x0135: chrome wash is translucent dim (α≈0.42), not opaque SHELL_FILL.
    let chrome = ui.chrome_overlay().expect("chrome");
    let shell_fill_a = crate::spatial_lens::glass::SHELL_FILL.rgba[3];
    let dim = chrome.paint.prims.iter().find(|p| {
        let [_, _, rw, rh] = p.rect;
        (rw - ui.state.canvas_w).abs() < 0.5 && (rh - ui.state.canvas_h).abs() < 0.5
    });
    let dim = dim.expect("Step1 chrome full-canvas wash");
    assert!(
        (dim.color.rgba[3] - 0.42).abs() < 1e-3,
        "Step1 chrome wash α must be ~0.42, got {}",
        dim.color.rgba[3]
    );
    assert!(
        dim.color.rgba[3] + 1e-3 < shell_fill_a,
        "Step1 chrome wash must be more translucent than SHELL_FILL"
    );
}

#[test]
fn step1_frick_public_connect_goes_to_step2() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorOfficial).expect("frick public connect");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(
        ui.state.connection.operator,
        crate::prefs::operator::OperatorKind::Official
    );
    assert!(ui
        .page_overlay()
        .expect("step2 home overlay")
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeSubmit));
}

#[test]
fn step1_direct_connect_goes_to_step2_as_custom() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.custom_direct_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.connection.custom_host = "192.168.1.10".into();
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    assert!(!ui.state.connection.custom_endpoints_manual);
    let ep = crate::prefs::operator::endpoints_for(
        ui.state.connection.operator,
        &ui.state.connection.custom_host,
        ui.state.connection.custom_endpoints_manual,
        &ui.state.custom_endpoints(),
    );
    assert_eq!(
        ep,
        crate::prefs::operator::expand_custom("192.168.1.10"),
        "Direct connect must keep expand_custom host expansion"
    );
}

fn step1_direct_connect_ui(host: &str) -> (SystemUi, f32, f32) {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.custom_direct_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.connection.custom_host = host.into();
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
    (ui, rect.x + 1.0, rect.y + 1.0)
}

#[test]
fn step1_direct_connect_bare_remote_host_is_https_without_confirmation() {
    let (mut ui, x, y) = step1_direct_connect_ui("example.com");
    let action = ui.on_click(x, y);
    assert_eq!(action, UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    let ep = ui.state.current_connection_endpoints();
    assert_eq!(ep.auth_url, "https://example.com");
    assert!(ui.state.connection.cleartext_remote_pending.is_none());
}

#[test]
fn step1_direct_connect_explicit_remote_http_needs_second_press() {
    let (mut ui, x, y) = step1_direct_connect_ui("http://example.com");
    let first = ui.on_click(x, y);
    assert_eq!(
        first,
        UiAction::None,
        "remote http must not connect at once"
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(ui.state.connection.cleartext_remote_pending.is_some());
    assert!(ui.state.cleartext_remote_warning().is_some());
    ui.rebuild();
    // Step1 does not draw `home_status`: the warning must be painted on the page itself.
    assert!(
        page_label_contains(&ui, "Press again to confirm"),
        "blocked Connect must show a visible warning on Step1"
    );
    let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
    let second = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(second, UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.cleartext_remote_pending.is_none());
}

#[test]
fn step1_enter_key_on_remote_http_needs_second_press() {
    let (mut ui, _, _) = step1_direct_connect_ui("http://example.com");
    ui.state.connection.operator = OperatorKind::Custom;
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert_eq!(ui.on_home_enter(), UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
}

#[test]
fn step1_recent_profile_with_remote_http_needs_second_press() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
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
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0).expect("recent connect");
    assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0).expect("recent connect");
    assert_eq!(
        ui.on_click(rect.x + 1.0, rect.y + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
}

#[test]
fn cleartext_confirmation_does_not_survive_leaving_and_returning() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "http://lab.example".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(ui.state.block_unconfirmed_cleartext_remote());
    ui.state.tab = DashTab::Home;
    ui.rebuild();
    assert!(ui.state.connection.cleartext_remote_pending.is_none());
    ui.state.tab = DashTab::Settings;
    ui.rebuild();
    assert!(
        ui.state.cleartext_remote_warning().is_none(),
        "returning must not revive an old confirmation"
    );
    assert!(ui.state.block_unconfirmed_cleartext_remote());
}

#[test]
fn cleartext_confirmation_is_discarded_by_edit_and_other_screen_starts_over() {
    let mut state = DashState {
        connection: ConnectionEdit {
            operator: OperatorKind::Custom,
            custom_host: "http://example.com".into(),
            ..Default::default()
        },
        ..DashState::default()
    };
    state.refresh_custom_endpoints_from_host();
    assert!(state.block_unconfirmed_cleartext_remote());
    assert!(state.cleartext_remote_warning().is_some());
    // Edit then revert: the earlier warning must not count as a confirmation.
    state.connection.custom_host_focus = true;
    state.connection.field_select_all = false;
    state.connection.shell = OnboardingShell::Step1Operator;
    state.connection.step1_picker_open = true;
    state.connection.custom_direct_open = true;
    state.append_home_text("x");
    state.home_backspace();
    assert!(state.connection.cleartext_remote_pending.is_none());
    assert!(
        state.block_unconfirmed_cleartext_remote(),
        "re-warns after edit"
    );
    // Different screen: not shown there and a press there starts over.
    state.connection.shell = OnboardingShell::Dash;
    state.tab = DashTab::Settings;
    assert!(state.cleartext_remote_warning().is_none());
    assert!(state.block_unconfirmed_cleartext_remote());
    assert!(!state.block_unconfirmed_cleartext_remote());
}

#[test]
fn step1_direct_connect_editing_host_invalidates_cleartext_confirmation() {
    let (mut ui, x, y) = step1_direct_connect_ui("http://example.com");
    assert_eq!(ui.on_click(x, y), UiAction::None);
    // Different remote host: the earlier confirmation must not carry over.
    ui.state.connection.custom_host = "http://other.example".into();
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
    assert_eq!(
        ui.on_click(rect.x + 1.0, rect.y + 1.0),
        UiAction::None,
        "changed endpoints need their own confirmation"
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
}

#[test]
fn step1_direct_connect_lan_http_needs_no_confirmation() {
    let (mut ui, x, y) = step1_direct_connect_ui("http://192.168.1.10");
    assert_eq!(ui.on_click(x, y), UiAction::ApplyOperatorEndpoints);
    assert!(ui.state.connection.cleartext_remote_pending.is_none());
}

#[test]
fn step1_advanced_toggle_shows_endpoint_fields() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let Some(toggle) = page_hit_rect(&ui, WidgetId::OperatorCustomToggle) else {
        panic!("direct toggle");
    };
    assert_eq!(ui.on_click(toggle.x + 1.0, toggle.y + 1.0), UiAction::None);
    assert!(ui.state.connection.custom_direct_open);
    let rect = page_hit_rect(&ui, WidgetId::OperatorCustomAdvanced).expect("advanced toggle");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::None);
    assert!(ui.state.connection.custom_advanced_open);
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    ui.rebuild();
    assert!(page_hit_rect(&ui, WidgetId::OperatorCustomAuth).is_some());
    assert!(page_hit_rect(&ui, WidgetId::OperatorCustomWorld).is_some());
    assert!(page_hit_rect(&ui, WidgetId::OperatorCustomAssets).is_some());
    assert!(page_hit_rect(&ui, WidgetId::OperatorCustomRelay).is_some());
}

#[test]
fn step1_advanced_relay_override_enters_manual_mode() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.custom_direct_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.connection.custom_host = "https://example.com".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.connection.custom_advanced_open = true;
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorCustomRelay).expect("relay field");
    assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
    assert_eq!(
        ui.state.connection.custom_endpoint_focus,
        Some(CustomEndpointField::Relay)
    );
    ui.on_text_input("tls/relay.other.example:7447");
    assert!(ui.state.connection.custom_endpoints_manual);
    assert_eq!(
        ui.state.connection.custom_zenoh_connect,
        "tls/relay.other.example:7447"
    );
    assert_eq!(ui.state.connection.custom_auth_url, "https://example.com");
    let ep = crate::prefs::operator::endpoints_for(
        OperatorKind::Custom,
        &ui.state.connection.custom_host,
        ui.state.connection.custom_endpoints_manual,
        &ui.state.custom_endpoints(),
    );
    assert_eq!(ep.zenoh_connect, "tls/relay.other.example:7447");
    assert_eq!(ep.auth_url, "https://example.com");
    assert_eq!(ep.world_url, "https://example.com");
    assert_eq!(ep.assets_url, "https://example.com");
}

#[test]
fn step1_easy_host_edit_exits_manual_mode() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.custom_direct_open = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://example.com".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.connection.custom_endpoints_manual = true;
    ui.state.connection.custom_zenoh_connect = "tls/relay.other.example:7447".into();
    ui.state.focus_custom_host();
    ui.on_text_input("https://other.example");
    assert!(!ui.state.connection.custom_endpoints_manual);
    assert_eq!(
        ui.state.custom_endpoints(),
        crate::prefs::operator::expand_custom("https://other.example")
    );
}

#[test]
fn step1_frick_public_connect_clears_manual_flag() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.connection.custom_host = "https://example.com".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.connection.custom_endpoints_manual = true;
    ui.state.connection.custom_advanced_open = true;
    ui.state.connection.custom_zenoh_connect = "tls/relay.other.example:7447".into();
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::OperatorOfficial).expect("frick public connect");
    assert_eq!(
        ui.on_click(rect.x + 1.0, rect.y + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert!(!ui.state.connection.custom_endpoints_manual);
    assert!(!ui.state.connection.custom_advanced_open);
    assert_eq!(ui.state.connection.operator, OperatorKind::Official);
    assert_eq!(
        ui.state.custom_endpoints(),
        crate::prefs::operator::expand_custom("https://example.com"),
        "Step2Back-visible Advanced draft must match expand_custom after Official"
    );
}

#[test]
fn step1_recent_connect_restores_endpoints() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    let mut ep = crate::prefs::operator::expand_custom("https://hub.example");
    ep.zenoh_connect = "tls/relay.hub.example:7447".into();
    ui.state.connection.connection_profiles = vec![crate::prefs::operator::ConnectionProfile {
        id: crate::prefs::operator::profile_id_for_auth_url(&ep.auth_url),
        display_name: "hub".into(),
        auth_url: ep.auth_url.clone(),
        world_url: ep.world_url.clone(),
        assets_url: ep.assets_url.clone(),
        zenoh_connect: ep.zenoh_connect.clone(),
        last_used: 1,
        confirmed_operator_id: None,
        confirmed_handle_domain: None,
    }];
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::OperatorRecentConnect0));
    assert!(page_has_hit(&ui, WidgetId::OperatorRecentDelete0));
    let rect = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0).expect("recent connect");
    assert_eq!(
        ui.on_click(rect.x + 1.0, rect.y + 1.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.operator, OperatorKind::Custom);
    assert!(ui.state.connection.custom_endpoints_manual);
    assert_eq!(ui.state.custom_endpoints(), ep);
    assert_eq!(ui.state.connection.custom_host, ep.auth_url);
}

#[test]
fn step1_recent_delete_removes_row() {
    let _g = crate::prefs::operator::prefs_env_lock_for_tests();
    let dir = std::env::temp_dir().join(format!("alchemy-x0128-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let prev_appdata = std::env::var_os("APPDATA");
    let prev_home = std::env::var_os("HOME");
    std::env::set_var("APPDATA", &dir);
    std::env::set_var("HOME", &dir);

    let ep = crate::prefs::operator::expand_custom("https://drop.example");
    crate::prefs::operator::update_prefs(|prefs| {
        prefs.upsert_recent_profile("drop".into(), &ep);
    });

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.reload_connection_profiles();
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::OperatorRecentConnect0));
    let rect = page_hit_rect(&ui, WidgetId::OperatorRecentDelete0).expect("recent delete");
    assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
    assert!(ui.state.connection.connection_profiles.is_empty());
    assert!(!page_has_hit(&ui, WidgetId::OperatorRecentConnect0));
    // FRICK public preset remains.
    assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));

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
fn step1_empty_commit_does_not_exit_manual_mode() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://example.com".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.state.connection.custom_endpoints_manual = true;
    ui.state.connection.custom_zenoh_connect = "tls/relay.other.example:7447".into();
    ui.state.focus_custom_host();
    ui.on_text_input("");
    assert!(ui.state.connection.custom_endpoints_manual);
    assert_eq!(
        ui.state.connection.custom_zenoh_connect,
        "tls/relay.other.example:7447"
    );
}

#[test]
fn step1_picker_omits_federation_stub_while_stub_back_remains_safe() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    // s-977: unimplemented Federation stub is removed from the primary Step1 picker path.
    assert!(!page_has_hit(&ui, WidgetId::OperatorFederation));
    assert!(!page_label_contains(&ui, "Browse federation"));

    // Legacy stub shell itself remains reachable only if entered explicitly and returns safely.
    ui.state.connection.shell = OnboardingShell::Step1FederationStub;
    ui.state.connection.operator = OperatorKind::Federation;
    ui.rebuild();
    let Some(back) = page_hit_rect(&ui, WidgetId::FederationStubBack) else {
        panic!("federation stub back");
    };
    assert_eq!(ui.on_click(back.x + 1.0, back.y + 1.0), UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert_eq!(ui.state.connection.operator, OperatorKind::Official);
}

#[test]
fn step1_locale_toggle_mock_flips_label_only() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(!ui.state.connection.step1_locale_ja);
    let rect = page_hit_rect(&ui, WidgetId::Step1LocaleToggle).expect("locale toggle");
    assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
    assert!(ui.state.connection.step1_locale_ja);
    let overlay = ui.page_overlay().expect("step1 overlay");
    assert!(overlay
        .meta
        .iter()
        .any(|m| { m.label.as_ref().is_some_and(|l| l.text.as_str() == "JA") }));
    // Mock does not translate Step1 copy.
    assert!(overlay.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str() == "Choose where to connect")
    }));
}

#[test]
fn step1_and_step2_bottom_bar_locks_nav_tabs_keeps_exit() {
    for shell in [
        OnboardingShell::Step1Operator,
        OnboardingShell::Step1FederationStub,
        OnboardingShell::Step2Auth,
    ] {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.connection.shell = shell;
        ui.state.connection.step1_picker_open = shell == OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(
            ui.state.connection.shell.shows_bottom_tabs(),
            "{shell:?} must show bottom tabs"
        );
        assert!(
            ui.state.connection.shell.locks_nav_tabs(),
            "{shell:?} must lock nav tabs (only Exit stays interactive)"
        );
        assert!(!chrome_has_hit(&ui, WidgetId::TabHome));
        assert!(!chrome_has_hit(&ui, WidgetId::TabInventory));
        assert!(!chrome_has_hit(&ui, WidgetId::TabRoom));
        assert!(!chrome_has_hit(&ui, WidgetId::TabSettings));
        assert!(chrome_has_hit(&ui, WidgetId::TabExit));
        // Locked bottom strip keeps shared labels; Settings is top gear (icon-only, no label).
        let chrome = ui.chrome_overlay().expect("chrome");
        for label in ["Home", "Inventory", "Room", "Exit"] {
            assert!(
                chrome
                    .meta
                    .iter()
                    .any(|m| m.label.as_ref().is_some_and(|l| l.text.as_str() == label)),
                "{shell:?}: missing locked tab label {label}"
            );
        }
        assert!(
            !chrome.meta.iter().any(|m| m
                .label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "Settings")),
            "{shell:?}: Settings must not keep a bottom-tab label"
        );
        for icon in ["home", "inventory_2", "public", "settings", "power"] {
            assert!(
                chrome.meta.iter().any(|m| m.icon == Some(icon)),
                "{shell:?}: missing chrome icon {icon}"
            );
        }
        let muted = crate::spatial_lens::glass::MUTED;
        let settings_tint = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, _)| m.icon == Some("settings"))
            .map(|(_, p)| p.color)
            .expect("settings gear paint");
        assert!(
            (settings_tint.rgba[0] - muted.rgba[0]).abs() < 1e-3
                && (settings_tint.rgba[1] - muted.rgba[1]).abs() < 1e-3
                && (settings_tint.rgba[2] - muted.rgba[2]).abs() < 1e-3
                && (settings_tint.rgba[3] - muted.rgba[3]).abs() < 1e-3,
            "{shell:?}: locked Settings gear must use MUTED tint"
        );
        for absent in ["Worlds", "Streaming", "My Shop", "Market"] {
            assert!(
                !chrome
                    .meta
                    .iter()
                    .any(|m| m.label.as_ref().is_some_and(|l| l.text.as_str() == absent)),
                "{shell:?}: unexpected locked tab label {absent}"
            );
        }
        let home = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "Home"))
            .map(|(_, p)| {
                let [x, y, w, h] = p.rect;
                Rect::new(x, y, w, h)
            })
            .expect("home label");
        let inventory = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, _)| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str() == "Inventory")
            })
            .map(|(_, p)| {
                let [x, y, w, h] = p.rect;
                Rect::new(x, y, w, h)
            })
            .expect("inventory label");
        let expected_y = ui.state.canvas_h - super::dash::CHROME_EDGE - super::dash::BOTTOM_H
            + (super::dash::BOTTOM_H - 18.0) * 0.5;
        assert!(
            (home.y - expected_y).abs() < 0.5,
            "{shell:?}: Home label should stay vertically centered"
        );
        assert!(
            (inventory.y - expected_y).abs() < 0.5,
            "{shell:?}: Inventory label should stay vertically centered"
        );
        let exit_before = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
        // 4 bottom tabs (Home/Inventory/Room/Exit); Settings is top-right gear.
        let expected_exit_x = super::dash::CHROME_EDGE
            + ((ui.state.canvas_w - 2.0 * super::dash::CHROME_EDGE) - (100.0 * 4.0 + 10.0 * 3.0))
                * 0.5
            + (100.0 + 10.0) * 3.0;
        assert!(
            (exit_before.x - expected_exit_x).abs() < 0.5,
            "{shell:?}: Exit must stay aligned to the shared 4-tab strip"
        );
        assert_eq!(
            ui.on_click(exit_before.x + 1.0, exit_before.y + 1.0),
            UiAction::None
        );
        assert_eq!(ui.state.connection.shell, OnboardingShell::Dash);
        assert_eq!(ui.state.tab, DashTab::Exit);
    }
}

#[test]
fn step1_custom_host_focus_accepts_text_input() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.custom_direct_open = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host_focus = true;
    ui.state.connection.home_focus = None;
    ui.state.connection.custom_host.clear();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(
        ui.accepts_text_input(),
        "custom_host_focus alone must enable text/IME"
    );
    assert_eq!(ui.wants_ime(), ui.accepts_text_input());
    ui.on_text_input("localhost:4000");
    assert_eq!(ui.state.connection.custom_host, "localhost:4000");
    ui.on_ime_commit(":1");
    assert_eq!(ui.state.connection.custom_host, "localhost:4000:1");
}

#[test]
fn step1_stale_home_focus_does_not_accept_or_pollute_identifier() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host_focus = false;
    ui.state.connection.home_focus = Some(HomeField::Identifier);
    ui.state.connection.home_identifier.clear();
    assert!(
        !ui.accepts_text_input(),
        "Step1 must not accept text via stale home_focus (#362)"
    );
    ui.on_text_input("should-not-leak");
    assert!(
        ui.state.connection.home_identifier.is_empty(),
        "CUSTOM URL typing must not land in Username/Identifier on Step1"
    );
}

#[test]
fn step1_advanced_auth_select_all_replaces_existing_url() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.custom_direct_open = true;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_advanced_open = true;
    ui.state.connection.custom_auth_url = "http://localhost:4002".into();
    ui.state.focus_custom_endpoint(CustomEndpointField::Auth);
    // Simulate re-clicking Auth field (select-all cleared), then pressing Ctrl+A (#362).
    ui.state.focus_custom_endpoint(CustomEndpointField::Auth);
    assert!(!ui.state.connection.field_select_all);

    ui.on_select_all();
    assert!(
        ui.state.connection.field_select_all,
        "Ctrl+A on Step1 Advanced Auth must arm select-all (#362)"
    );
    ui.on_text_input("http://127.0.0.1:4102");
    assert_eq!(ui.state.connection.custom_auth_url, "http://127.0.0.1:4102");
    assert!(!ui.state.connection.field_select_all);
}
