use super::auth_actions::{login_failure_message, register_client_gate};
use super::enter_join::{create_rating_for, resolve_create_rating};
use super::room_bind::resolve_session_name;
use super::worlds_catalog::{prepare_worlds_peer_ui, worlds_list_matches_hub_tab};
use crate::prefs::content_rating::{AgeTier, ContentRating};
use crate::system_ui::{
    DashTab, MainHubTab, OnboardingShell, SystemUi, UiAction, WorldsPeerRequest,
};

#[test]
fn login_401_message_is_actionable_and_hides_url() {
    let resp = ureq::Response::new(401, "Unauthorized", "").expect("response");
    let err = anyhow::Error::new(ureq::Error::Status(401, resp)).context("auth login failed");
    let msg = login_failure_message(&err);
    assert!(msg.contains("wrong username/email or password"), "{msg}");
    assert!(msg.contains("no in-app reset"), "{msg}");
    assert!(!msg.contains("http"), "{msg}");
}

#[test]
fn login_non_401_keeps_raw_error_chain() {
    let resp = ureq::Response::new(500, "Server Error", "").expect("response");
    let err = anyhow::Error::new(ureq::Error::Status(500, resp)).context("auth login failed");
    let msg = login_failure_message(&err);
    assert!(msg.contains("auth login failed"), "{msg}");
}

fn token_for_tier(tier: &str) -> String {
    // {"sub":"u","age_tier":"adult"} / {"sub":"u","age_tier":"minor"}
    let payload = match tier {
        "adult" => "eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJhZHVsdCJ9",
        _ => "eyJzdWIiOiJ1IiwiYWdlX3RpZXIiOiJtaW5vciJ9",
    };
    format!("eyJhbGciOiJub25lIn0.{payload}.sig")
}

#[test]
fn x0148_create_rating_requires_open_panel_and_clamps_to_tier() {
    // Panel closed → all_ages even for an adult selection.
    assert_eq!(
        resolve_create_rating(false, ContentRating::Nsfw, AgeTier::Adult),
        ContentRating::AllAges
    );
    // Panel open: adult keeps the pick, minor is clamped.
    assert_eq!(
        resolve_create_rating(true, ContentRating::AdultSocial, AgeTier::Adult),
        ContentRating::AdultSocial
    );
    assert_eq!(
        resolve_create_rating(true, ContentRating::Nsfw, AgeTier::Minor),
        ContentRating::AllAges
    );
}

#[test]
fn x0148_create_rating_for_reads_panel_state_and_token_tier() {
    let mut ui = SystemUi::new();
    ui.state.room.home_content_rating = ContentRating::Nsfw;
    let adult = token_for_tier("adult");
    let minor = token_for_tier("minor");

    // Create panel not open (Settings Advanced Start / Worlds Host path).
    ui.state.room.home_create_open = false;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::Dash;
    assert_eq!(create_rating_for(&ui, &adult), ContentRating::AllAges);

    // Open panel on Home / Dash → adult pick is sent; minor token clamps it.
    ui.state.room.home_create_open = true;
    assert_eq!(create_rating_for(&ui, &adult), ContentRating::Nsfw);
    assert_eq!(create_rating_for(&ui, &minor), ContentRating::AllAges);
    assert_eq!(create_rating_for(&ui, "garbage"), ContentRating::AllAges);

    // Panel flag lingering while another tab / shell is showing → not a create.
    ui.state.tab = DashTab::Settings;
    assert_eq!(create_rating_for(&ui, &adult), ContentRating::AllAges);
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    assert_eq!(create_rating_for(&ui, &adult), ContentRating::AllAges);
}

#[test]
fn first_live_frame_keeps_dash_open_after_user_esc_toggle() {
    let mut ui = SystemUi::new();
    ui.state.begin_session_enter("Joining…");
    ui.state.open = true;
    assert!(ui.state.room.session_enter_close_dash_on_live);

    // Esc during enter: user owns open/closed (#446).
    ui.toggle();
    assert!(!ui.state.open);
    assert!(!ui.state.room.session_enter_close_dash_on_live);
    assert!(ui.state.room.session_enter_active);

    ui.toggle();
    assert!(ui.state.open);

    let close_dash = ui.state.room.session_enter_close_dash_on_live;
    ui.state.end_session_enter();
    if close_dash {
        ui.state.open = false;
    }
    assert!(ui.state.open, "Live must not clobber Esc-opened dash");
    assert!(!ui.state.room.session_enter_active);
}

#[test]
fn first_live_frame_auto_closes_enter_owned_dash() {
    let mut ui = SystemUi::new();
    ui.state.begin_session_enter("Joining…");
    ui.state.open = true;

    let close_dash = ui.state.room.session_enter_close_dash_on_live;
    ui.state.end_session_enter();
    if close_dash {
        ui.state.open = false;
    }
    assert!(!ui.state.open);
    assert!(!ui.state.room.session_enter_active);
}

#[test]
fn worlds_list_tab_match_rejects_cross_tab_payload() {
    assert!(worlds_list_matches_hub_tab(false, false));
    assert!(worlds_list_matches_hub_tab(true, true));
    assert!(!worlds_list_matches_hub_tab(true, false));
    assert!(!worlds_list_matches_hub_tab(false, true));
}

#[test]
fn worlds_peer_refresh_sets_hub_tab_and_action() {
    let mut ui = SystemUi::new();
    let action = prepare_worlds_peer_ui(&mut ui, &WorldsPeerRequest::Refresh { mine_only: true });
    assert_eq!(action, Some(UiAction::WorldsRefresh));
    assert!(ui.state.room.worlds_mine_only);
    assert_eq!(ui.state.main_hub_tab, MainHubTab::Organizing);
}

#[test]
fn worlds_peer_join_guest_copies_selection() {
    let mut ui = SystemUi::new();
    ui.state.room.worlds_rooms = vec![(
        "room-1".into(),
        "public".into(),
        "joinable".into(),
        String::new(),
    )];
    let action = prepare_worlds_peer_ui(
        &mut ui,
        &WorldsPeerRequest::JoinGuest {
            room_id: "room-1".into(),
        },
    );
    assert_eq!(action, Some(UiAction::WorldsJoinGuest));
    assert_eq!(ui.state.room.worlds_selected.as_deref(), Some("room-1"));
}

#[test]
fn worlds_peer_kick_copies_target_sub() {
    let mut ui = SystemUi::new();
    let action = prepare_worlds_peer_ui(
        &mut ui,
        &WorldsPeerRequest::Kick {
            target_sub: " bad-sub ".into(),
        },
    );
    assert_eq!(action, Some(UiAction::RoomKick));
    assert_eq!(ui.state.room_kick_sub, "bad-sub");
}

#[test]
fn register_client_gate_requires_email() {
    use crate::system_ui::HomeField;
    let miss = register_client_gate("alice", "", "Password1", "2000-01-01");
    assert_eq!(miss, Some((HomeField::Email, "Email is required".into())));
    assert!(register_client_gate("alice", "a@b.c", "Password1", "2000-01-01").is_none());
}

#[test]
fn resolve_session_name_falls_back_to_default_when_blank() {
    assert_eq!(
        resolve_session_name(""),
        crate::system_ui::DEFAULT_SESSION_NAME
    );
    assert_eq!(
        resolve_session_name("   \t  "),
        crate::system_ui::DEFAULT_SESSION_NAME
    );
    assert_eq!(resolve_session_name("  My World  "), "My World");
    let long = "あ".repeat(crate::system_ui::SESSION_NAME_MAX + 5);
    assert_eq!(
        resolve_session_name(&long).chars().count(),
        crate::system_ui::SESSION_NAME_MAX
    );
}

#[test]
fn poll_affiliation_job_guards_epoch_user_id_clear_and_failure_fallback() {
    use super::affiliation_fetch::{clear_affiliation, poll_affiliation_job, AffiliationJob};
    use crate::api::auth::{AffiliationState, MeAffiliation, OperatorIdentity};
    use crate::scene::SharedState;
    use std::sync::mpsc;

    let shared = SharedState::new_for_test();
    let mut ui = SystemUi::new();
    let epoch1 = shared.bump_auth_work_epoch();
    if let Ok(mut gate) = shared.auth.lock() {
        gate.user_id = Some("44444444-4444-4444-8444-444444444444".into());
    }

    // Matching epoch + user_id applies Confirmed.
    let (tx, rx) = mpsc::channel();
    let mut job = Some(AffiliationJob {
        epoch: epoch1,
        expected_user_id: "44444444-4444-4444-8444-444444444444".into(),
        auth_url: "http://127.0.0.1:4000".into(),
        rx,
    });
    let _ = tx.send(Ok(MeAffiliation {
        user_id: "44444444-4444-4444-8444-444444444444".into(),
        username: "alice".into(),
        operator: OperatorIdentity::new(
            "11111111-1111-4111-8111-111111111111",
            "FRICK Lab A",
            "a.example",
        ),
    }));
    poll_affiliation_job(&mut ui, &shared, &mut job);
    assert!(matches!(
        ui.state.connection.home_affiliation,
        AffiliationState::Confirmed(_)
    ));

    // Clear on logout / operator switch resets immediately.
    clear_affiliation(&mut ui, &mut job);
    assert_eq!(
        ui.state.connection.home_affiliation,
        AffiliationState::Pending
    );

    // Late response from old epoch is dropped and never restores prior affiliation.
    let (tx_stale, rx_stale) = mpsc::channel();
    let mut stale_job = Some(AffiliationJob {
        epoch: epoch1,
        expected_user_id: "44444444-4444-4444-8444-444444444444".into(),
        auth_url: "http://127.0.0.1:4000".into(),
        rx: rx_stale,
    });
    let epoch2 = shared.bump_auth_work_epoch();
    let _ = tx_stale.send(Ok(MeAffiliation {
        user_id: "44444444-4444-4444-8444-444444444444".into(),
        username: "alice".into(),
        operator: OperatorIdentity::new(
            "11111111-1111-4111-8111-111111111111",
            "FRICK Lab A",
            "a.example",
        ),
    }));
    poll_affiliation_job(&mut ui, &shared, &mut stale_job);
    assert_eq!(
        ui.state.connection.home_affiliation,
        AffiliationState::Pending
    );

    // Fetch failure on current epoch falls back to Unconfirmed with endpoint.
    let (tx_err, rx_err) = mpsc::channel();
    let mut err_job = Some(AffiliationJob {
        epoch: epoch2,
        expected_user_id: "44444444-4444-4444-8444-444444444444".into(),
        auth_url: "http://127.0.0.1:4000".into(),
        rx: rx_err,
    });
    let _ = tx_err.send(Err(()));
    poll_affiliation_job(&mut ui, &shared, &mut err_job);
    assert_eq!(
        ui.state.connection.home_affiliation,
        AffiliationState::Unconfirmed {
            endpoint: "http://127.0.0.1:4000".into()
        }
    );
}
