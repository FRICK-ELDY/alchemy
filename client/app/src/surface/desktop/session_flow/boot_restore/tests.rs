//! Desktop UI polling tests for async boot Remember Me restore (s-974).

use std::sync::Arc;

use super::{
    cancel_boot_restore_for_manual_action, poll_boot_restore_with_vault, CHECKING_SIGN_IN_STATUS,
};
use crate::api::auth::{AffiliationState, AuthSession, AuthUser};
use crate::api::operator::{
    BootRestoreEvaluation, BootRestoreMismatchHalt, OperatorFailureKind, PreConnectCategory,
    PreConnectDecision, PreConnectFailure, PreConnectMismatch, PreConnectNotice,
    PreConnectUnconfirmed,
};
use crate::api::refresh_vault::MemoryRefreshVault;
use crate::prefs::operator::{
    load, load_refresh_secret, persist_remember_me_for_binding, prefs_env_lock_for_tests, save,
    Endpoints, OnboardingPrefs,
};
use crate::scene::SharedState;
use crate::surface::desktop::job::arm_auth_job;
use crate::system_ui::{HomeField, MainHubTab, OnboardingShell, SystemUi};

const OP_A: &str = "11111111-1111-4111-8111-111111111111";
const OP_B: &str = "22222222-2222-4222-8222-222222222222";

fn sample_session(username: &str, refresh: &str) -> AuthSession {
    AuthSession {
        access_token: format!("acc-{username}"),
        refresh_token: Some(refresh.to_string()),
        token_type: "Bearer".into(),
        expires_in: 900,
        user: AuthUser {
            user_id: format!("uid-{username}"),
            username: username.to_string(),
            email: format!("{username}@a.example"),
            email_verified: true,
        },
    }
}

fn restored_eval(username: &str, rt: &str) -> BootRestoreEvaluation {
    BootRestoreEvaluation::Restored {
        session: sample_session(username, rt),
        rotated_refresh: rt.into(),
        expected_operator_id: Some(OP_A.into()),
        decision: PreConnectDecision::Verified {
            operator: crate::api::auth::OperatorIdentity {
                operator_id: OP_A.into(),
                display_name: "Lab A".into(),
                handle_domain: "a.example".into(),
            },
        },
    }
}

fn arm_complete_poll(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_url: &str,
    world_url: &str,
    vault: &MemoryRefreshVault,
    eval: BootRestoreEvaluation,
) {
    let epoch = shared.auth_work_epoch();
    let gate_gen = shared.assets_operator_gate_gen();
    let gen = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        shared.get_assets_url(),
        gate_gen,
        epoch,
        eval,
    );
    let mut auth_job = None;
    let mut affiliation_job = None;
    poll_boot_restore_with_vault(ui, shared, &mut auth_job, &mut affiliation_job, vault);
}

fn setup_shared_and_prefs(
    auth_url: &str,
    world_url: &str,
    vault: &MemoryRefreshVault,
) -> Arc<SharedState> {
    let mut prefs = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.to_string(),
        world_url: world_url.to_string(),
        ..Default::default()
    };
    prefs.reconcile_observed_operator(auth_url, OP_A, "a.example");
    save(&prefs);
    let ok =
        persist_remember_me_for_binding(auth_url, Some(OP_A), "alice", "rt-initial", vault, |_| {});
    assert!(ok, "seed remember-me vault");

    let shared = Arc::new(SharedState::new_for_test());
    shared.apply_endpoints(&Endpoints {
        auth_url: auth_url.to_string(),
        world_url: world_url.to_string(),
        assets_url: "https://assets.example".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    shared
}

struct PrefsDirGuard {
    prev: Option<std::ffi::OsString>,
    dir: std::path::PathBuf,
    saved_env: [(&'static str, Option<String>); 4],
}

impl PrefsDirGuard {
    fn enter(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("alchemy_s974_ui_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let prev = std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR");
        let saved_env = [
            ("AUTH_URL", std::env::var("AUTH_URL").ok()),
            ("WORLD_URL", std::env::var("WORLD_URL").ok()),
            ("ASSETS_URL", std::env::var("ASSETS_URL").ok()),
            ("ZENOH_CONNECT", std::env::var("ZENOH_CONNECT").ok()),
        ];
        std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);
        Self {
            prev,
            dir,
            saved_env,
        }
    }
}

impl Drop for PrefsDirGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", v),
            None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
        }
        for (k, v) in &self.saved_env {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn async_restore_success_transitions_to_main_hub_without_auto_join() {
    let _env_lock = prefs_env_lock_for_tests();
    let _prefs_guard = PrefsDirGuard::enter("restore_ok");

    let auth_url = "https://auth-ui.example";
    let world_url = "https://world-ui.example";
    let vault = MemoryRefreshVault::default();
    let shared = setup_shared_and_prefs(auth_url, world_url, &vault);

    let mut ui = SystemUi::new();
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();
    arm_complete_poll(
        &mut ui,
        &shared,
        auth_url,
        world_url,
        &vault,
        restored_eval("alice", "rt-rotated"),
    );

    assert_eq!(ui.state.connection.shell, OnboardingShell::MainHub);
    assert_eq!(ui.state.main_hub_tab, MainHubTab::Participation);
    assert_eq!(
        ui.state.connection.home_logged_in_as.as_deref(),
        Some("alice")
    );
    assert!(
        !ui.state.room.worlds_in_room,
        "boot restore must never auto-join a room"
    );
    let authed = shared
        .auth
        .lock()
        .ok()
        .is_some_and(|g| g.is_authenticated() && g.username.as_deref() == Some("alice"));
    assert!(authed, "AuthGate must be populated after restore");
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-rotated")
    );
}

#[test]
fn manual_input_cancels_in_flight_and_completed_pending_restore_without_hijack() {
    let _env_lock = prefs_env_lock_for_tests();
    let _prefs_guard = PrefsDirGuard::enter("manual_input");

    let auth_url = "https://auth-manual.example";
    let world_url = "https://world-manual.example";
    let vault = MemoryRefreshVault::default();
    let shared = setup_shared_and_prefs(auth_url, world_url, &vault);

    let mut ui = SystemUi::new();
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();
    let mut auth_job = None;
    let mut affiliation_job = None;

    // Case A: User cancels while restore is still in flight.
    let epoch = shared.auth_work_epoch();
    let gen = shared.boot_restore.arm();
    assert!(shared.boot_restore_active());

    cancel_boot_restore_for_manual_action(&mut ui, &shared);
    ui.state.connection.home_identifier = "bob".into();
    assert_eq!(ui.state.connection.home_status, "Sign in to continue");
    assert!(!shared.boot_restore_active());

    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        shared.get_assets_url(),
        shared.assets_operator_gate_gen(),
        epoch,
        restored_eval("alice", "rt-late"),
    );
    poll_boot_restore_with_vault(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
    );

    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.home_identifier, "bob");
    assert!(ui.state.connection.home_logged_in_as.is_none());

    // Case B (TOCTOU window): Worker already called complete() (in_flight == false,
    // pending == Some(Restored)) before the user types and before poll_boot_restore runs.
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();
    let gen2 = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen2,
        auth_url.into(),
        world_url.into(),
        shared.get_assets_url(),
        shared.assets_operator_gate_gen(),
        epoch,
        restored_eval("alice", "rt-late-pending"),
    );
    assert!(!shared.boot_restore_in_flight());
    assert!(shared.boot_restore_active());

    cancel_boot_restore_for_manual_action(&mut ui, &shared);
    assert!(!shared.boot_restore_active());
    assert_eq!(ui.state.connection.home_status, "Sign in to continue");

    poll_boot_restore_with_vault(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.home_logged_in_as.is_none());
    let authed = shared
        .auth
        .lock()
        .ok()
        .is_some_and(|g| g.is_authenticated());
    assert!(
        !authed,
        "cancelled pending restore must not mutate AuthGate"
    );
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial"),
        "cancelled restore must not overwrite vault"
    );
}

#[test]
fn manual_login_and_endpoint_switch_reject_late_restore_and_preserve_state() {
    let _env_lock = prefs_env_lock_for_tests();
    let _prefs_guard = PrefsDirGuard::enter("races");

    let auth_url = "https://auth-race.example";
    let world_url = "https://world-race.example";
    let vault = MemoryRefreshVault::default();
    let shared = setup_shared_and_prefs(auth_url, world_url, &vault);

    let mut ui = SystemUi::new();
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();
    let mut auth_job = None;
    let mut affiliation_job = None;

    // Case 1: Manual login starts (`arm_auth_job`) before restore finishes.
    let epoch = shared.auth_work_epoch();
    let gen = shared.boot_restore.arm();
    let (_tx, rx) = std::sync::mpsc::channel();
    let _ = arm_auth_job(&shared, &mut auth_job, rx);
    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        shared.get_assets_url(),
        shared.assets_operator_gate_gen(),
        epoch,
        restored_eval("alice", "rt-late"),
    );
    poll_boot_restore_with_vault(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.home_logged_in_as.is_none());
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial")
    );
    auth_job = None;

    // Case 2: Endpoint switches to B before restore for A finishes.
    let epoch = shared.auth_work_epoch();
    let gen = shared.boot_restore.arm();
    shared.apply_endpoints(&Endpoints {
        auth_url: "https://auth-other.example".into(),
        world_url: "https://world-other.example".into(),
        assets_url: "https://assets-other.example".into(),
        zenoh_connect: "tcp/127.0.0.1:7448".into(),
    });
    shared.boot_restore.complete(
        gen,
        auth_url.into(),
        world_url.into(),
        "https://assets.example".into(),
        shared.assets_operator_gate_gen(),
        epoch,
        restored_eval("alice", "rt-late-2"),
    );
    poll_boot_restore_with_vault(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        &vault,
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.home_logged_in_as.is_none());
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial")
    );
}

#[test]
fn blocked_unconfirmed_failure_mismatch_vault_empty_and_refresh_failed_update_ui() {
    let _env_lock = prefs_env_lock_for_tests();
    let _prefs_guard = PrefsDirGuard::enter("blocked");

    let auth_url = "https://auth-blk.example";
    let world_url = "https://world-blk.example";
    let vault = MemoryRefreshVault::default();
    let shared = setup_shared_and_prefs(auth_url, world_url, &vault);

    let mut ui = SystemUi::new();
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();

    // 1. Failure keeps vault secret and surfaces failure line.
    arm_complete_poll(
        &mut ui,
        &shared,
        auth_url,
        world_url,
        &vault,
        BootRestoreEvaluation::Blocked {
            decision: PreConnectDecision::Failure(PreConnectFailure {
                service: "auth",
                kind: OperatorFailureKind::Timeout,
            }),
            notice: PreConnectNotice {
                category: PreConnectCategory::Failure,
                status_line: "Service unavailable (auth timeout)".into(),
                affiliation_override: None,
            },
            mismatch_halt: None,
        },
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui
        .state
        .connection
        .home_status
        .contains("Service unavailable"));
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial")
    );

    // 2. Unconfirmed keeps vault secret and surfaces unconfirmed line.
    arm_complete_poll(
        &mut ui,
        &shared,
        auth_url,
        world_url,
        &vault,
        BootRestoreEvaluation::Blocked {
            decision: PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
                service: "auth",
            }),
            notice: PreConnectNotice {
                category: PreConnectCategory::Unconfirmed,
                status_line: "Operator unconfirmed - sign in manually".into(),
                affiliation_override: None,
            },
            mismatch_halt: None,
        },
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui
        .state
        .connection
        .home_status
        .contains("Operator unconfirmed"));
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial")
    );

    // 3. VaultEmpty scrubs stale key pointer and resets status from Checking sign-in...
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();
    arm_complete_poll(
        &mut ui,
        &shared,
        auth_url,
        world_url,
        &vault,
        BootRestoreEvaluation::VaultEmpty,
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.home_status, "Sign in to continue");
    assert!(load().refresh_vault_key.is_none());

    // 4. RefreshFailed clears binding and resets status from Checking sign-in...
    let _ = setup_shared_and_prefs(auth_url, world_url, &vault);
    ui.state.connection.home_status = CHECKING_SIGN_IN_STATUS.into();
    arm_complete_poll(
        &mut ui,
        &shared,
        auth_url,
        world_url,
        &vault,
        BootRestoreEvaluation::RefreshFailed(anyhow::anyhow!("HTTP 401 refresh expired")),
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert_eq!(ui.state.connection.home_status, "Sign in to continue");
    assert!(load_refresh_secret(&load(), &vault).is_none());

    // 5. SavedOperatorDisagree halts auto-resend, clears focus, and moves to Step1Operator.
    let _ = setup_shared_and_prefs(auth_url, world_url, &vault);
    ui.state.connection.home_focus = Some(HomeField::Identifier);
    ui.state.connection.field_select_all = true;
    arm_complete_poll(
        &mut ui,
        &shared,
        auth_url,
        world_url,
        &vault,
        BootRestoreEvaluation::Blocked {
            decision: PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
                expected_operator_id: OP_A.into(),
                observed_operator_id: OP_B.into(),
                observed_display_name: "Lab B".into(),
                observed_handle_domain: "b.example".into(),
            }),
            notice: PreConnectNotice {
                category: PreConnectCategory::Mismatch,
                status_line: "Operator ID mismatch - auto sign-in halted; confirm or reset".into(),
                affiliation_override: Some(AffiliationState::OperatorMismatch {
                    endpoint: auth_url.into(),
                    expected_operator_id: OP_A.into(),
                    observed_operator_id: OP_B.into(),
                    observed_display_name: "Lab B".into(),
                    observed_handle_domain: "b.example".into(),
                }),
            },
            mismatch_halt: Some(BootRestoreMismatchHalt {
                expected_operator_id: OP_A.into(),
                observed_operator_id: OP_B.into(),
                observed_handle_domain: "b.example".into(),
            }),
        },
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(ui.state.connection.home_focus.is_none());
    assert!(!ui.state.connection.field_select_all);
    assert!(matches!(
        ui.state.connection.home_affiliation,
        AffiliationState::OperatorMismatch { .. }
    ));
    assert!(load().is_auto_resend_blocked_for(auth_url));
    assert!(load_refresh_secret(&load(), &vault).is_none());
}
