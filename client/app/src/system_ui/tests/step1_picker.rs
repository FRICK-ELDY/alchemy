//! Responsive Step1 connection picker tests (s-977):
//! progressive disclosure, scrolling across many recent profiles, long hostnames,
//! Delete/Connect mis-trigger prevention, mismatch reset, cleartext confirmation, and IME.

use super::*;
use crate::api::auth::AffiliationState;
use crate::prefs::operator::{ConnectionProfile, OperatorKind, CUSTOM_DEFAULT_HOST};

fn make_profile(index: usize, long_host: bool) -> ConnectionProfile {
    let host = if long_host {
        format!(
            "https://very-long-community-subdomain-number-{index:02}.operator-cluster.example.com:8443"
        )
    } else {
        format!("https://hub-{index:02}.example.com")
    };
    let name = if long_host {
        format!("Community Hub #{index:02} — Very Long Operator Name For Overflow Check")
    } else {
        format!("Hub {index:02}")
    };
    ConnectionProfile {
        id: format!("auth:{host}"),
        display_name: name,
        auth_url: host.clone(),
        world_url: host.clone(),
        assets_url: host.clone(),
        zenoh_connect: format!("tls/relay-{index:02}.example.com:7447"),
        last_used: (1000 - index) as u64,
        confirmed_operator_id: None,
        confirmed_handle_domain: None,
    }
}

fn picker_ui(w: f32, h: f32, profiles: Vec<ConnectionProfile>) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.connection.connection_profiles = profiles;
    ui.state.canvas_w = w;
    ui.state.canvas_h = h;
    ui.rebuild();
    ui
}

fn rects_disjoint_with_gap(a: Rect, b: Rect, min_gap: f32) -> bool {
    a.x + a.w + min_gap <= b.x + 0.5
        || b.x + b.w + min_gap <= a.x + 0.5
        || a.y + a.h + min_gap <= b.y + 0.5
        || b.y + b.h + min_gap <= a.y + 0.5
}

fn rect_in_bounds(r: Rect, w: f32, h: f32) -> bool {
    r.w > 1.0
        && r.h > 1.0
        && r.x >= -0.5
        && r.y >= -0.5
        && r.x + r.w <= w + 0.5
        && r.y + r.h <= h + 0.5
}

#[test]
fn progressive_disclosure_hides_dev_host_and_blocks_hidden_ime_and_enter() {
    let mut ui = picker_ui(960.0, 540.0, Vec::new());

    // Collapsed by default: 127.0.0.1 is not shown and Direct/Advanced hits are absent.
    assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomToggle));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustom));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustomHost));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustomAdvanced));
    assert!(!page_has_hit(&ui, WidgetId::OperatorFederation));
    assert!(!page_label_contains(&ui, CUSTOM_DEFAULT_HOST));

    // Even if focus or operator state was stale, collapsed Direct must reject text/IME/Enter.
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host_focus = true;
    assert!(!ui.accepts_text_input());
    assert!(!ui.wants_ime());
    assert!(ui.focused_ime_rect().is_none());
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);

    // Stage 2: expand Direct connect.
    let Some(toggle) = page_hit_rect(&ui, WidgetId::OperatorCustomToggle) else {
        panic!("missing OperatorCustomToggle");
    };
    assert_eq!(ui.on_click(toggle.x + 2.0, toggle.y + 2.0), UiAction::None);
    assert!(ui.state.connection.custom_direct_open);
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomHost));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustom));
    assert!(page_has_hit(&ui, WidgetId::OperatorCustomAdvanced));
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustomAuth));

    // Stage 3: expand Advanced 4 endpoint fields.
    let Some(adv) = page_hit_rect(&ui, WidgetId::OperatorCustomAdvanced) else {
        panic!("missing OperatorCustomAdvanced");
    };
    assert_eq!(ui.on_click(adv.x + 2.0, adv.y + 2.0), UiAction::None);
    assert!(ui.state.connection.custom_advanced_open);
    for id in [
        WidgetId::OperatorCustomAuth,
        WidgetId::OperatorCustomWorld,
        WidgetId::OperatorCustomAssets,
        WidgetId::OperatorCustomRelay,
    ] {
        assert!(page_has_hit(&ui, id), "missing {id:?}");
    }

    // Collapsing Direct connect hides Advanced and clears text focus again.
    let Some(toggle_close) = page_hit_rect(&ui, WidgetId::OperatorCustomToggle) else {
        panic!("missing OperatorCustomToggle when open");
    };
    assert_eq!(
        ui.on_click(toggle_close.x + 2.0, toggle_close.y + 2.0),
        UiAction::None
    );
    assert!(!ui.state.connection.custom_direct_open);
    assert!(!ui.state.connection.custom_advanced_open);
    assert!(!ui.accepts_text_input());
    assert!(!page_has_hit(&ui, WidgetId::OperatorCustomHost));
}

#[test]
fn recent_profiles_scroll_without_truncation_via_wheel_and_scrollbar_drag() {
    let profiles: Vec<ConnectionProfile> = (0..12).map(|i| make_profile(i, true)).collect();
    let mut ui = picker_ui(480.0, 800.0, profiles.clone());

    assert!(
        ui.state.step1_max_scroll() > 0.0,
        "12 recent profiles must overflow on 480x800 and enable scrolling"
    );
    assert!(page_has_hit(&ui, WidgetId::Step1ScrollTrack));
    assert!(page_has_hit(&ui, WidgetId::Step1ScrollThumb));
    assert_overlay_hits_match_paint(&ui, "picker-480x800-top");

    // Scroll down via wheel to reach the last profile (index 11) and Direct connect toggle.
    let vp = ui.state.step1_scroll_viewport_rect();
    for _ in 0..30 {
        ui.on_scroll(vp.x + 20.0, vp.y + 20.0, 80.0);
    }
    assert!(
        (ui.state.step1_scroll - ui.state.step1_max_scroll()).abs() < 1.0,
        "wheel scroll should reach the bottom"
    );
    assert_overlay_hits_match_paint(&ui, "picker-480x800-bottom");

    // The windowed slots must map the tail profile (index 11) so clicking connects to it.
    let base = ui.state.step1_recent_slot_base();
    assert_eq!(base, 4, "12 profiles with 8 slots -> tail base is 4");
    let Some(last_connect) = page_hit_rect(&ui, WidgetId::OperatorRecentConnect7) else {
        panic!("last recent profile Connect button must be reachable after scrolling");
    };
    assert!(rect_in_bounds(last_connect, 480.0, 800.0));
    assert_eq!(
        ui.on_click(last_connect.x + 2.0, last_connect.y + 2.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.custom_auth_url, profiles[11].auth_url);

    // Scrollbar drag from top to bottom on a 32-profile store cap list.
    const PROFILE_CAP: usize = 32;
    let cap_profiles: Vec<ConnectionProfile> =
        (0..PROFILE_CAP).map(|i| make_profile(i, false)).collect();
    let mut drag_ui = picker_ui(960.0, 540.0, cap_profiles.clone());
    let Some(thumb) = page_hit_rect(&drag_ui, WidgetId::Step1ScrollThumb) else {
        panic!("missing Step1ScrollThumb");
    };
    let Some(track) = page_hit_rect(&drag_ui, WidgetId::Step1ScrollTrack) else {
        panic!("missing Step1ScrollTrack");
    };
    drag_ui.on_pointer(thumb.x + 2.0, thumb.y + 2.0, true);
    drag_ui.on_pointer(track.x + 2.0, track.y + track.h, true);
    drag_ui.on_pointer(track.x + 2.0, track.y + track.h, false);
    assert!(
        (drag_ui.state.step1_scroll - drag_ui.state.step1_max_scroll()).abs() < 1.0,
        "scrollbar drag should reach max scroll for 32 profiles"
    );
    assert_eq!(drag_ui.state.step1_recent_slot_base(), PROFILE_CAP - 8);
    assert!(page_has_hit(&drag_ui, WidgetId::OperatorRecentConnect7));
    assert!(page_has_hit(&drag_ui, WidgetId::OperatorCustomToggle));
}

#[test]
fn delete_and_connect_are_spatially_separated_and_delete_never_triggers_connect() {
    let _g = crate::prefs::operator::prefs_env_lock_for_tests();
    let dir = std::env::temp_dir().join(format!("alchemy-s977-delete-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        panic!("create temp dir: {e}");
    }
    let prev_appdata = std::env::var_os("APPDATA");
    let prev_home = std::env::var_os("HOME");
    std::env::set_var("APPDATA", &dir);
    std::env::set_var("HOME", &dir);

    for i in 0..3 {
        let ep = crate::prefs::operator::expand_custom(&format!(
            "https://long-hostname-for-separation-test-{i}.community.example.com"
        ));
        crate::prefs::operator::update_prefs(|prefs| {
            prefs.upsert_recent_profile(format!("Long Server {i}"), &ep);
        });
    }

    for (w, h) in [(480.0, 800.0), (960.0, 540.0), (1280.0, 720.0)] {
        let mut ui = picker_ui(w, h, Vec::new());
        ui.state.reload_connection_profiles();
        ui.rebuild();

        let Some(del_rect) = page_hit_rect(&ui, WidgetId::OperatorRecentDelete0) else {
            panic!("{w}x{h}: missing OperatorRecentDelete0");
        };
        let Some(conn_rect) = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0) else {
            panic!("{w}x{h}: missing OperatorRecentConnect0");
        };
        assert!(
            rects_disjoint_with_gap(del_rect, conn_rect, 12.0),
            "{w}x{h}: Delete {del_rect:?} and Connect {conn_rect:?} must be separated by >= 12dp"
        );
    }

    // Clicking Delete removes only that profile and never connects or transitions to Step2.
    let mut ui = picker_ui(960.0, 540.0, Vec::new());
    ui.state.reload_connection_profiles();
    ui.rebuild();
    assert_eq!(ui.state.connection.connection_profiles.len(), 3);
    let Some(del_rect) = page_hit_rect(&ui, WidgetId::OperatorRecentDelete0) else {
        panic!("missing OperatorRecentDelete0");
    };
    let action = ui.on_click(del_rect.x + 2.0, del_rect.y + 2.0);
    assert_eq!(action, UiAction::None, "Delete must never trigger Connect");
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert_eq!(ui.state.connection.connection_profiles.len(), 2);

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
fn responsive_matrix_handles_long_hosts_mismatch_cleartext_advanced_and_ime() {
    let mismatch = AffiliationState::OperatorMismatch {
        endpoint: "https://very-long-operator-endpoint.example.com".into(),
        expected_operator_id: "op-expected-123456".into(),
        observed_operator_id: "op-observed-987654".into(),
        observed_display_name: "Other".into(),
        observed_handle_domain: "other.example".into(),
    };
    let profiles: Vec<ConnectionProfile> = (0..6).map(|i| make_profile(i, true)).collect();

    let viewports: [(f32, f32); 7] = [
        (480.0, 800.0),
        (639.0, 720.0),
        (640.0, 720.0),
        (960.0, 540.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
        (3440.0, 1440.0),
    ];

    for (w, h) in viewports {
        let mut ui = picker_ui(w, h, profiles.clone());
        ui.state.connection.home_affiliation = mismatch.clone();
        ui.state.connection.operator = OperatorKind::Custom;
        ui.state.connection.custom_direct_open = true;
        ui.state.connection.custom_advanced_open = true;
        ui.state.connection.custom_host = "http://remote-cleartext-host.example.com".into();
        ui.state.refresh_custom_endpoints_from_host();
        // Trigger pending remote cleartext warning.
        assert!(ui.state.block_unconfirmed_cleartext_remote());
        ui.rebuild();

        // Top of scroll: mismatch reset and cleartext warning are visible and within bounds.
        assert_overlay_hits_match_paint(&ui, &format!("picker-top-{w}x{h}"));
        let Some(warning) = ui.state.cleartext_remote_warning() else {
            panic!("{w}x{h}: cleartext remote warning must be active");
        };
        assert!(
            page_label_contains(&ui, warning),
            "{w}x{h}: cleartext warning must be visible"
        );
        let Some(reset) = page_hit_rect(&ui, WidgetId::OperatorMismatchReset) else {
            panic!("{w}x{h}: missing OperatorMismatchReset");
        };
        assert!(rect_in_bounds(reset, w, h));
        assert!(!page_has_hit(&ui, WidgetId::OperatorFederation));

        // Scroll to the bottom: Direct connect + Advanced 4 fields + IME rect are all reachable.
        ui.state.step1_scroll = ui.state.step1_max_scroll();
        ui.state.focus_custom_endpoint(CustomEndpointField::Relay);
        ui.rebuild();
        assert_overlay_hits_match_paint(&ui, &format!("picker-bottom-{w}x{h}"));

        for id in [
            WidgetId::OperatorCustomHost,
            WidgetId::OperatorCustom,
            WidgetId::OperatorCustomAdvanced,
            WidgetId::OperatorCustomAuth,
            WidgetId::OperatorCustomWorld,
            WidgetId::OperatorCustomAssets,
            WidgetId::OperatorCustomRelay,
        ] {
            let Some(r) = page_hit_rect(&ui, id) else {
                panic!("{w}x{h}: missing {id:?} after scrolling to bottom");
            };
            assert!(
                rect_in_bounds(r, w, h),
                "{w}x{h}: {id:?} out of bounds: {r:?}"
            );
        }

        // Focused IME rect must resolve inside the visible viewport.
        let Some([ix, iy, iw, ih]) = ui.focused_ime_rect() else {
            panic!("{w}x{h}: missing focused_ime_rect for Relay field");
        };
        assert!(rect_in_bounds(Rect::new(ix, iy, iw, ih), w, h));

        // Ultrawide shell stays bounded (<= 960dp) instead of stretching across 3440px.
        if w >= 1280.0 {
            let vp = ui.state.step1_scroll_viewport_rect();
            assert!(
                vp.w <= 960.5,
                "{w}x{h}: picker width must stay bounded, got {}",
                vp.w
            );
        }
    }
}
