//! Phase B Dash UIX migration parity tests (`s-1119` / `s-1120`).
//!
//! Verifies across both Desktop (`Density::Compact`, OS IME) and XR (`Density::Vr`,
//! `vr_keyboard_enabled = true`) surfaces that all Dash screens, chrome, popups, onboarding,
//! and confirmation modals are hosted by `world_ui::UixEngine` (`DashUixPages`), emit
//! identical `UiAction` sequences, and isolate secrets / thumbnails on logout & operator switch.

use alchemy_ui_core::Density;

use super::*;

fn make_dash_ui(desktop: bool) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.vr_keyboard_enabled = !desktop;
    let _ = ui.set_density(if desktop {
        Density::Compact
    } else {
        Density::Vr
    });
    let (w, h) = if desktop {
        (1280.0, 720.0)
    } else {
        (1080.0, 600.0)
    };
    let _ = ui.set_logical_canvas_size(w, h);
    ui
}

fn click_widget(ui: &mut SystemUi, id: WidgetId) -> UiAction {
    let Some(rect) = ui.uix_pages.widget_rect(id) else {
        panic!("expected widget {id:?} to be registered in DashUixPages (UixEngine)");
    };
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let Some((hit_id, _)) = ui.hit_test_with_rect(cx, cy) else {
        panic!("expected hit_test_with_rect to hit {id:?} at ({cx}, {cy})");
    };
    assert_eq!(hit_id, id);
    ui.on_click(cx, cy)
}

fn run_exit_tab_parity(desktop: bool) {
    let mut ui = make_dash_ui(desktop);
    ui.state.tab = DashTab::Exit;
    ui.rebuild();

    assert!(ui.uix_pages.is_active());
    assert_eq!(ui.uix_pages.active_kind(), Some(PageOverlayKind::Exit));
    assert!(ui.uix_pages.baked_prim_count() > 0);
    assert!(ui.uix_pages.baked_widget_count() > 0);
    assert!(!ui.uix_pages.baked_prims().is_empty());

    let action = click_widget(&mut ui, WidgetId::ExitClientAndHost);
    assert_eq!(action, UiAction::ExitClientAndHost);
}

fn run_settings_tab_parity(desktop: bool) {
    let mut ui = make_dash_ui(desktop);
    ui.state.tab = DashTab::Settings;
    ui.state.settings_category = SettingsCategory::Locomotion;
    ui.rebuild();

    assert!(ui.uix_pages.is_active());
    assert_eq!(ui.uix_pages.active_kind(), Some(PageOverlayKind::Settings));
    assert!(ui.uix_pages.baked_prim_count() > 0);
    assert!(ui.uix_pages.baked_widget_count() > 0);

    // Switch category via UixEngine-backed hit test.
    let act_cat = click_widget(&mut ui, WidgetId::SettingsCatInterface);
    assert_eq!(act_cat, UiAction::None);
    assert_eq!(ui.state.settings_category, SettingsCategory::Interface);
    assert!(ui.uix_pages.is_active());

    // Switch to Debug category and verify UixEngine stays synchronized.
    let act_dbg = click_widget(&mut ui, WidgetId::SettingsCatDebug);
    assert_eq!(act_dbg, UiAction::None);
    assert_eq!(ui.state.settings_category, SettingsCategory::Debug);
}

fn run_room_tab_parity(desktop: bool) {
    let mut ui = make_dash_ui(desktop);
    ui.state.room.worlds_in_room = true;
    ui.state.room.home_room_id = "room-s1119".into();
    ui.state.room_save_enabled = true;
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Settings;
    ui.rebuild();

    assert!(ui.uix_pages.is_active());
    assert_eq!(ui.uix_pages.active_kind(), Some(PageOverlayKind::Room));
    assert!(ui.uix_pages.baked_prim_count() > 0);
    assert!(ui.uix_pages.baked_widget_count() > 0);

    // Session sub-tab: Save Changes & Leave session emit exact UiActions.
    let act_save = click_widget(&mut ui, WidgetId::RoomSaveChanges);
    assert_eq!(act_save, UiAction::RoomSaveChanges);

    let act_leave = click_widget(&mut ui, WidgetId::WorldsLeave);
    assert_eq!(act_leave, UiAction::WorldsLeave);

    // Switch to Users sub-tab: TextField focus (Desktop IME rect / XR virtual keyboard) + Kick.
    let act_users = click_widget(&mut ui, WidgetId::RoomSubUsers);
    assert_eq!(act_users, UiAction::None);
    assert_eq!(ui.state.room_sub_tab, RoomSubTab::Users);

    let act_focus = click_widget(&mut ui, WidgetId::RoomKickSubField);
    assert_eq!(act_focus, UiAction::None);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::KickSub));
    if desktop {
        assert!(ui.focused_ime_rect().is_some());
        assert!(!ui.keyboard.visible);
    } else {
        assert!(ui.keyboard.visible);
    }

    ui.state.room_kick_sub = "bob-user".into();
    ui.rebuild();
    let act_kick = click_widget(&mut ui, WidgetId::RoomKickSubmit);
    assert_eq!(act_kick, UiAction::RoomKick);

    // s-1120: Inventory is now also hosted by DashUixPages; closing Dash deactivates it cleanly.
    ui.state.tab = DashTab::Inventory;
    ui.rebuild();
    assert!(ui.uix_pages.is_active());
    assert_eq!(ui.uix_pages.active_kind(), Some(PageOverlayKind::Inventory));
    ui.state.open = false;
    ui.rebuild();
    assert!(!ui.uix_pages.is_active());
}

#[test]
fn s1119_desktop_exit_settings_room_uix_parity() {
    run_exit_tab_parity(true);
    run_settings_tab_parity(true);
    run_room_tab_parity(true);
}

#[test]
fn s1119_xr_exit_settings_room_uix_parity() {
    run_exit_tab_parity(false);
    run_settings_tab_parity(false);
    run_room_tab_parity(false);
}

fn run_remaining_screens_and_modals_uix_parity(desktop: bool) {
    // 1. Onboarding: Welcome -> Picker -> Federation stub -> Step2 Auth (with secret password field).
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.vr_keyboard_enabled = !desktop;
    let _ = ui.set_density(if desktop {
        Density::Compact
    } else {
        Density::Vr
    });
    let (w, h) = if desktop {
        (1280.0, 720.0)
    } else {
        (1080.0, 600.0)
    };
    let _ = ui.set_logical_canvas_size(w, h);
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = false;
    ui.rebuild();

    assert!(ui.uix_pages.is_chrome_active());
    assert!(ui.uix_pages.chrome_baked_prim_count() > 0);
    assert!(ui.uix_pages.chrome_baked_widget_count() > 0);
    assert!(ui.uix_pages.is_active());
    assert_eq!(
        ui.uix_pages.active_kind(),
        Some(PageOverlayKind::Step1Operator)
    );

    // Pre-auth GatewayPrefs modal (ModalOverlay backdrop + close button).
    let act_prefs = click_widget(&mut ui, WidgetId::GatewayPrefsOpen);
    assert_eq!(act_prefs, UiAction::None);
    assert!(ui.state.gateway_prefs_open);
    assert_eq!(
        ui.uix_pages.active_kind(),
        Some(PageOverlayKind::GatewayPrefs)
    );
    let act_close = click_widget(&mut ui, WidgetId::GatewayPrefsClose);
    assert_eq!(act_close, UiAction::None);
    assert!(!ui.state.gateway_prefs_open);

    // Step1 Picker & Federation stub.
    ui.state.connection.step1_picker_open = true;
    ui.rebuild();
    assert_eq!(
        ui.uix_pages.active_kind(),
        Some(PageOverlayKind::Step1Operator)
    );
    assert!(ui.uix_pages.baked_widget_count() > 0);

    ui.state.connection.shell = OnboardingShell::Step1FederationStub;
    ui.rebuild();
    assert!(ui.uix_pages.is_active());
    assert_eq!(
        ui.uix_pages.active_kind(),
        Some(PageOverlayKind::Step1FederationStub)
    );
    let _ = click_widget(&mut ui, WidgetId::FederationStubBack);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);

    // Step2 Auth: TextField focus + secret password bypasses IME (P0-1).
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.rebuild();
    assert_eq!(
        ui.uix_pages.active_kind(),
        Some(PageOverlayKind::Home { step2: true })
    );
    let _ = click_widget(&mut ui, WidgetId::HomeFieldIdentifier);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Identifier));
    assert!(ui.focused_ime_rect().is_some());
    let _ = click_widget(&mut ui, WidgetId::HomeFieldPassword);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    assert!(ui.focus_is_secret());
    assert!(ui.focused_ime_rect().is_none());

    // 2. MainHub (Worlds catalog + Federation visit confirmation modal).
    let mut hub = make_dash_ui(desktop);
    hub.state.connection.shell = OnboardingShell::MainHub;
    hub.state.main_hub_tab = MainHubTab::Participation;
    hub.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    hub.state.room.worlds_rooms = vec![WorldsCatalogRow::new(
        "room-uix", "public", "joinable", "host-a",
    )];
    hub.state.room.federated_exhibits = vec![crate::api::federation::FederatedExhibit {
        operator_id: "op-partner".into(),
        operator_name: "Partner Guild".into(),
        exhibit_id: "ex-1".into(),
        title: "Gallery".into(),
        entry_endpoint: "https://partner.example.test".into(),
        content_rating: "all_ages".into(),
        updated_at: "2026-12-25T00:00:00Z".into(),
        expires_at: "2027-01-01T00:00:00Z".into(),
    }];
    hub.rebuild();
    assert!(hub.uix_pages.is_active());
    assert_eq!(hub.uix_pages.active_kind(), Some(PageOverlayKind::MainHub));
    let _ = click_widget(&mut hub, WidgetId::MainPublicRow0);
    assert_eq!(hub.state.room.worlds_selected.as_deref(), Some("room-uix"));
    assert_eq!(
        click_widget(&mut hub, WidgetId::MainHubJoin),
        UiAction::WorldsJoinGuest
    );
    // Federation confirmation modal runs with ModalOverlay (`FederationVisitBlocker`) ray-blocking.
    let _ = click_widget(&mut hub, WidgetId::MainHubFedRow0);
    assert!(hub.state.room.federation_visit_confirm.is_some());
    assert_eq!(
        hub.hit_test(10.0, 10.0),
        Some(WidgetId::FederationVisitBlocker),
        "ModalOverlay must block background hits outside the federation confirmation card"
    );
    let _ = click_widget(&mut hub, WidgetId::FederationVisitCancel);
    assert!(hub.state.room.federation_visit_confirm.is_none());

    // Chrome mic-mode popup runs through UixEngine popup host (fail-closed outside a room).
    let _ = click_widget(&mut hub, WidgetId::MicModeOpen);
    assert!(hub.state.mic_mode_menu_open);
    assert!(hub.uix_pages.is_popup_active());
    assert_eq!(
        click_widget(&mut hub, WidgetId::MicModeMute),
        UiAction::None
    );

    // 3. Home + Inventory tabs + in-room mic-mode popup action.
    let mut dash = make_dash_ui(desktop);
    dash.state.tab = DashTab::Home;
    dash.rebuild();
    assert_eq!(
        dash.uix_pages.active_kind(),
        Some(PageOverlayKind::Home { step2: false })
    );
    assert_eq!(
        click_widget(&mut dash, WidgetId::HomeLogout),
        UiAction::AuthLogout
    );

    dash.state.tab = DashTab::Inventory;
    dash.state.room.worlds_in_room = true;
    dash.rebuild();
    assert_eq!(
        dash.uix_pages.active_kind(),
        Some(PageOverlayKind::Inventory)
    );
    assert_eq!(
        click_widget(&mut dash, WidgetId::InventoryRefresh),
        UiAction::InventoryRefresh
    );
    let _ = click_widget(&mut dash, WidgetId::MicModeOpen);
    assert!(dash.uix_pages.is_popup_active());
    assert_eq!(
        click_widget(&mut dash, WidgetId::MicModeMute),
        UiAction::Voice(VoiceUiOp::SetMicMuted(true))
    );

    // 4. Confirmation modals: TosReconsent & SessionEnter (ModalOverlay ray-blocking).
    let mut tos_prompt = crate::api::tos_gate::TosPrompt::pending();
    tos_prompt.show_info(
        crate::api::tos_gate::TosInfo {
            tos_version: "2026-12".into(),
            tos_url: "https://example.invalid/terms".into(),
        },
        "Review updated terms",
    );
    dash.state.room.tos_reconsent = Some(tos_prompt);
    dash.rebuild();
    assert_eq!(
        dash.uix_pages.active_kind(),
        Some(PageOverlayKind::TosReconsent)
    );
    assert_eq!(
        click_widget(&mut dash, WidgetId::TosReconsentAgree),
        UiAction::TosReconsentAccept
    );
    dash.state.room.tos_reconsent = None;

    dash.state.room.session_enter_active = true;
    dash.state.room.session_enter_title = "Joining room...".into();
    dash.rebuild();
    assert!(!dash.uix_pages.is_active());
    assert!(dash.uix_pages.is_chrome_active());
    assert_eq!(
        click_widget(&mut dash, WidgetId::SessionEnterCancel),
        UiAction::WorldsLeave
    );
}

fn run_logout_and_operator_switch_reset_isolation(desktop: bool) {
    use crate::api::assets_fetch::THUMBNAIL_TILE_RGBA_BYTES;
    use crate::system_ui::catalog_thumbnails::{
        CatalogThumbnailCache, ThumbnailFetchOutcome, ThumbnailKey,
    };

    const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let uri = format!("alch:///blob/{HASH_A}");

    let mut ui = make_dash_ui(desktop);
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.room.worlds_rooms =
        vec![
            WorldsCatalogRow::new("room-secret", "public", "joinable", "alice")
                .with_thumbnail_uri(Some(&uri)),
        ];
    ui.state.connection.home_password = "super-secret-password".into();
    ui.state.connection.home_password_confirm = "super-secret-password".into();
    ui.state.connection.ime_preedit_paint = "へんかん".into();
    ui.rebuild();

    let mut cache = CatalogThumbnailCache::new();
    let mut spawned = Vec::new();
    cache.sync_visible_rows_with(
        &ui.state.room.worlds_rooms,
        "https://assets.example.com",
        Some("tok"),
        true,
        |ep, key, _, _| {
            spawned.push((ep, key));
            true
        },
    );
    let Some((ep_before, key_before)) = spawned.first().cloned() else {
        panic!("expected thumbnail fetch to spawn");
    };
    assert!(cache.apply_outcome(ThumbnailFetchOutcome {
        scope_epoch: ep_before,
        key: key_before.clone(),
        result: Ok(vec![0x7fu8; THUMBNAIL_TILE_RGBA_BYTES]),
    }));
    let _ = cache.apply_to_dash_state(&mut ui.state.room);
    assert!(!ui.state.room.worlds_thumbnail_uvs.is_empty());

    // Simulate logout: clear thumbnail cache (bumps scope_epoch) + clear auth secrets & IME preedit.
    let ep_before_clear = cache.scope_epoch();
    cache.clear_for_boundary_change();
    let ep_after_logout = cache.scope_epoch();
    assert!(
        ep_after_logout > ep_before_clear,
        "scope_epoch must advance on logout clear"
    );
    // Stale in-flight outcome from prior epoch must be rejected fail-closed.
    assert!(!cache.apply_outcome(ThumbnailFetchOutcome {
        scope_epoch: ep_before,
        key: ThumbnailKey {
            room_id: "room-secret".into(),
            uri: uri.clone(),
        },
        result: Ok(vec![0x55u8; THUMBNAIL_TILE_RGBA_BYTES]),
    }));
    let _ = cache.apply_to_dash_state(&mut ui.state.room);
    assert!(ui.state.room.worlds_thumbnail_uvs.is_empty());

    ui.state.clear_auth_secrets();
    ui.clear_ime_paint();
    ui.rebuild();
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());
    assert!(ui.state.connection.ime_preedit_paint.is_empty());

    // Simulate operator/connection switch: Step1 -> Step2 advances scope_epoch and clears secrets.
    let ep_before_switch = cache.scope_epoch();
    cache.clear_for_boundary_change();
    assert!(cache.scope_epoch() > ep_before_switch);
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.home_password = "stale-pw".into();
    ui.state.connection.home_tos_agreed = true;
    ui.state.room.home_session_actions_enabled = true;
    let act_switch = ui.advance_step1_operator();
    assert_eq!(act_switch, UiAction::ApplyOperatorEndpoints);
    assert!(ui.state.connection.home_password.is_empty());
    assert!(!ui.state.connection.home_tos_agreed);
    assert_eq!(
        ui.uix_pages.active_kind(),
        Some(PageOverlayKind::Home { step2: true })
    );
}

#[test]
fn s1120_desktop_all_dash_screens_modals_and_reset_isolation() {
    run_remaining_screens_and_modals_uix_parity(true);
    run_logout_and_operator_switch_reset_isolation(true);
}

#[test]
fn s1120_xr_all_dash_screens_modals_and_reset_isolation() {
    run_remaining_screens_and_modals_uix_parity(false);
    run_logout_and_operator_switch_reset_isolation(false);
}
