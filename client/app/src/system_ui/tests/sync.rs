//! `SharedDashStore` pull / push: chrome CAS, form vs chrome split.

use super::*;

#[test]
fn chrome_only_push_does_not_clobber_peer_form() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.home_identifier = "peer-typed".into();
        store.revision = 3;
        store.chrome_revision = 1;
        store.logic.open = false;
    }

    let mut ui = SystemUi::new();
    ui.dash_logic_rev = 3;
    ui.dash_chrome_rev = 1;
    ui.state.open = false;
    ui.state.connection.home_identifier.clear();
    ui.toggle(); // chrome-only dirty
    ui.push_dash_store(&dash);

    let store = dash.lock().unwrap();
    assert!(store.logic.open);
    assert_eq!(store.chrome_revision, 2);
    assert_eq!(store.revision, 3, "form revision must stay");
    assert_eq!(store.logic.home_identifier, "peer-typed");
}

#[test]
fn form_dirty_still_pulls_peer_chrome() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.open = true;
        store.logic.tab = DashTab::Settings;
        store.logic.home_identifier = "seed".into();
        store.revision = 1;
        store.chrome_revision = 2;
    }

    let mut ui = SystemUi::new();
    ui.dash_logic_rev = 1;
    ui.dash_chrome_rev = 1;
    ui.state.open = false;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_identifier = "typing...".into();
    ui.mark_dash_form_dirty();

    assert!(ui.pull_dash_store(&dash));
    assert!(ui.state.open);
    assert_eq!(ui.state.tab, DashTab::Settings);
    assert_eq!(ui.state.connection.home_identifier, "typing...");
    assert!(ui.dash_form_dirty);
}

#[test]
fn stale_chrome_push_does_not_clobber_newer_peer_chrome() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.open = false;
        store.chrome_revision = 1;
        store.revision = 1;
    }

    let mut a = SystemUi::new();
    a.dash_chrome_rev = 1;
    a.dash_logic_rev = 1;
    a.state.open = false;
    a.toggle(); // local open=true, chrome_dirty, still thinks rev=1

    // Peer B publishes open=false-> already false, but advances chrome via tab.
    {
        let mut store = dash.lock().unwrap();
        store.logic.open = false;
        store.logic.tab = DashTab::Exit;
        store.chrome_revision = 2;
    }

    a.push_dash_store(&dash);
    let store = dash.lock().unwrap();
    assert_eq!(store.chrome_revision, 2);
    assert!(!store.logic.open);
    assert_eq!(store.logic.tab, DashTab::Exit);
    assert!(!a.state.open);
    assert_eq!(a.state.tab, DashTab::Exit);
    assert!(!a.dash_chrome_dirty);
}

#[test]
fn desktop_apply_chrome_does_not_latch_peer_in_session() {
    let logic = SharedDashLogic {
        in_session: true,
        tab: DashTab::Home,
        shell: OnboardingShell::Dash,
        open: true,
        ..Default::default()
    };
    let mut desktop = DashState {
        room: RoomSession {
            home_session_actions_enabled: true,
            in_session_peer: false,
            worlds_in_room: false,
            ..Default::default()
        },
        ..Default::default()
    };
    logic.apply_chrome_to(&mut desktop);
    assert!(
        !desktop.room.in_session_peer,
        "Desktop must not latch peer in_session into in_session_peer"
    );
    assert!(!desktop.inventory_blocked());
}

#[test]
fn xr_apply_chrome_echoes_in_session_peer() {
    let logic = SharedDashLogic {
        in_session: true,
        inventory_live: false,
        tab: DashTab::Home,
        shell: OnboardingShell::Dash,
        open: true,
        ..Default::default()
    };
    let mut xr = DashState {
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
    assert!(!xr.room.inventory_live_peer);
    assert!(xr.inventory_blocked());
}

#[test]
fn inventory_unblocked_when_live() {
    let desktop = DashState {
        room: RoomSession {
            home_session_actions_enabled: true,
            worlds_in_room: true,
            worlds_waiting_host: false,
            worlds_key_stale: false,
            session_enter_active: false,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(desktop.inventory_live_allowed());
    assert!(!desktop.inventory_blocked());

    let waiting = DashState {
        room: RoomSession {
            home_session_actions_enabled: true,
            worlds_in_room: true,
            worlds_waiting_host: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(waiting.inventory_blocked());

    let xr_live = DashState {
        room: RoomSession {
            home_session_actions_enabled: false,
            in_session_peer: true,
            inventory_live_peer: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(!xr_live.inventory_blocked());
}

#[test]
fn leave_cas_miss_keeps_main_hub_and_retries_in_session_false() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.open = true;
        store.logic.shell = OnboardingShell::Dash;
        store.logic.tab = DashTab::Home;
        store.logic.in_session = true; // XR still echoing pre-Leave
        store.chrome_revision = 2;
    }

    let mut desktop = SystemUi::new();
    desktop.state.room.home_session_actions_enabled = true;
    desktop.state.open = true;
    desktop.state.connection.shell = OnboardingShell::MainHub;
    desktop.state.tab = DashTab::Home;
    desktop.state.room.worlds_in_room = false;
    desktop.state.room.worlds_waiting_host = false;
    desktop.state.room.worlds_key_stale = false;
    desktop.state.room.in_session_peer = false;
    desktop.dash_chrome_rev = 1; // stale vs store rev 2
    desktop.dash_chrome_dirty = true;

    desktop.push_dash_store(&dash);

    assert_eq!(desktop.state.connection.shell, OnboardingShell::MainHub);
    assert!(!desktop.state.in_session_for_store());
    assert!(
        desktop.dash_chrome_dirty,
        "must retry push so store.in_session becomes false"
    );

    // Second push (rev now matches after adopt) writes false.
    desktop.dash_chrome_rev = dash.lock().unwrap().chrome_revision;
    desktop.push_dash_store(&dash);
    let store = dash.lock().unwrap();
    assert!(!store.logic.in_session);
    assert_eq!(store.logic.shell, OnboardingShell::MainHub);
    assert!(!desktop.dash_chrome_dirty);
}

#[test]
fn join_cas_miss_retries_in_session_true() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.open = true;
        store.logic.shell = OnboardingShell::MainHub;
        store.logic.tab = DashTab::Home;
        store.logic.in_session = false; // peer lagging behind Join
        store.chrome_revision = 2;
    }

    let mut desktop = SystemUi::new();
    desktop.state.room.home_session_actions_enabled = true;
    desktop.state.open = true;
    desktop.state.connection.shell = OnboardingShell::Dash;
    desktop.state.tab = DashTab::Home;
    desktop.state.room.worlds_in_room = true;
    desktop.state.room.worlds_waiting_host = true;
    desktop.dash_chrome_rev = 1;
    desktop.dash_chrome_dirty = true;

    desktop.push_dash_store(&dash);
    assert!(desktop.state.session_shell_active());
    assert_eq!(desktop.state.connection.shell, OnboardingShell::Dash);
    assert!(desktop.dash_chrome_dirty);

    desktop.dash_chrome_rev = dash.lock().unwrap().chrome_revision;
    desktop.push_dash_store(&dash);
    let store = dash.lock().unwrap();
    assert!(store.logic.in_session);
    assert_eq!(store.logic.shell, OnboardingShell::Dash);
}

#[test]
fn form_only_push_does_not_rewrite_chrome() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.open = true;
        store.logic.tab = DashTab::Settings;
        store.chrome_revision = 5;
        store.revision = 2;
    }

    let mut ui = SystemUi::new();
    ui.dash_chrome_rev = 5;
    ui.dash_logic_rev = 2;
    ui.state.open = false; // stale local chrome - must not be written
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_identifier = "alice".into();
    ui.mark_dash_form_dirty();
    ui.push_dash_store(&dash);

    let store = dash.lock().unwrap();
    assert!(store.logic.open);
    assert_eq!(store.logic.tab, DashTab::Settings);
    assert_eq!(store.chrome_revision, 5);
    assert_eq!(store.revision, 3);
    assert_eq!(store.logic.home_identifier, "alice");
}

#[test]
fn noop_form_dirty_does_not_bump_revision() {
    let dash = Mutex::new(SharedDashStore::default());
    {
        let mut store = dash.lock().unwrap();
        store.logic.home_status = "same".into();
        store.revision = 4;
    }

    let mut ui = SystemUi::new();
    ui.dash_logic_rev = 4;
    ui.state.connection.home_status = "same".into();
    ui.mark_dash_form_dirty();
    ui.push_dash_store(&dash);

    let store = dash.lock().unwrap();
    assert_eq!(store.revision, 4);
    assert!(!ui.dash_form_dirty);
}
