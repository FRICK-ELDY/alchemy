//! Session shell, Room tab, Main hub navigation.

use super::*;

#[test]
fn session_shell_shows_leave_while_waiting() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Settings;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.room.worlds_waiting_host = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::WorldsLeave));
    assert!(!chrome_has_hit(&ui, WidgetId::TabWorlds));
}

#[test]
fn room_tab_blocked_when_not_in_room() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = chrome_hit_rect(&ui, WidgetId::TabRoom).expect("room tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::None);
    assert_eq!(ui.state.tab, DashTab::Home);
    assert!(ui
        .state
        .connection
        .home_status
        .contains("Join a room to open Room"));
}

#[test]
fn rebuild_heals_stale_room_tab_to_home() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Users;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert_eq!(ui.state.tab, DashTab::Home);
    assert_eq!(ui.state.room_sub_tab, RoomSubTab::Settings);
    assert!(ui.dash_chrome_dirty);
}

#[test]
fn room_tab_opens_when_in_room_and_subtabs_switch() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let room = chrome_hit_rect(&ui, WidgetId::TabRoom).expect("room tab");
    assert_eq!(ui.on_click(room.x + 1.0, room.y + 1.0), UiAction::None);
    assert_eq!(ui.state.tab, DashTab::Room);
    assert!(page_has_hit(&ui, WidgetId::WorldsLeave));
    let users = page_hit_rect(&ui, WidgetId::RoomSubUsers).expect("users sub");
    assert_eq!(ui.on_click(users.x + 1.0, users.y + 1.0), UiAction::None);
    assert_eq!(ui.state.room_sub_tab, RoomSubTab::Users);
    assert!(!page_has_hit(&ui, WidgetId::WorldsLeave));
    let perms = page_hit_rect(&ui, WidgetId::RoomSubPermissions).expect("permissions sub");
    assert_eq!(ui.on_click(perms.x + 1.0, perms.y + 1.0), UiAction::None);
    assert_eq!(ui.state.room_sub_tab, RoomSubTab::Permissions);
}

#[test]
fn session_enter_overlay_shows_progress_cancel_and_logs() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.home_room_id = "demo".into();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.begin_session_enter("Starting local host...");
    ui.state.set_session_enter_progress(0.40);
    ui.state
        .push_session_enter_log("Spawning host-server (cargo run can take a while)");
    ui.rebuild();
    assert!(ui.state.session_shell_active());
    assert!(chrome_has_hit(&ui, WidgetId::SessionEnterCancel));
    assert!(chrome_has_hit(&ui, WidgetId::SessionEnterBlocker));
    assert!(chrome_label_contains(&ui, "Starting local host"));
    assert!(chrome_label_contains(&ui, "Spawning host-server"));
    assert!(chrome_label_contains(&ui, "40%"));
    // x0131: Enter modal panel is card; Cancel is control.
    let chrome = ui.chrome_overlay().expect("chrome");
    let card = crate::spatial_lens::glass::card_payload();
    let control = crate::spatial_lens::glass::control_payload();
    let cancel_hit = chrome
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::SessionEnterCancel)
        .expect("cancel hit");
    let cancel_meta = chrome
        .paint
        .prims
        .iter()
        .zip(chrome.meta.iter())
        .find(|(p, _)| p.rect == cancel_hit.rect)
        .map(|(_, m)| m)
        .expect("cancel paint");
    assert_eq!(cancel_meta.rounded_payload, Some(control));
    assert!(
        chrome
            .paint
            .prims
            .iter()
            .zip(chrome.meta.iter())
            .any(|(p, m)| {
                m.rounded_payload == Some(card)
                    && p.rect[2] > cancel_hit.rect[2]
                    && p.rect[3] > cancel_hit.rect[3]
                    && p.rect[0] <= cancel_hit.rect[0]
                    && p.rect[1] <= cancel_hit.rect[1]
            }),
        "Enter modal panel should be a G0 card containing Cancel"
    );
    let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel).expect("cancel");
    assert_eq!(
        ui.on_click(cancel.x + 1.0, cancel.y + 1.0),
        UiAction::WorldsLeave
    );
}

#[test]
fn session_enter_from_settings_keeps_cancel_above_settings() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(ui.settings_overlay().is_some());

    ui.state.begin_session_enter("Joining from Settings...");
    ui.rebuild();
    assert!(
        ui.settings_overlay().is_none(),
        "enter modal must clear Settings overlay so Cancel/blocker win"
    );
    let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel).expect("cancel");
    assert_eq!(
        ui.on_click(cancel.x + 1.0, cancel.y + 1.0),
        UiAction::WorldsLeave
    );
}

#[test]
fn session_enter_clears_mainhub_overlay_for_cancel() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(ui.page_overlay().is_some());
    ui.state.begin_session_enter("Joining...");
    ui.rebuild();
    assert!(ui.page_overlay().is_none());
    let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel).expect("cancel");
    assert_eq!(
        ui.on_click(cancel.x + 1.0, cancel.y + 1.0),
        UiAction::WorldsLeave
    );
}

#[test]
fn session_enter_bus_bound_marks_wait_and_logs_phases() {
    let mut ui = SystemUi::new();
    ui.state.begin_session_enter("Joining...");
    ui.state.mark_session_enter_bus_bound();
    assert!(ui.state.room.session_enter_wait_since.is_some());
    assert!(!ui.state.room.session_enter_seen_manifest);
    assert!(ui
        .state
        .room
        .session_enter_logs
        .iter()
        .any(|l| l.contains("listening for Manifest")));
    assert!(ui
        .state
        .room
        .session_enter_title
        .contains("Waiting for host publish"));
    ui.state.apply_session_enter_progress(
        0.96,
        "Manifest OK - waiting for Frame...",
        "Manifest accepted gen=1 rev=1 - waiting for first Frame",
    );
    assert!(ui
        .state
        .room
        .session_enter_logs
        .iter()
        .any(|l| l.contains("Manifest accepted")));
}

/// #330: typographic punct in enter title/logs folds; CJK remains.
#[test]
fn session_enter_folds_unicode_punct_to_ascii() {
    assert_eq!(
        super::dash::fold_chrome_ascii_punct("Waiting for Manifest…"),
        "Waiting for Manifest..."
    );
    assert_eq!(
        super::dash::fold_chrome_ascii_punct("2s — subscribed – ok"),
        "2s - subscribed - ok"
    );
    // CJK preserved; only punct folds.
    assert_eq!(
        super::dash::fold_chrome_ascii_punct("待機中… — ホスト"),
        "待機中... - ホスト"
    );

    let mut ui = SystemUi::new();
    ui.state.begin_session_enter("Joining room…");
    assert_eq!(ui.state.room.session_enter_title, "Joining room...");
    assert_chrome_punct_folded(&ui.state.room.session_enter_title);

    ui.state.set_session_enter_title("Waiting for Manifest…");
    ui.state.set_session_enter_progress(0.92);
    ui.state
        .push_session_enter_log("4s — subscribed — waiting Manifest");
    ui.state.apply_session_enter_progress(
        0.96,
        "Manifest OK — waiting for Frame…",
        "Manifest accepted gen=1 rev=1 — waiting for first Frame",
    );
    assert_eq!(
        ui.state.room.session_enter_title,
        "Manifest OK - waiting for Frame..."
    );
    assert_chrome_punct_folded(&ui.state.room.session_enter_title);
    for line in &ui.state.room.session_enter_logs {
        assert_chrome_punct_folded(line);
    }
    assert!(ui
        .state
        .room
        .session_enter_logs
        .iter()
        .any(|l| l.contains("4s - subscribed - waiting Manifest")));
    assert!(ui
        .state
        .room
        .session_enter_logs
        .iter()
        .any(|l| l.contains("Manifest accepted gen=1 rev=1 - waiting for first Frame")));

    // CJK title path: punct folds, non-ASCII script kept (not a full-ASCII contract).
    ui.state.set_session_enter_title("待機中… — ホスト");
    ui.state.push_session_enter_log("ログ — 進行中…");
    assert_eq!(ui.state.room.session_enter_title, "待機中... - ホスト");
    assert_chrome_punct_folded(&ui.state.room.session_enter_title);
    let last = ui.state.room.session_enter_logs.last().expect("cjk log");
    assert_eq!(last, "ログ - 進行中...");
    assert_chrome_punct_folded(last);
}

/// #330: enter-time home/worlds status follows folded title (begin / progress mirror).
#[test]
fn session_enter_mirrors_folded_title_to_status() {
    let mut ui = SystemUi::new();
    ui.state.begin_session_enter("Joining room…");
    ui.state.mirror_session_enter_title_to_status();
    assert_eq!(ui.state.connection.home_status, "Joining room...");
    assert_eq!(ui.state.room.worlds_status, "Joining room...");
    assert_chrome_punct_folded(&ui.state.connection.home_status);

    ui.state
        .apply_session_enter_progress(0.86, "Binding room bus…", "Opening Zenoh");
    ui.state.mirror_session_enter_title_to_status();
    assert_eq!(ui.state.room.session_enter_title, "Binding room bus...");
    assert_eq!(
        ui.state.connection.home_status,
        ui.state.room.session_enter_title
    );
    assert_eq!(
        ui.state.room.worlds_status,
        ui.state.room.session_enter_title
    );

    // Richer enter-time status (bus bind success) still folds; may differ from title.
    ui.state
        .set_enter_time_status("Joined as guest (not owner) — waiting for host (wanted Public)");
    assert_eq!(
        ui.state.connection.home_status,
        "Joined as guest (not owner) - waiting for host (wanted Public)"
    );
    assert_eq!(ui.state.room.worlds_status, ui.state.connection.home_status);
    assert_chrome_punct_folded(&ui.state.connection.home_status);

    // Heartbeat updates modal title only — must not wipe distinct bind status.
    let kept = ui.state.connection.home_status.clone();
    ui.state.set_session_enter_progress(0.92);
    ui.state.set_session_enter_title("Waiting for Manifest…");
    assert_eq!(ui.state.room.session_enter_title, "Waiting for Manifest...");
    assert_eq!(ui.state.connection.home_status, kept);
    assert_eq!(ui.state.room.worlds_status, kept);
}

#[test]
fn session_shell_home_tab_does_not_escape_to_main_hub() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Settings;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.room.worlds_waiting_host = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = chrome_hit_rect(&ui, WidgetId::TabHome).expect("home tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Dash);
    assert_eq!(ui.state.tab, DashTab::Home);
    assert!(ui.state.session_shell_active());
    ui.rebuild();
    // Leave lives on Room tab now (x00b6); Home keeps Dash shell (no MainHub).
    assert!(!page_has_hit(&ui, WidgetId::WorldsLeave));
    assert!(!page_has_hit(&ui, WidgetId::MainHubRefresh));
    ui.state.tab = DashTab::Room;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::WorldsLeave));
}

#[test]
fn session_allows_settings_and_host_rescue_enable() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Settings;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.room.worlds_waiting_host = true;
    ui.state.room.worlds_can_host_rescue = true;
    ui.state.server_operator = false;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::ServerOperatorToggle));
    assert!(!page_has_hit(&ui, WidgetId::WorldsHostRescue));
    let settings = chrome_hit_rect(&ui, WidgetId::TabSettings).expect("settings tab");
    assert_eq!(
        ui.on_click(settings.x + 1.0, settings.y + 1.0),
        UiAction::None
    );
    assert_eq!(ui.state.tab, DashTab::Settings);
    // Join / Start live in the Debug category; the session guard must hide them there.
    let debug_cat = page_hit_rect(&ui, WidgetId::SettingsCatDebug).expect("debug category");
    assert_eq!(
        ui.on_click(debug_cat.x + 1.0, debug_cat.y + 1.0),
        UiAction::None
    );
    let settings_view = ui.settings_overlay().expect("settings overlay");
    assert!(
        settings_view.meta.iter().any(|m| m
            .label
            .as_ref()
            .is_some_and(|l| l.text.as_str().contains("Leave first"))),
        "Debug category should show the Leave-first Join/Start labels during the session"
    );
    assert!(!settings_view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsJoinRoom));
    assert!(!settings_view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::SettingsStartSession));
    let so_cat =
        page_hit_rect(&ui, WidgetId::SettingsCatServerOperator).expect("server operator category");
    assert_eq!(ui.on_click(so_cat.x + 1.0, so_cat.y + 1.0), UiAction::None);
    let settings_view = ui
        .settings_overlay()
        .expect("settings overlay after category switch");
    assert!(settings_view
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::ServerOperatorToggle));
    let enable = settings_view
        .hits
        .iter()
        .find(|hit| hit.widget == WidgetId::ServerOperatorToggle)
        .map(|hit| hit.rect)
        .expect("server operator toggle");
    assert_eq!(
        ui.on_click(enable[0] + 1.0, enable[1] + 1.0),
        UiAction::ServerOperatorChanged
    );
    assert!(ui.state.server_operator);
    ui.state.tab = DashTab::Room;
    ui.state.room_sub_tab = RoomSubTab::Settings;
    ui.rebuild();
    let room = ui.page_overlay().expect("room overlay");
    assert!(room.meta.iter().any(|m| {
        m.label
            .as_ref()
            .is_some_and(|l| l.text.as_str().contains("Host this room now"))
    }));
    assert!(page_has_hit(&ui, WidgetId::WorldsHostRescue));
}

#[test]
fn session_shell_inventory_tab_stays_on_session() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_in_room = true;
    ui.state.room.worlds_waiting_host = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = chrome_hit_rect(&ui, WidgetId::TabInventory).expect("inventory tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::None);
    assert_eq!(ui.state.tab, DashTab::Home);
    assert!(ui.state.session_shell_active());
    assert!(ui
        .state
        .room
        .worlds_status
        .contains("Inventory is available when Live"));
}

#[test]
fn live_session_allows_inventory_tab() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.home_session_actions_enabled = true;
    ui.state.room.worlds_in_room = true;
    ui.state.room.worlds_waiting_host = false;
    ui.state.room.worlds_key_stale = false;
    ui.state.room.session_enter_active = false;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = chrome_hit_rect(&ui, WidgetId::TabInventory).expect("inventory tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::InventoryOpen);
    assert_eq!(ui.state.tab, DashTab::Inventory);
    ui.rebuild();
    assert!(
        page_has_hit(&ui, WidgetId::InventoryRefresh),
        "Live Inventory tab must show inventory controls, not session shell"
    );
}

#[test]
fn main_hub_home_reclick_skips_worlds_refresh() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = chrome_hit_rect(&ui, WidgetId::TabHome).expect("home tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
}

#[test]
fn main_hub_defaults_to_participation_tabs() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert_eq!(ui.state.main_hub_tab, MainHubTab::Participation);
    assert!(page_has_hit(&ui, WidgetId::MainTabParticipation));
    assert!(page_has_hit(&ui, WidgetId::MainTabOrganizing));
    assert!(page_has_hit(&ui, WidgetId::MainHubRefresh));
    assert!(!page_has_hit(&ui, WidgetId::MainHubCreateWorld));
}

#[test]
fn main_hub_organizing_requires_server_operator() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.server_operator = false;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::MainTabOrganizing).expect("organizing tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::None);
    assert_eq!(ui.state.main_hub_tab, MainHubTab::Participation);
    assert!(ui
        .state
        .connection
        .home_status
        .contains("Enable Server Operator"));
}

#[test]
fn main_hub_organizing_tab_keeps_shell_and_shows_create() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.server_operator = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = page_hit_rect(&ui, WidgetId::MainTabOrganizing).expect("organizing tab");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    // x0080: entering Organizing refreshes mine catalog (dormant rooms).
    assert_eq!(action, UiAction::WorldsRefresh);
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
    assert_eq!(ui.state.main_hub_tab, MainHubTab::Organizing);
    assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
}

#[test]
fn main_hub_organizing_scroll_reveals_create_when_list_full() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.server_operator = true;
    ui.state.main_hub_tab = MainHubTab::Organizing;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    // Eight owned rows fill the My-worlds window and push Create below the body.
    ui.state.room.worlds_rooms = (0..8)
        .map(|i| {
            (
                format!("room-{i}"),
                "private".into(),
                "owner".into(),
                "alice".into(),
            )
        })
        .collect();
    ui.rebuild();
    assert!(
        ui.state.organizing_max_scroll() > 1.0,
        "full list must overflow Organizing body"
    );
    assert!(
        !page_has_hit(&ui, WidgetId::MainHubCreateWorld),
        "Create stays clipped until scrolled"
    );
    let body = ui.state.organizing_body_rect();
    ui.on_scroll(body.x + 8.0, body.y + 8.0, ui.state.organizing_max_scroll());
    assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    let create = page_hit_rect(&ui, WidgetId::MainHubCreateWorld).expect("create");
    let _ = ui.on_click(create.x + 1.0, create.y + 1.0);
    assert!(ui.state.room.home_create_open);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Dash);
}

fn organizing_ui_with_overflow() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.server_operator = true;
    ui.state.main_hub_tab = MainHubTab::Organizing;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.room.worlds_rooms = (0..8)
        .map(|i| {
            (
                format!("room-{i}"),
                "private".into(),
                "owner".into(),
                "alice".into(),
            )
        })
        .collect();
    ui.rebuild();
    assert!(
        ui.state.organizing_max_scroll() > 1.0,
        "fixture needs overflow for the scrollbar"
    );
    ui
}

#[test]
fn organizing_scrollbar_hits_appear_when_content_overflows() {
    let ui = organizing_ui_with_overflow();
    let track = page_hit_rect(&ui, WidgetId::OrganizingScrollTrack).expect("track");
    assert!(page_has_hit(&ui, WidgetId::OrganizingScrollThumb));
    let refresh = page_hit_rect(&ui, WidgetId::MainHubRefresh).expect("refresh");
    assert!(
        refresh.x + refresh.w <= track.x,
        "Refresh must not overlap scrollbar track (refresh right={}, track.x={})",
        refresh.x + refresh.w,
        track.x
    );
    let row0 = page_hit_rect(&ui, WidgetId::MainMyWorldRow0).expect("row0");
    assert!(
        row0.x + row0.w <= track.x,
        "My worlds row must not overlap scrollbar track (row right={}, track.x={})",
        row0.x + row0.w,
        track.x
    );
}

#[test]
fn organizing_scrollbar_track_click_jumps_toward_pointer() {
    let mut ui = organizing_ui_with_overflow();
    let track = page_hit_rect(&ui, WidgetId::OrganizingScrollTrack).expect("track");
    let before = ui.state.organizing_scroll;
    let py = track.y + track.h * 0.9;
    assert_eq!(ui.on_click(track.x + 1.0, py), UiAction::None);
    assert!(
        ui.state.organizing_scroll > before,
        "track click should increase scroll (before={before}, after={})",
        ui.state.organizing_scroll
    );
    assert!(ui.state.organizing_scroll_drag.is_none());
}

#[test]
fn organizing_scrollbar_track_press_keeps_drag_after_onclick() {
    // Desktop/XR: on_pointer(primary) then on_click on the same press must not
    // clear a Track drag that pointer already started.
    let mut ui = organizing_ui_with_overflow();
    let track = page_hit_rect(&ui, WidgetId::OrganizingScrollTrack).expect("track");
    let py = track.y + track.h * 0.75;
    ui.on_pointer(track.x + 1.0, py, true);
    assert!(ui.state.organizing_scroll_drag.is_some());
    let after_pointer = ui.state.organizing_scroll;
    assert_eq!(ui.on_click(track.x + 1.0, py), UiAction::None);
    assert!(
        ui.state.organizing_scroll_drag.is_some(),
        "on_click must not clear an in-progress Track drag"
    );
    assert!((ui.state.organizing_scroll - after_pointer).abs() < 0.01);
}

#[test]
fn organizing_scrollbar_thumb_drag_updates_scroll() {
    let mut ui = organizing_ui_with_overflow();
    let thumb = page_hit_rect(&ui, WidgetId::OrganizingScrollThumb).expect("thumb");
    let track = page_hit_rect(&ui, WidgetId::OrganizingScrollTrack).expect("track");
    let start_y = thumb.y + thumb.h * 0.5;
    ui.on_pointer(thumb.x + 1.0, start_y, true);
    assert!(ui.state.organizing_scroll_drag.is_some());
    let before = ui.state.organizing_scroll;
    let drag_y = track.y + track.h * 0.85;
    ui.on_pointer(thumb.x + 1.0, drag_y, true);
    assert!(
        ui.state.organizing_scroll > before,
        "thumb drag should increase scroll (before={before}, after={})",
        ui.state.organizing_scroll
    );
    let held = ui.state.organizing_scroll;
    ui.on_pointer(thumb.x + 1.0, drag_y, false);
    assert!(ui.state.organizing_scroll_drag.is_none());
    assert!((ui.state.organizing_scroll - held).abs() < 0.01);
}
