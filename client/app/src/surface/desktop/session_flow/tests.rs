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
    ui.state.room.worlds_rooms = vec![crate::system_ui::WorldsCatalogRow::new(
        "room-1", "public", "joinable", "",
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

#[test]
fn s965_a_to_b_to_a_switch_logout_and_same_room_name_leave_zero_residual_state() {
    use super::affiliation_fetch::apply_affiliation_with_isolation;
    use super::leave_rejoin::apply_operator_endpoints;
    use super::logout::{auth_logout, reset_operator_mismatch};
    use super::room_bind::RoomBindDefer;
    use crate::api::auth::{
        AffiliatedMember, AffiliationBadge, AffiliationState, AuthSession, AuthUser, MemberId,
        OperatorIdentity,
    };
    use crate::api::refresh_vault::MemoryRefreshVault;
    use crate::prefs::content_rating::{AgeTier, ContentRating};
    use crate::prefs::operator::{self, OperatorKind};
    use crate::scene::SharedState;
    use crate::voice::control::SilenceReason;
    use std::sync::Arc;

    struct TempPrefsEnv {
        dir: std::path::PathBuf,
        prev: Option<std::ffi::OsString>,
    }
    impl Drop for TempPrefsEnv {
        fn drop(&mut self) {
            match self.prev.take() {
                Some(v) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", v),
                None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    let _env = operator::prefs_env_lock_for_tests();
    let dir = std::env::temp_dir().join(format!(
        "alchemy_s965_session_flow_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(err) = std::fs::create_dir_all(&dir) {
        panic!("create temp dir: {err}");
    }
    let _guard = TempPrefsEnv {
        prev: std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR"),
        dir: dir.clone(),
    };
    std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh: Option<zenoh::Session> = None;
    let mut auth_job = None;
    let mut session = super::SessionAsync::start();
    let vault = MemoryRefreshVault::new();

    // 1. Connect to Operator A and populate profile, same-named room, inventory, permissions, voice.
    let ep_a = operator::expand_custom("https://a.example");
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://a.example".into();
    ui.state.set_custom_endpoints(&ep_a);
    apply_operator_endpoints(&mut ui, &shared, &mut zenoh, &mut session);

    if let Ok(mut gate) = shared.auth.lock() {
        gate.apply_auth_session(AuthSession {
            access_token: "tok-a".into(),
            token_type: "bearer".into(),
            expires_in: 900,
            refresh_token: Some("rt-a".into()),
            user: AuthUser {
                user_id: "44444444-4444-4444-8444-444444444444".into(),
                username: "alice".into(),
                email: "alice@a.example".into(),
                email_verified: true,
            },
        });
        gate.set_room_owner_sub(Some("owner-in-a".into()));
    }
    let _ = operator::persist_remember_me_for_binding(
        &ep_a.auth_url,
        None,
        "alice",
        "rt-a",
        &vault,
        |_| {},
    );
    let Some(op_a) = OperatorIdentity::new("op-a", "FRICK Lab A", "a.example") else {
        panic!("valid op_a");
    };
    let Some(mid_a) = MemberId::new("op-a", "44444444-4444-4444-8444-444444444444") else {
        panic!("valid mid_a");
    };
    apply_affiliation_with_isolation(
        &mut ui,
        &shared,
        &ep_a.auth_url,
        AffiliationState::Confirmed(AffiliatedMember {
            member_id: mid_a,
            username: "alice".into(),
            operator: op_a,
            badge: AffiliationBadge::Lab,
        }),
        &vault,
    );
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.home_room_id = "shared-lobby".into();
    ui.state.room.worlds_rooms = vec![crate::system_ui::WorldsCatalogRow::new(
        "shared-lobby",
        "public",
        "owner",
        "owner-in-a",
    )];
    ui.state.room.worlds_selected = Some("shared-lobby".into());
    ui.state.inventory_nodes = vec![("node-a".into(), "blob".into(), "AssetA".into())];
    ui.state.room.viewer_age_tier = AgeTier::Adult;
    ui.state.room.home_content_rating = ContentRating::AdultSocial;
    shared.voice.control.silence("peer-a", SilenceReason::Muted);
    shared
        .voice
        .control
        .silence("peer-a", SilenceReason::Blocked);

    // 2. Switch A → B: all A-scoped runtime caches must be cleared cleanly.
    let ep_b = operator::expand_custom("https://b.example");
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://b.example".into();
    ui.state.set_custom_endpoints(&ep_b);
    apply_operator_endpoints(&mut ui, &shared, &mut zenoh, &mut session);

    assert!(ui.state.connection.home_logged_in_as.is_none());
    assert_eq!(
        ui.state.connection.home_affiliation,
        AffiliationState::Pending
    );
    assert!(ui.state.room.worlds_rooms.is_empty());
    assert!(ui.state.room.worlds_selected.is_none());
    assert!(ui.state.room.home_room_id.is_empty());
    assert!(ui.state.inventory_nodes.is_empty());
    assert_eq!(ui.state.room.viewer_age_tier, AgeTier::Minor);
    assert_eq!(ui.state.room.home_content_rating, ContentRating::AllAges);
    assert!(!shared.voice.control.peer_explicit("peer-a").muted);
    assert!(!shared.voice.control.peer_explicit("peer-a").blocked);
    if let Ok(gate) = shared.auth.lock() {
        assert!(gate.access_token.is_none());
        assert!(gate.room_owner_sub.is_none());
    }
    // Same-named room in B starts with zero A metadata.
    ui.state.room.home_room_id = "shared-lobby".into();
    ui.state.room.worlds_rooms = vec![crate::system_ui::WorldsCatalogRow::new(
        "shared-lobby",
        "public",
        "guest",
        "owner-in-b",
    )];

    // 3. Switch B → A: B's same-named room cache is gone and A's saved operator_id returns.
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://a.example".into();
    ui.state.set_custom_endpoints(&ep_a);
    apply_operator_endpoints(&mut ui, &shared, &mut zenoh, &mut session);

    assert!(ui.state.room.worlds_rooms.is_empty());
    assert!(ui.state.room.home_room_id.is_empty());
    assert_eq!(
        operator::load().expected_operator_id_for_auth_url(&ep_a.auth_url),
        Some("op-a")
    );

    // 4. Same URL A now serves a different operator_id ("op-impostor") → post-hoc mismatch halt.
    if let Ok(mut gate) = shared.auth.lock() {
        gate.apply_auth_session(AuthSession {
            access_token: "tok-impostor".into(),
            token_type: "bearer".into(),
            expires_in: 900,
            refresh_token: Some("rt-impostor".into()),
            user: AuthUser {
                user_id: "44444444-4444-4444-8444-444444444444".into(),
                username: "alice".into(),
                email: "alice@a.example".into(),
                email_verified: true,
            },
        });
    }
    let _ = operator::persist_remember_me_for_binding(
        &ep_a.auth_url,
        Some("op-a"),
        "alice",
        "rt-impostor",
        &vault,
        |_| {},
    );
    let Some(op_x) = OperatorIdentity::new("op-impostor", "FRICK Lab A", "a.example") else {
        panic!("valid op_x");
    };
    let Some(mid_x) = MemberId::new("op-impostor", "44444444-4444-4444-8444-444444444444") else {
        panic!("valid mid_x");
    };
    let epoch_before_mismatch = shared.auth_work_epoch();
    apply_affiliation_with_isolation(
        &mut ui,
        &shared,
        &ep_a.auth_url,
        AffiliationState::Confirmed(AffiliatedMember {
            member_id: mid_x,
            username: "alice".into(),
            operator: op_x,
            badge: AffiliationBadge::Lab,
        }),
        &vault,
    );
    assert!(ui.state.connection.home_affiliation.is_operator_mismatch());
    assert!(ui.state.connection.home_logged_in_as.is_none());
    assert_ne!(
        shared.auth_work_epoch(),
        epoch_before_mismatch,
        "mismatch must bump auth_work_epoch so in-flight catalog / refresh jobs are discarded"
    );
    if let Ok(gate) = shared.auth.lock() {
        assert!(gate.access_token.is_none());
        assert!(gate.refresh_token.is_none());
        assert!(gate.access_deadline.is_none());
    }
    let halted_prefs = operator::load();
    assert!(halted_prefs.is_auto_resend_blocked_for(&ep_a.auth_url));
    assert!(!halted_prefs.can_auto_restore_for(&ep_a.auth_url, operator::now_unix_secs()));
    assert!(operator::load_refresh_secret(&halted_prefs, &vault).is_none());

    // 5. Normal logout while halted must keep the OperatorMismatch banner visible on Step1.
    let mut pending = None;
    let mut painted = false;
    auth_logout(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        &mut session,
    );
    assert!(ui.state.connection.home_affiliation.is_operator_mismatch());
    assert!(ui.state.connection.home_logged_in_as.is_none());

    // 6. Explicit reset (also used by XR PresentationGate) clears mismatch halt + binding.
    reset_operator_mismatch(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        &mut session,
    );
    assert!(!operator::load().is_auto_resend_blocked_for(&ep_a.auth_url));
    assert_eq!(
        operator::load().expected_operator_id_for_auth_url(&ep_a.auth_url),
        None
    );
    assert_eq!(
        ui.state.connection.home_affiliation,
        AffiliationState::Pending
    );
    assert!(ui.state.room.worlds_rooms.is_empty());
    assert!(ui.state.inventory_nodes.is_empty());
}

#[test]
fn login_and_register_ok_clear_gateway_prefs_modal_state() {
    use super::auth_poll::apply_auth_outcome;
    use super::room_bind::RoomBindDefer;
    use crate::prefs::operator::{prefs_env_lock_for_tests, Endpoints};
    use crate::scene::SharedState;
    use crate::surface::desktop::job::AuthJobOutcome;
    use std::sync::Arc;

    struct EnvGuard {
        prev: Option<std::ffi::OsString>,
        dir: std::path::PathBuf,
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(val) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", val),
                None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    let _lock = prefs_env_lock_for_tests();
    let dir = std::env::temp_dir().join(format!("alchemy_s1017_auth_ok_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let prev = std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR");
    std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);
    let _guard = EnvGuard { prev, dir };

    let shared = Arc::new(SharedState::new_for_test());
    shared.apply_endpoints(&Endpoints {
        auth_url: "https://auth.s1017.example".into(),
        world_url: "https://world.s1017.example".into(),
        assets_url: "https://assets.s1017.example".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });

    for outcome in [
        AuthJobOutcome::LoginOk {
            username: "alice".into(),
        },
        AuthJobOutcome::RegisterOk {
            username: "bob".into(),
            email_verified: true,
        },
    ] {
        let mut ui = SystemUi::new();
        ui.set_canvas_size(1280, 720);
        ui.state.open = true;
        ui.state.connection.shell = OnboardingShell::Step2Auth;
        ui.rebuild();

        let [x, y, w, h] = ui
            .page_overlay()
            .and_then(|layer| {
                layer
                    .hits
                    .iter()
                    .rev()
                    .find(|h| h.widget == crate::system_ui::WidgetId::GatewayPrefsOpen)
                    .map(|h| h.rect)
            })
            .unwrap_or_else(|| panic!("Step2Auth must expose GatewayPrefsOpen"));
        let _ = ui.on_click(x + w * 0.5, y + h * 0.5);
        assert!(ui.state.gateway_prefs_open);
        assert!(ui.state.gateway_prefs_focus.is_some());
        assert!(ui.state.gateway_prefs_return_focus.is_some());

        let mut pending = None;
        let mut painted = false;
        apply_auth_outcome(
            &mut ui,
            &shared,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
            outcome,
        );
        assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
        assert!(!ui.state.gateway_prefs_open);
        assert_eq!(ui.state.gateway_prefs_focus, None);
        assert_eq!(ui.state.gateway_prefs_return_focus, None);
    }
}

#[test]
fn poll_applies_current_bind_and_discards_stale_bind_after_cancel() {
    use super::room_bind::{PendingRoomBind, RoomBindDefer};
    use super::session_poll::poll_session_worker;
    use super::session_worker::{SessionAsync, SessionOutcome};
    use crate::scene::SharedState;
    use std::sync::Arc;

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();

    session.pending_bind = Some(PendingRoomBind::join_ok_for_test());
    session.bind_in_flight = true;
    session.inject_outcome(SessionOutcome::Bind {
        gen: session.gen,
        zenoh: None,
        result: Ok(()),
    });
    let effect = poll_session_worker(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        &mut session,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
    );
    assert!(effect.bind_finished);
    assert!(ui.state.room.worlds_in_room);
    assert!(!session.bind_in_flight);

    ui.state.room.worlds_in_room = false;
    let stale_gen = session.gen;
    session.invalidate();
    session.pending_bind = Some(PendingRoomBind::join_ok_for_test());
    session.bind_in_flight = true;
    session.inject_outcome(SessionOutcome::Bind {
        gen: stale_gen,
        zenoh: None,
        result: Ok(()),
    });
    let stale = poll_session_worker(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        &mut session,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
    );
    assert!(!stale.bind_finished);
    assert!(
        !ui.state.room.worlds_in_room,
        "cancelled bind must not revive the room session"
    );
    assert!(zenoh.is_none());
}

#[test]
fn stale_bind_with_deferred_leave_queues_worker_leave() {
    use super::room_bind::RoomBindDefer;
    use super::session_poll::poll_session_worker;
    use super::session_worker::{SessionAsync, SessionOutcome};
    use crate::scene::SharedState;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();

    session.bind_in_flight = true;
    let stale_gen = session.gen;
    session.invalidate();
    session.defer_leave = true;
    session.leave_in_flight = true;
    session.inject_outcome(SessionOutcome::Bind {
        gen: stale_gen,
        zenoh: None,
        result: Ok(()),
    });
    let _ = poll_session_worker(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        &mut session,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
    );
    assert!(!session.bind_in_flight);
    assert!(!session.defer_leave);
    assert!(
        session.leave_in_flight,
        "deferred Leave must be queued after the stale bind returns"
    );

    let start = Instant::now();
    while session.leave_in_flight && start.elapsed() < Duration::from_secs(2) {
        let _ = poll_session_worker(
            &mut ui,
            &shared,
            &mut zenoh,
            &mut auth_job,
            &mut session,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !session.leave_in_flight,
        "queued Leave must finish on the session worker"
    );
    assert!(!ui.state.room.worlds_in_room);
}

#[test]
fn worlds_leave_during_enter_leave_clears_resume() {
    use super::leave_rejoin::worlds_leave;
    use super::room_bind::RoomBindDefer;
    use super::session_worker::{ResumeEnter, SessionAsync};
    use crate::scene::SharedState;
    use std::sync::Arc;

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.leave_in_flight = true;
    session.resume_enter = Some(ResumeEnter::Join);
    ui.state.room.worlds_in_room = true;

    worlds_leave(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        &mut session,
    );
    assert_eq!(session.resume_enter, None);
    assert!(session.leave_in_flight);
    assert!(!ui.state.room.worlds_in_room);
    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
}

#[test]
fn room_kick_rejected_while_leave_in_flight() {
    use super::leave_rejoin::room_kick;
    use super::session_worker::SessionAsync;
    use crate::scene::SharedState;
    use std::sync::Arc;

    let shared = Arc::new(SharedState::new_for_test());
    if let Ok(mut gate) = shared.auth.lock() {
        gate.access_token = Some("tok".into());
    }
    shared.set_room_id(std::sync::Arc::<str>::from("room-1"));
    let mut ui = SystemUi::new();
    ui.state.room_kick_sub = "bob".into();
    let mut session = SessionAsync::start();
    session.leave_in_flight = true;

    room_kick(&mut ui, &shared, &mut session);
    assert!(
        !session.kick_in_flight,
        "Kick must not queue while Leave teardown is in flight"
    );

    session.leave_in_flight = false;
    session.bind_in_flight = true;
    room_kick(&mut ui, &shared, &mut session);
    assert!(
        !session.kick_in_flight,
        "Kick must not queue while Bind is in flight"
    );

    session.bind_in_flight = false;
    session.rejoin_in_flight = true;
    room_kick(&mut ui, &shared, &mut session);
    assert!(
        !session.kick_in_flight,
        "Kick must not queue while Rejoin is in flight"
    );
}

#[test]
fn pending_bind_waits_while_kick_in_flight() {
    use super::session_worker::SessionAsync;

    let mut session = SessionAsync::start();
    session.kick_in_flight = true;
    assert!(
        session.busy_for_new_session_op(),
        "deferred bind poll uses busy_for_new_session_op, which includes Kick"
    );
}

#[test]
fn deferred_leave_resumes_after_stale_close_zenoh() {
    use super::leave_rejoin::worlds_leave;
    use super::room_bind::RoomBindDefer;
    use super::session_poll::poll_session_worker;
    use super::session_worker::{SessionAsync, SessionOutcome};
    use crate::scene::SharedState;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.close_in_flight = true;
    ui.state.room.worlds_in_room = true;

    worlds_leave(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        &mut session,
    );
    assert!(session.defer_leave);
    assert!(session.leave_in_flight);

    session.inject_outcome(SessionOutcome::CloseZenoh {
        gen: session.gen.wrapping_sub(1),
    });
    let _ = poll_session_worker(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        &mut session,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
    );
    assert!(!session.close_in_flight);
    assert!(!session.defer_leave);
    assert!(
        session.leave_in_flight,
        "Leave deferred behind CloseZenoh must be queued after close finishes"
    );

    let start = Instant::now();
    while session.leave_in_flight && start.elapsed() < Duration::from_secs(2) {
        let _ = poll_session_worker(
            &mut ui,
            &shared,
            &mut zenoh,
            &mut auth_job,
            &mut session,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!session.leave_in_flight);
}

#[test]
fn worlds_rejoin_during_kick_does_not_advance_generation() {
    use super::leave_rejoin::worlds_rejoin;
    use super::room_bind::RoomBindDefer;
    use super::session_worker::SessionAsync;
    use crate::scene::SharedState;
    use std::sync::Arc;

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.kick_in_flight = true;
    let gen = session.gen;

    worlds_rejoin(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        &mut session,
    );
    assert_eq!(
        session.gen, gen,
        "Rejoin during Kick must not bump generation"
    );
    assert!(!session.rejoin_in_flight);
    assert!(session.kick_in_flight);
}

#[test]
fn kick_success_during_leave_does_not_set_key_stale() {
    use super::room_bind::RoomBindDefer;
    use super::session_poll::poll_session_worker;
    use super::session_worker::{SessionAsync, SessionOutcome};
    use crate::scene::SharedState;
    use std::sync::Arc;

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.kick_in_flight = true;
    session.defer_leave = true;
    session.leave_in_flight = true;
    session.inject_outcome(SessionOutcome::Kick {
        gen: session.gen,
        target: "bob".into(),
        result: Ok(()),
    });
    let _ = poll_session_worker(
        &mut ui,
        &shared,
        &mut zenoh,
        &mut auth_job,
        &mut session,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
    );
    assert!(
        !shared.key_stale(),
        "Kick during Leave must not surface reconnect / KeyStale"
    );
}

#[test]
fn exit_teardown_completes_without_blocking_recv() {
    use super::room_bind::RoomBindDefer;
    use super::session_exit::{exit_teardown_complete, teardown_session_for_exit};
    use super::session_poll::poll_session_worker;
    use super::session_worker::SessionAsync;
    use crate::scene::SharedState;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();

    teardown_session_for_exit(&shared, &mut zenoh, &mut session);
    teardown_session_for_exit(&shared, &mut zenoh, &mut session);
    assert!(session.exit_teardown_started);

    let start = Instant::now();
    while !exit_teardown_complete(&session) && start.elapsed() < Duration::from_secs(2) {
        let _ = poll_session_worker(
            &mut ui,
            &shared,
            &mut zenoh,
            &mut auth_job,
            &mut session,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        exit_teardown_complete(&session),
        "Exit Leave must finish via poll, not a UI recv wait"
    );
}

#[test]
fn exit_during_in_flight_leave_does_not_queue_second_leave() {
    use super::room_bind::RoomBindDefer;
    use super::session_exit::{exit_teardown_complete, teardown_session_for_exit};
    use super::session_poll::poll_session_worker;
    use super::session_worker::SessionAsync;
    use crate::scene::SharedState;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.leave_in_flight = true;
    let gen = session.gen;

    teardown_session_for_exit(&shared, &mut zenoh, &mut session);
    assert_eq!(session.gen, gen, "in-flight Leave must keep its generation");
    assert!(session.leave_in_flight);
    assert!(session.exit_leave_queued);

    session.inject_outcome(super::session_worker::SessionOutcome::Leave { gen });
    let start = Instant::now();
    while !exit_teardown_complete(&session) && start.elapsed() < Duration::from_secs(2) {
        let _ = poll_session_worker(
            &mut ui,
            &shared,
            &mut zenoh,
            &mut auth_job,
            &mut session,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(exit_teardown_complete(&session));
    assert!(!session.leave_in_flight);
}

#[test]
fn exit_during_close_zenoh_still_runs_leave() {
    use super::room_bind::RoomBindDefer;
    use super::session_exit::{exit_teardown_complete, teardown_session_for_exit};
    use super::session_poll::poll_session_worker;
    use super::session_worker::{SessionAsync, SessionOutcome};
    use crate::scene::SharedState;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.close_in_flight = true;
    let close_gen = session.gen;

    teardown_session_for_exit(&shared, &mut zenoh, &mut session);
    session.inject_outcome(SessionOutcome::CloseZenoh { gen: close_gen });

    let start = Instant::now();
    while !exit_teardown_complete(&session) && start.elapsed() < Duration::from_secs(2) {
        let _ = poll_session_worker(
            &mut ui,
            &shared,
            &mut zenoh,
            &mut auth_job,
            &mut session,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        exit_teardown_complete(&session),
        "Exit after CloseZenoh must still queue and finish Leave"
    );
}

#[test]
fn exit_during_deferred_leave_after_kick_still_completes() {
    use super::room_bind::RoomBindDefer;
    use super::session_exit::{exit_teardown_complete, teardown_session_for_exit};
    use super::session_poll::poll_session_worker;
    use super::session_worker::{SessionAsync, SessionOutcome};
    use crate::scene::SharedState;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh = None;
    let mut auth_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = SessionAsync::start();
    session.kick_in_flight = true;
    session.defer_leave = true;
    session.leave_in_flight = true;
    let kick_gen = session.gen;

    teardown_session_for_exit(&shared, &mut zenoh, &mut session);
    session.inject_outcome(SessionOutcome::Kick {
        gen: kick_gen,
        target: "bob".into(),
        result: Ok(()),
    });

    let start = Instant::now();
    while !exit_teardown_complete(&session) && start.elapsed() < Duration::from_secs(2) {
        let _ = poll_session_worker(
            &mut ui,
            &shared,
            &mut zenoh,
            &mut auth_job,
            &mut session,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        exit_teardown_complete(&session),
        "Exit during deferred Leave must still queue Leave after Kick finishes"
    );
}
