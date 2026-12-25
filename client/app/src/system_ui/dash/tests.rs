use super::metrics::laser_show_reset_widths;
use super::*;
use alchemy_ui_core::PaintKind;

fn settings_view(state: &DashState) -> DashLayer {
    let mut view = DashLayer::default();
    build_settings_view(&mut view, state);
    view
}

fn home_view(state: &DashState, step2: bool) -> DashLayer {
    let mut view = DashLayer::default();
    build_home_view(&mut view, state, step2);
    view
}

fn exit_view(state: &DashState) -> DashLayer {
    let mut view = DashLayer::default();
    build_exit_view(&mut view, state);
    view
}

#[test]
fn laser_show_reset_widths_never_overflow_or_panic() {
    for row_w in [0.0_f32, 50.0, 100.0, 150.0, 199.0, 200.0, 400.0, 800.0] {
        let (show_w, gap, reset_w) = laser_show_reset_widths(row_w);
        assert!(show_w >= 0.0 && reset_w >= 0.0 && gap >= 0.0);
        if reset_w == 0.0 {
            assert!(
                (show_w - row_w.max(0.0)).abs() < 1e-3,
                "show-only row_w={row_w} show={show_w}"
            );
        } else {
            assert!(
                show_w + gap + reset_w <= row_w + 1e-3,
                "overflow row_w={row_w} show={show_w} gap={gap} reset={reset_w}"
            );
        }
    }
}

#[test]
fn open_exit_tab_has_exit_hits() {
    let mut state = DashState {
        open: true,
        tab: DashTab::Exit,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut chrome = DashLayer::default();
    let mut popup = DashLayer::default();
    build_chrome_view(&mut chrome, &mut popup, &mut state);
    let view = exit_view(&state);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::ExitClientAndHost));
    assert!(chrome
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::TabHome));
    assert!(!chrome.paint.prims.is_empty());
}

#[test]
fn open_home_tab_has_submit() {
    let mut state = DashState {
        open: true,
        tab: DashTab::Home,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut chrome = DashLayer::default();
    let mut popup = DashLayer::default();
    build_chrome_view(&mut chrome, &mut popup, &mut state);
    let view = home_view(&state, false);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeSubmit));
    assert!(chrome
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::TabHome));
}

#[test]
fn logged_in_hub_points_to_worlds_not_join() {
    let state = DashState {
        open: true,
        tab: DashTab::Home,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_logged_in_as: Some("alice".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let view = home_view(&state, false);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeOpenWorlds));
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeNewWorld));
    assert!(!view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeJoinRoom));
}

#[test]
fn settings_advanced_has_join_start_when_signed_in() {
    let mut state = DashState {
        open: true,
        tab: DashTab::Settings,
        settings_category: SettingsCategory::Debug,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_logged_in_as: Some("alice".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let view = settings_view(&state);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsRoomId));
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsJoinRoom));
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsStartSession));
    // Laser category overflows 540p and shows the scrollbar.
    state.settings_category = SettingsCategory::Laser;
    let laser_view = settings_view(&state);
    assert!(laser_view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsScrollTrack));
    assert!(laser_view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsScrollThumb));
}

#[test]
fn settings_advanced_keeps_join_and_start_when_desktop_actions_disabled() {
    // x0123 Start + x0124 Join: both PCVR-delegable (HTTP stays on Desktop).
    let state = DashState {
        open: true,
        tab: DashTab::Settings,
        settings_category: SettingsCategory::Debug,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_logged_in_as: Some("alice".into()),
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let view = settings_view(&state);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsRoomId));
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsJoinRoom));
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsStartSession));
}

#[test]
fn settings_advanced_room_id_not_editable_when_signed_out() {
    let state = DashState {
        open: true,
        tab: DashTab::Settings,
        settings_category: SettingsCategory::Debug,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_logged_in_as: None,
            ..Default::default()
        },
        ..Default::default()
    };
    let view = settings_view(&state);
    assert!(!view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsRoomId));
}

#[test]
fn create_panel_has_all_access_levels_and_start_at_default_canvas() {
    let state = DashState {
        open: true,
        tab: DashTab::Home,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_logged_in_as: Some("alice".into()),
            ..Default::default()
        },
        room: RoomSession {
            home_create_open: true,
            home_access_level: AccessLevel::Friends,
            ..Default::default()
        },
        ..Default::default()
    };
    let view = home_view(&state, false);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeStartSession));
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeCreateBack));
    for level in AccessLevel::ALL {
        let id = access_widget(level);
        assert!(
            view.hits.iter().any(|hit| hit.widget == id),
            "missing hit for {level:?} ({})",
            level.as_str()
        );
    }
}

#[test]
fn create_panel_xr_keeps_start_hit() {
    // x0123: XR still registers Start; surface delegates HTTP to Desktop.
    let state = DashState {
        open: true,
        tab: DashTab::Home,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_logged_in_as: Some("alice".into()),
            ..Default::default()
        },
        room: RoomSession {
            home_create_open: true,
            home_session_actions_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let view = home_view(&state, false);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeStartSession));
}

#[test]
fn logged_in_hub_focus_cycle_does_not_touch_login_fields() {
    let mut state = DashState {
        connection: ConnectionEdit {
            home_logged_in_as: Some("alice".into()),
            home_focus: Some(HomeField::Identifier),
            home_identifier: "keep".into(),
            ..Default::default()
        },
        room: RoomSession {
            home_create_open: false,
            ..Default::default()
        },
        ..Default::default()
    };
    state.cycle_home_focus();
    assert_eq!(state.connection.home_focus, Some(HomeField::Identifier));
    state.home_backspace();
    assert_eq!(state.connection.home_identifier, "keep");
}

#[test]
fn closed_has_no_hits() {
    let mut closed = DashState::default();
    let mut chrome = DashLayer::default();
    let mut popup = DashLayer::default();
    build_chrome_view(&mut chrome, &mut popup, &mut closed);
    assert!(chrome.hits.is_empty());
    assert!(chrome.paint.prims.is_empty());
    assert!(popup.hits.is_empty());
    assert!(popup.paint.prims.is_empty());
}

#[test]
fn rebuild_heals_stale_room_tab_highlight() {
    let mut state = DashState {
        open: true,
        tab: DashTab::Room,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut chrome = DashLayer::default();
    let mut popup = DashLayer::default();
    build_chrome_view(&mut chrome, &mut popup, &mut state);
    assert_eq!(state.tab, DashTab::Home);
    assert_eq!(state.room_sub_tab, RoomSubTab::Settings);
    let home_hit = chrome
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::TabHome)
        .map(|hit| hit.rect)
        .expect("TabHome");
    let room_hit = chrome
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::TabRoom)
        .map(|hit| hit.rect)
        .expect("TabRoom");
    let home_active = alchemy_ui_core::Theme::DEFAULT.colors.tab_on;
    // Idle tabs get a transparent hit-sized rect (hit=paint); active uses Theme tab_on.
    assert!(
        chrome
            .paint
            .prims
            .iter()
            .any(|p| { p.kind == PaintKind::Rect && p.rect == home_hit && p.color == home_active }),
        "Home tab should show active highlight after heal"
    );
    assert!(
        !chrome
            .paint
            .prims
            .iter()
            .any(|p| { p.kind == PaintKind::Rect && p.rect == room_hit && p.color == home_active }),
        "Room tab must not keep active highlight after heal"
    );
}

#[test]
fn settings_tab_shows_hotswitch_when_available() {
    let mut state = DashState {
        open: true,
        tab: DashTab::Settings,
        canvas_w: 960.0,
        canvas_h: 540.0,
        hotswitch_available: true,
        hotswitch_auto: true,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    state.refresh_hotswitch_label();
    let view = settings_view(&state);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HotswitchAutoToggle));
    state.toggle_hotswitch_auto();
    assert!(!state.hotswitch_auto);
    assert!(state.hotswitch_label.contains("OFF"));
}

#[test]
fn settings_tab_shows_max_speed() {
    let state = DashState {
        open: true,
        tab: DashTab::Settings,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        state.max_speed_label.contains("Max speed"),
        "label={}",
        state.max_speed_label
    );
    assert!((state.max_speed - alchemy_protocol::DEFAULT_MOVE_SPEED).abs() < f32::EPSILON);
    assert!(state.turn_mode_label.contains("Snap"));
    assert!(state.snap_degrees_label.contains("30"));
    let view = settings_view(&state);
    assert!(view.paint.prims.len() > 5);
    assert!(view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::TurnModeToggle));
}

#[test]
fn toggle_turn_mode_snap_to_smooth() {
    let mut state = DashState::default();
    assert_eq!(state.turn.mode, crate::turn::TurnMode::Snap);
    state.toggle_turn_mode();
    assert_eq!(state.turn.mode, crate::turn::TurnMode::Smooth);
    assert!(state.turn_mode_label.contains("Smooth"));
}

#[test]
fn interact_color_hover_lightens_press_darkens() {
    let base = Color::rgba(0.40, 0.40, 0.40, 1.0);
    let h = interact_color(base, true, false);
    assert!(h.r > base.r && h.g > base.g);
    let p = interact_color(base, true, true);
    assert!(p.r < base.r);
}

#[test]
fn hover_exit_button_changes_draw_color() {
    let mut state = DashState {
        open: true,
        tab: DashTab::Exit,
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    let id = WidgetId::ExitClientAndHost;
    let before = exit_view(&state);
    let hit_r = before
        .hits
        .iter()
        .find(|hit| hit.widget == id)
        .map(|hit| hit.rect)
        .expect("exit button hit");
    let color_at = |view: &DashLayer| {
        view.paint
            .prims
            .iter()
            .rev()
            .find(|prim| prim.kind == PaintKind::Rect && prim.rect == hit_r)
            .map(|prim| prim.color)
    };
    let color_before = color_at(&before).expect("button rect");
    state.hover = Some(id);
    let after = exit_view(&state);
    let color_after = color_at(&after).expect("hovered button rect");
    assert!(
        color_after.rgba[0] > color_before.rgba[0] || color_after.rgba[1] > color_before.rgba[1],
        "hover should lighten button before={color_before:?} after={color_after:?}"
    );
}

#[test]
fn shared_dash_logic_roundtrip_leaves_surface_locals() {
    let src = DashState {
        open: true,
        tab: DashTab::Settings,
        max_speed: 2.5,
        hotswitch_auto: true,
        hotswitch_available: true,
        hover: Some(WidgetId::CloseSession),
        pressed: Some(WidgetId::TabHome),
        time_label: "12:00".into(),
        fps_label: "60 FPS".into(),
        canvas_w: 1280.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            home_status: "from desktop".into(),
            home_logged_in_as: Some("alice".into()),
            home_password: "secret".into(),
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let logic = SharedDashLogic::from_state(&src);

    let mut dst = DashState {
        open: false,
        tab: DashTab::Home,
        hotswitch_auto: false,
        hotswitch_available: false,
        hover: Some(WidgetId::TabExit),
        pressed: Some(WidgetId::ExitClientAndHost),
        time_label: "xr-clock".into(),
        fps_label: "90 FPS".into(),
        canvas_w: 960.0,
        canvas_h: 540.0,
        connection: ConnectionEdit {
            shell: OnboardingShell::Step2Auth,
            home_password: "xr-local".into(),
            home_password_confirm: "xr-confirm".into(),
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_to(&mut dst);

    assert!(dst.open);
    assert_eq!(dst.tab, DashTab::Settings);
    assert_eq!(dst.connection.shell, OnboardingShell::Dash);
    assert!((dst.max_speed - 2.5).abs() < f32::EPSILON);
    assert_eq!(dst.connection.home_status, "from desktop");
    assert_eq!(dst.connection.home_logged_in_as.as_deref(), Some("alice"));
    // Password + hotswitch stay per-surface / Gate - not in SharedDashLogic.
    assert_eq!(dst.connection.home_password, "xr-local");
    assert_eq!(dst.connection.home_password_confirm, "xr-confirm");
    assert!(!dst.hotswitch_auto);
    assert!(!dst.hotswitch_available);
    assert!(!dst.room.home_session_actions_enabled);
    assert_eq!(dst.time_label, "xr-clock");
    assert_eq!(dst.fps_label, "90 FPS");
    assert!((dst.canvas_w - 960.0).abs() < f32::EPSILON);
    // Layout identity changed -> hover/pressed cleared.
    assert!(dst.hover.is_none());
    assert!(dst.pressed.is_none());
}

#[test]
fn peer_home_mode_switch_clears_local_confirm_password() {
    let logic = SharedDashLogic {
        home_mode: HomeMode::Login,
        ..SharedDashLogic::default()
    };
    let mut dst = DashState {
        connection: ConnectionEdit {
            home_mode: HomeMode::Register,
            home_password_confirm: "stale".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_form_to(&mut dst);
    assert_eq!(dst.connection.home_mode, HomeMode::Login);
    assert!(dst.connection.home_password_confirm.is_empty());
}

#[test]
fn apply_chrome_clears_hover_on_tab_change_while_open() {
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Settings,
        shell: OnboardingShell::Dash,
        ..Default::default()
    };
    let mut s = DashState {
        open: true,
        tab: DashTab::Home,
        hover: Some(WidgetId::HomeSubmit),
        pressed: Some(WidgetId::TabHome),
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(logic.apply_chrome_to(&mut s));
    assert_eq!(s.tab, DashTab::Settings);
    assert!(s.hover.is_none());
    assert!(s.pressed.is_none());
}

#[test]
fn apply_chrome_clears_gateway_prefs_modal_on_shell_transition() {
    // Regression (#1017): peer sign-in advancing shell (e.g. Step2Auth -> MainHub / Dash)
    // must clear surface-local pre-auth display preferences modal & saved return focus.
    let saved_focus = GatewayPrefsReturnFocus {
        home_focus: Some(HomeField::Identifier),
        auth_control_focus: None,
        custom_host_focus: false,
        custom_endpoint_focus: None,
        field_select_all: true,
    };
    for (from_shell, to_shell) in [
        (OnboardingShell::Step1Operator, OnboardingShell::MainHub),
        (OnboardingShell::Step2Auth, OnboardingShell::MainHub),
        (OnboardingShell::Step2Auth, OnboardingShell::Dash),
        (OnboardingShell::Step1Operator, OnboardingShell::Step2Auth),
    ] {
        let logic = SharedDashLogic {
            open: true,
            tab: DashTab::Home,
            shell: to_shell,
            ..Default::default()
        };
        let mut s = DashState {
            open: true,
            tab: DashTab::Home,
            gateway_prefs_open: true,
            gateway_prefs_focus: Some(WidgetId::GatewayPrefsReducedMotion),
            gateway_prefs_return_focus: Some(saved_focus),
            connection: ConnectionEdit {
                shell: from_shell,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(logic.apply_chrome_to(&mut s));
        assert_eq!(s.connection.shell, to_shell);
        assert!(!s.gateway_prefs_open);
        assert_eq!(s.gateway_prefs_focus, None);
        assert_eq!(s.gateway_prefs_return_focus, None);
    }
}

#[test]
fn apply_chrome_preserves_gateway_prefs_modal_on_same_shell() {
    let saved_focus = GatewayPrefsReturnFocus {
        home_focus: Some(HomeField::Identifier),
        auth_control_focus: None,
        custom_host_focus: false,
        custom_endpoint_focus: None,
        field_select_all: false,
    };
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Home,
        shell: OnboardingShell::Step2Auth,
        reduced_motion: true,
        ..Default::default()
    };
    let mut s = DashState {
        open: true,
        tab: DashTab::Home,
        gateway_prefs_open: true,
        gateway_prefs_focus: Some(WidgetId::GatewayPrefsLightweightDisplay),
        gateway_prefs_return_focus: Some(saved_focus),
        connection: ConnectionEdit {
            shell: OnboardingShell::Step2Auth,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(logic.apply_chrome_to(&mut s));
    assert!(s.reduced_motion);
    assert!(s.gateway_prefs_open);
    assert_eq!(
        s.gateway_prefs_focus,
        Some(WidgetId::GatewayPrefsLightweightDisplay)
    );
    assert_eq!(s.gateway_prefs_return_focus, Some(saved_focus));
}

#[test]
fn xr_apply_chrome_accepts_room_with_in_session_same_update() {
    // Regression (x00b6): tab=Room + in_session=true in one chrome update must
    // not reject Room because local in_session_peer was still false.
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Room,
        shell: OnboardingShell::Dash,
        in_session: true,
        inventory_live: false,
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            in_session_peer: false,
            inventory_live_peer: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut xr);
    assert!(xr.room.in_session_peer);
    assert_eq!(xr.tab, DashTab::Room);
}

#[test]
fn xr_apply_chrome_latches_session_shell_worlds_flags() {
    // x0123: Desktop authors Waiting / Host Rescue eligibility; XR Room CTA reads local worlds_*.
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Room,
        shell: OnboardingShell::Dash,
        in_session: true,
        inventory_live: false,
        worlds_waiting_host: true,
        worlds_can_host_rescue: true,
        worlds_can_takeover: false,
        worlds_nominated_host: false,
        worlds_key_stale: false,
        worlds_host_disconnect: true,
        worlds_in_room: true,
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            worlds_waiting_host: false,
            worlds_can_host_rescue: false,
            worlds_in_room: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut xr);
    assert!(xr.room.worlds_waiting_host);
    assert!(xr.room.worlds_can_host_rescue);
    assert!(xr.room.worlds_host_disconnect);
    assert!(xr.room.worlds_in_room);
    assert!(!xr.room.worlds_can_takeover);
    assert!(!xr.room.worlds_key_stale);
}

#[test]
fn room_kick_ui_enabled_on_xr_when_in_room_owner() {
    // x0124: Kick CTA is not gated on home_session_actions_enabled (Desktop owns HTTP).
    let xr = DashState {
        connection: ConnectionEdit {
            home_logged_in_as: Some("alice".into()),
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            worlds_in_room: true,
            home_room_id: "room-a".into(),
            worlds_rooms: vec![crate::system_ui::WorldsCatalogRow::new(
                "room-a", "public", "owner", "alice",
            )],
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(xr.room_kick_ui_enabled());
    let guest = DashState {
        connection: ConnectionEdit {
            home_logged_in_as: Some("bob".into()),
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            worlds_in_room: true,
            home_room_id: "room-a".into(),
            worlds_rooms: vec![crate::system_ui::WorldsCatalogRow::new(
                "room-a", "public", "joinable", "alice",
            )],
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(!guest.room_kick_ui_enabled());
}

#[test]
fn desktop_apply_chrome_does_not_latch_session_shell_worlds_flags() {
    let logic = SharedDashLogic {
        worlds_waiting_host: true,
        worlds_can_host_rescue: true,
        worlds_in_room: true,
        ..Default::default()
    };
    let mut desktop = DashState {
        room: RoomSession {
            home_session_actions_enabled: true,
            worlds_waiting_host: false,
            worlds_can_host_rescue: false,
            worlds_in_room: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut desktop);
    assert!(!desktop.room.worlds_waiting_host);
    assert!(!desktop.room.worlds_can_host_rescue);
    assert!(!desktop.room.worlds_in_room);
}

#[test]
fn xr_chrome_push_does_not_clobber_desktop_session_shell_worlds() {
    // Production XR uses home_session_actions_enabled=false (peer latch path).
    let mut store = SharedDashLogic {
        worlds_waiting_host: true,
        worlds_can_host_rescue: true,
        worlds_in_room: true,
        worlds_nominated_host: true,
        ..Default::default()
    };
    let xr = DashState {
        open: true,
        room: RoomSession {
            home_session_actions_enabled: false,
            worlds_waiting_host: false,
            worlds_can_host_rescue: false,
            worlds_in_room: false,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(session_shell_unchanged_on_xr_write(
        &mut store, &xr, true, true, true, true
    ));
}

fn session_shell_unchanged_on_xr_write(
    store: &mut SharedDashLogic,
    xr: &DashState,
    waiting: bool,
    rescue: bool,
    in_room: bool,
    nominated: bool,
) -> bool {
    store.write_chrome_from(xr);
    store.worlds_waiting_host == waiting
        && store.worlds_can_host_rescue == rescue
        && store.worlds_in_room == in_room
        && store.worlds_nominated_host == nominated
        && store.chrome_eq(xr)
}

#[test]
fn xr_apply_chrome_latches_session_enter_overlay() {
    // x0125: Desktop Start/Join enter modal reaches XR chrome for progress paint.
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Home,
        shell: OnboardingShell::Dash,
        session_enter_active: true,
        session_enter_progress: 0.42,
        session_enter_title: "Starting local host...".into(),
        session_enter_logs: vec![
            "Spawning host-server".into(),
            "Fetching host Room Token".into(),
        ],
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            session_enter_active: false,
            session_enter_progress: 0.0,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(logic.apply_chrome_to(&mut xr));
    assert!(xr.room.session_enter_active);
    assert!((xr.room.session_enter_progress - 0.42).abs() < f32::EPSILON);
    assert_eq!(xr.room.session_enter_title, "Starting local host...");
    assert_eq!(xr.room.session_enter_logs.len(), 2);
}

#[test]
fn desktop_apply_chrome_does_not_latch_session_enter_overlay() {
    let logic = SharedDashLogic {
        session_enter_active: true,
        session_enter_progress: 0.9,
        session_enter_title: "peer".into(),
        session_enter_logs: vec!["x".into()],
        ..Default::default()
    };
    let mut desktop = DashState {
        room: RoomSession {
            home_session_actions_enabled: true,
            session_enter_active: false,
            session_enter_progress: 0.1,
            session_enter_title: "local".into(),
            session_enter_logs: Vec::new(),
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut desktop);
    assert!(!desktop.room.session_enter_active);
    assert!((desktop.room.session_enter_progress - 0.1).abs() < f32::EPSILON);
    assert_eq!(desktop.room.session_enter_title, "local");
    assert!(desktop.room.session_enter_logs.is_empty());
}

#[test]
fn desktop_peer_open_during_enter_clears_live_auto_close() {
    // XR Menu toggled open via SharedDash while Desktop enter is active (#446).
    let logic = SharedDashLogic {
        open: true,
        ..Default::default()
    };
    let mut desktop = DashState {
        open: false,
        room: RoomSession {
            home_session_actions_enabled: true,
            session_enter_active: true,
            session_enter_close_dash_on_live: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(logic.apply_chrome_to(&mut desktop));
    assert!(desktop.open);
    assert!(!desktop.room.session_enter_close_dash_on_live);
    assert!(desktop.room.session_enter_active);
}

#[test]
fn xr_chrome_push_does_not_clobber_desktop_session_enter() {
    let mut store = SharedDashLogic {
        session_enter_active: true,
        session_enter_progress: 0.55,
        session_enter_title: "Starting…".into(),
        session_enter_logs: vec!["a".into()],
        ..Default::default()
    };
    let xr = DashState {
        open: true,
        room: RoomSession {
            home_session_actions_enabled: false,
            session_enter_active: false,
            ..Default::default()
        },
        ..Default::default()
    };
    store.write_chrome_from(&xr);
    assert!(store.session_enter_active);
    assert!((store.session_enter_progress - 0.55).abs() < f32::EPSILON);
    assert_eq!(store.session_enter_title, "Starting…");
    assert_eq!(store.session_enter_logs, vec!["a".to_string()]);
    assert!(store.chrome_eq(&xr));
}

#[test]
fn xr_apply_chrome_rejects_room_without_in_session() {
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Room,
        shell: OnboardingShell::Dash,
        in_session: false,
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            in_session_peer: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut xr);
    assert!(!xr.room.in_session_peer);
    assert_eq!(xr.tab, DashTab::Home);
}

#[test]
fn xr_apply_chrome_accepts_inventory_when_live_same_update() {
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Inventory,
        shell: OnboardingShell::Dash,
        in_session: true,
        inventory_live: true,
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            in_session_peer: true,
            inventory_live_peer: false,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(xr.inventory_blocked());
    logic.apply_chrome_to(&mut xr);
    assert!(xr.room.inventory_live_peer);
    assert!(!xr.inventory_blocked());
    assert_eq!(xr.tab, DashTab::Inventory);
}

#[test]
fn xr_apply_chrome_accepts_inventory_from_idle_same_update() {
    // Same shape as Room: both peer flags false -> in_session+live+Inventory.
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Inventory,
        shell: OnboardingShell::Dash,
        in_session: true,
        inventory_live: true,
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            in_session_peer: false,
            inventory_live_peer: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut xr);
    assert!(xr.room.in_session_peer);
    assert!(xr.room.inventory_live_peer);
    assert_eq!(xr.tab, DashTab::Inventory);
}

#[test]
fn xr_apply_chrome_echoes_room_save_enable_and_status() {
    // x00b7: Desktop soft-enable + status must reach XR for armed look / feedback.
    let logic = SharedDashLogic {
        open: true,
        tab: DashTab::Room,
        shell: OnboardingShell::Dash,
        in_session: true,
        inventory_live: true,
        room_save_enabled: true,
        room_save_status: "saved".into(),
        ..Default::default()
    };
    let mut xr = DashState {
        open: true,
        tab: DashTab::Home,
        room_save_enabled: false,
        room_save_status: String::new(),
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            home_session_actions_enabled: false,
            in_session_peer: false,
            inventory_live_peer: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut xr);
    assert!(xr.room.inventory_live_peer);
    assert!(xr.room_save_enabled);
    assert_eq!(xr.room_save_status, "saved");
    assert!(xr.room_save_soft_enabled());
    assert!(xr.room_save_hit_enabled());
}

fn room_view(state: &DashState) -> DashLayer {
    let mut view = DashLayer::default();
    build_room_view(&mut view, state);
    view
}

fn has_room_save_hit(view: &DashLayer) -> bool {
    view.hits
        .iter()
        .any(|hit| hit.widget == WidgetId::RoomSaveChanges)
}

#[test]
fn room_save_soft_disabled_still_registers_hit() {
    // #329: Live soft-disable keeps muted look but hit remains so click can show a reason.
    let state = DashState {
        open: true,
        tab: DashTab::Room,
        room_sub_tab: RoomSubTab::Settings,
        canvas_w: 960.0,
        canvas_h: 540.0,
        room_save_enabled: false,
        room_save_status: String::new(),
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            worlds_in_room: true,
            home_session_actions_enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(state.room_save_live());
    assert!(!state.room_save_soft_enabled());
    assert!(state.room_save_hit_enabled());
    assert!(has_room_save_hit(&room_view(&state)));
}

#[test]
fn room_save_busy_does_not_register_hit() {
    // #329: in-flight Save stays non-hit (debounce).
    let state = DashState {
        open: true,
        tab: DashTab::Room,
        room_sub_tab: RoomSubTab::Settings,
        canvas_w: 960.0,
        canvas_h: 540.0,
        room_save_enabled: true,
        room_save_status: "saving…".into(),
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            worlds_in_room: true,
            home_session_actions_enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(state.room_save_busy());
    assert!(!state.room_save_soft_enabled());
    assert!(!state.room_save_hit_enabled());
    assert!(!has_room_save_hit(&room_view(&state)));
}

#[test]
fn room_save_not_live_does_not_register_hit() {
    // #329: Waiting / not-Live stays non-hit; only Live soft-disable gets click-reason.
    let state = DashState {
        open: true,
        tab: DashTab::Room,
        room_sub_tab: RoomSubTab::Settings,
        canvas_w: 960.0,
        canvas_h: 540.0,
        room_save_enabled: false,
        room_save_status: String::new(),
        connection: ConnectionEdit {
            shell: OnboardingShell::Dash,
            ..Default::default()
        },
        room: RoomSession {
            worlds_in_room: true,
            worlds_waiting_host: true,
            home_session_actions_enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(!state.room_save_live());
    assert!(!state.room_save_soft_enabled());
    assert!(!state.room_save_hit_enabled());
    assert!(!has_room_save_hit(&room_view(&state)));
}

#[test]
fn room_save_status_progress_classified_separately_from_fail() {
    assert!(room_save_status_is_progress(INTENT_BIND_PENDING_STATUS));
    assert!(room_save_status_is_progress("saving…"));
    // Free-text "in progress" must not classify as progress (avoid English coupling).
    assert!(!room_save_status_is_progress("upload in progress somehow"));
    assert!(!room_save_status_is_progress(
        "owner or host role required to Save (scene writer enforced by world)"
    ));
    assert!(!room_save_status_is_progress("saved"));
}
