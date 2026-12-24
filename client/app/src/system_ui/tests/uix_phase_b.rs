//! Phase B Dash UIX migration parity tests (`settings` / `exit` / `room` · s-1119).
//!
//! Verifies across both Desktop (`Density::Compact`, OS IME) and XR (`Density::Vr`,
//! `vr_keyboard_enabled = true`) surfaces that migrated tabs are hosted by
//! `world_ui::UixEngine` (`DashUixPages`) and emit identical `UiAction` sequences.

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

    // Switching to a non-migrated tab deactivates DashUixPages cleanly.
    ui.state.tab = DashTab::Inventory;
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
