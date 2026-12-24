//! Unit and stalled-network tests for async boot Remember Me restore (s-974).

use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use super::*;
use crate::api::auth::{AuthSession, AuthUser, OperatorIdentity};
use crate::api::operator::{
    OperatorFailureKind, PreConnectCategory, PreConnectDecision, PreConnectFailure,
    PreConnectMismatch, PreConnectUnconfirmed,
};
use crate::api::refresh_vault::MemoryRefreshVault;
use crate::prefs::operator::{
    load, load_refresh_secret, persist_remember_me_for_binding, prefs_env_lock_for_tests, save,
    OnboardingPrefs,
};
use crate::scene::SharedState;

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
        decision: verified_op_a(),
    }
}

fn verified_op_a() -> PreConnectDecision {
    let Some(op) = OperatorIdentity::new(OP_A, "Lab A", "a.example") else {
        panic!("valid operator identity");
    };
    PreConnectDecision::Verified { operator: op }
}

fn setup_bound_prefs(
    auth_url: &str,
    world_url: &str,
    op_id: &str,
    vault: &MemoryRefreshVault,
) -> OnboardingPrefs {
    let mut prefs = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.to_string(),
        world_url: world_url.to_string(),
        ..Default::default()
    };
    prefs.reconcile_observed_operator(auth_url, op_id, "a.example");
    save(&prefs);
    let stored = persist_remember_me_for_binding(
        auth_url,
        Some(op_id),
        "alice",
        "rt-initial",
        vault,
        |_| {},
    );
    assert!(stored, "initial remember-me binding must store");
    load()
}

struct PrefsDirGuard {
    prev: Option<std::ffi::OsString>,
    dir: std::path::PathBuf,
}

impl PrefsDirGuard {
    fn enter(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("alchemy_s974_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let prev = std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR");
        std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);
        Self { prev, dir }
    }
}

impl Drop for PrefsDirGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", v),
            None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct EnvRestoreGuard {
    saved: [(&'static str, Option<String>); 7],
}

impl EnvRestoreGuard {
    fn capture() -> Self {
        Self {
            saved: [
                ("AUTH_URL", std::env::var("AUTH_URL").ok()),
                ("WORLD_URL", std::env::var("WORLD_URL").ok()),
                ("ASSETS_URL", std::env::var("ASSETS_URL").ok()),
                ("ZENOH_CONNECT", std::env::var("ZENOH_CONNECT").ok()),
                ("AUTH_USER", std::env::var("AUTH_USER").ok()),
                ("AUTH_PASSWORD", std::env::var("AUTH_PASSWORD").ok()),
                (
                    "ALCHEMY_AUTH_TOKEN",
                    std::env::var("ALCHEMY_AUTH_TOKEN").ok(),
                ),
            ],
        }
    }
}

impl Drop for EnvRestoreGuard {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

#[test]
fn checked_restore_success_unconfirmed_mismatch_failure_vault_empty_and_refresh_failed() {
    let _env_lock = prefs_env_lock_for_tests();
    let _prefs_guard = PrefsDirGuard::enter("checked_outcomes");

    let auth_url = "https://auth-a.example";
    let world_url = "https://world-a.example";
    let assets_url = "https://assets-a.example";
    let vault = MemoryRefreshVault::default();
    let prefs = setup_bound_prefs(auth_url, world_url, OP_A, &vault);

    // 1. Failure: refresh is never called, saved secret remains untouched.
    let refresh_calls = AtomicUsize::new(0);
    let eval = run_boot_auto_restore_checked(
        &prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        || true,
        |_, _, _, _| {
            PreConnectDecision::Failure(PreConnectFailure {
                service: "auth",
                kind: OperatorFailureKind::Timeout,
            })
        },
        |_, _| {
            refresh_calls.fetch_add(1, Ordering::SeqCst);
            Ok(sample_session("alice", "rt-rotated"))
        },
    );
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        eval,
        BootRestoreEvaluation::Blocked {
            ref notice,
            mismatch_halt: None,
            ..
        } if notice.category == PreConnectCategory::Failure
    ));
    apply_boot_restore_persistence(auth_url, &vault, &eval);
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial")
    );

    // 2. Unconfirmed: refresh is never called, saved secret remains untouched.
    let eval = run_boot_auto_restore_checked(
        &prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        || true,
        |_, _, _, _| {
            PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
                service: "world",
            })
        },
        |_, _| {
            refresh_calls.fetch_add(1, Ordering::SeqCst);
            Ok(sample_session("alice", "rt-rotated"))
        },
    );
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        eval,
        BootRestoreEvaluation::Blocked {
            ref notice,
            mismatch_halt: None,
            ..
        } if notice.category == PreConnectCategory::Unconfirmed
    ));
    apply_boot_restore_persistence(auth_url, &vault, &eval);
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial")
    );

    // 3. Verified + refresh ok: returns Restored; persistence updates rotated secret.
    let eval = run_boot_auto_restore_checked(
        &prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        || true,
        |_, _, _, _| verified_op_a(),
        |_, rt| {
            assert_eq!(rt, "rt-initial");
            Ok(sample_session("alice", "rt-rotated"))
        },
    );
    assert!(matches!(eval, BootRestoreEvaluation::Restored { .. }));
    apply_boot_restore_persistence(auth_url, &vault, &eval);
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-rotated")
    );

    // 4. RefreshFailed: clears binding for matching auth_url.
    let eval = run_boot_auto_restore_checked(
        &load(),
        auth_url,
        world_url,
        assets_url,
        &vault,
        || true,
        |_, _, _, _| verified_op_a(),
        |_, _| Err(anyhow::anyhow!("HTTP 401 refresh expired")),
    );
    assert!(matches!(eval, BootRestoreEvaluation::RefreshFailed(_)));
    apply_boot_restore_persistence(auth_url, &vault, &eval);
    assert!(load_refresh_secret(&load(), &vault).is_none());

    // 5. VaultEmpty: scrubs stale pointer without error.
    let prefs_empty_vault = setup_bound_prefs(auth_url, world_url, OP_A, &vault);
    let empty_vault = MemoryRefreshVault::default();
    let eval = run_boot_auto_restore_checked(
        &prefs_empty_vault,
        auth_url,
        world_url,
        assets_url,
        &empty_vault,
        || true,
        |_, _, _, _| verified_op_a(),
        |_, _| panic!("refresh must not be called when vault is empty"),
    );
    assert!(matches!(eval, BootRestoreEvaluation::VaultEmpty));
    apply_boot_restore_persistence(auth_url, &empty_vault, &eval);
    assert!(load().refresh_vault_key.is_none());

    // 6. SavedOperatorDisagree: worker does NOT mutate vault/prefs until persistence runs.
    let prefs_mm = setup_bound_prefs(auth_url, world_url, OP_A, &vault);
    let eval = run_boot_auto_restore_checked(
        &prefs_mm,
        auth_url,
        world_url,
        assets_url,
        &vault,
        || true,
        |_, _, _, _| {
            PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
                expected_operator_id: OP_A.into(),
                observed_operator_id: OP_B.into(),
                observed_display_name: "Lab B".into(),
                observed_handle_domain: "b.example".into(),
            })
        },
        |_, _| panic!("refresh must not be called on mismatch"),
    );
    assert!(
        load_refresh_secret(&load(), &vault).is_some(),
        "read-only worker evaluation must not mutate vault before commit"
    );
    assert!(!load().is_auto_resend_blocked_for(auth_url));
    apply_boot_restore_persistence(auth_url, &vault, &eval);
    assert!(load().is_auto_resend_blocked_for(auth_url));
    assert!(load_refresh_secret(&load(), &vault).is_none());
}

#[test]
fn cancellation_during_verify_aborts_before_refresh_and_causes_zero_side_effects() {
    let _env_lock = prefs_env_lock_for_tests();
    let _prefs_guard = PrefsDirGuard::enter("cancel_mid_verify");

    let auth_url = "https://auth-cancel.example";
    let world_url = "https://world-cancel.example";
    let vault = MemoryRefreshVault::default();
    let prefs = setup_bound_prefs(auth_url, world_url, OP_A, &vault);

    let active = Arc::new(AtomicBool::new(true));
    let active_for_verify = Arc::clone(&active);
    let refresh_called = AtomicBool::new(false);

    let eval = run_boot_auto_restore_checked(
        &prefs,
        auth_url,
        world_url,
        "https://assets-cancel.example",
        &vault,
        || active.load(Ordering::SeqCst),
        |_, _, _, _| {
            active_for_verify.store(false, Ordering::SeqCst);
            verified_op_a()
        },
        |_, _| {
            refresh_called.store(true, Ordering::SeqCst);
            Ok(sample_session("alice", "rt-rotated"))
        },
    );

    assert!(matches!(eval, BootRestoreEvaluation::Cancelled));
    assert!(
        !refresh_called.load(Ordering::SeqCst),
        "refresh must not be called once restore is invalidated"
    );
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-initial"),
        "saved vault secret must remain intact on cancellation"
    );
}

#[test]
fn gate_fences_generation_endpoint_a_b_a_epoch_exit_and_rearm() {
    let _env_lock = prefs_env_lock_for_tests();
    let _env_restore = EnvRestoreGuard::capture();
    let shared = SharedState::new_for_test();
    let ep_a = crate::prefs::operator::Endpoints {
        auth_url: "https://a.example/auth".into(),
        world_url: "https://a.example/world".into(),
        assets_url: "https://a.example/assets".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    };
    let ep_b = crate::prefs::operator::Endpoints {
        auth_url: "https://b.example/auth".into(),
        world_url: "https://b.example/world".into(),
        assets_url: "https://b.example/assets".into(),
        zenoh_connect: "tcp/127.0.0.1:7448".into(),
    };
    shared.apply_endpoints(&ep_a);

    // 1. A -> B -> A: late result from original generation for A must still be rejected.
    let epoch0 = shared.auth_work_epoch();
    let gate_gen0 = shared.assets_operator_gate_gen();
    let gen1 = shared.boot_restore.arm();
    assert!(shared.boot_restore_in_flight());
    shared.apply_endpoints(&ep_b);
    shared.apply_endpoints(&ep_a);
    assert!(!shared.boot_restore_active());
    shared.boot_restore.complete(
        gen1,
        ep_a.auth_url.clone(),
        ep_a.world_url.clone(),
        ep_a.assets_url.clone(),
        gate_gen0,
        epoch0,
        restored_eval("alice", "rt-1"),
    );
    assert!(shared.take_boot_restore_if_current().is_none());

    // 2. Stale complete(old_gen) after re-arm must not clear new generation's in_flight flag.
    let gen_old = shared.boot_restore.arm();
    let _gen_new = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen_old,
        ep_a.auth_url.clone(),
        ep_a.world_url.clone(),
        ep_a.assets_url.clone(),
        shared.assets_operator_gate_gen(),
        epoch0,
        BootRestoreEvaluation::VaultEmpty,
    );
    assert!(
        shared.boot_restore_in_flight(),
        "stale complete(old_gen) must not clobber newer generation in_flight"
    );
    shared.cancel_boot_restore();

    // 3. auth_work_epoch bump rejects queued result.
    let epoch1 = shared.auth_work_epoch();
    let gen2 = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen2,
        ep_a.auth_url.clone(),
        ep_a.world_url.clone(),
        ep_a.assets_url.clone(),
        shared.assets_operator_gate_gen(),
        epoch1,
        restored_eval("alice", "rt-2"),
    );
    assert!(!shared.boot_restore_in_flight());
    assert!(shared.boot_restore_active());
    shared.bump_auth_work_epoch();
    assert!(shared.take_boot_restore_if_current().is_none());

    // 4. Exit requested rejects pending result.
    let epoch2 = shared.auth_work_epoch();
    let gen3 = shared.boot_restore.arm();
    shared.boot_restore.complete(
        gen3,
        ep_a.auth_url.clone(),
        ep_a.world_url.clone(),
        ep_a.assets_url.clone(),
        shared.assets_operator_gate_gen(),
        epoch2,
        restored_eval("alice", "rt-3"),
    );
    shared.presentation.request_exit();
    assert!(shared.take_boot_restore_if_current().is_none());
}

#[test]
fn stalled_10s_server_does_not_block_async_restore_spawn_and_allows_immediate_cancel(
) -> Result<(), Box<dyn std::error::Error>> {
    let _env_lock = prefs_env_lock_for_tests();
    let _env_restore = EnvRestoreGuard::capture();
    let auth_listener = TcpListener::bind("127.0.0.1:0")?;
    let world_listener = TcpListener::bind("127.0.0.1:0")?;
    let auth_url = format!("http://{}", auth_listener.local_addr()?);
    let world_url = format!("http://{}", world_listener.local_addr()?);

    let (arrived_auth_tx, arrived_auth_rx) = mpsc::channel::<()>();
    let (arrived_world_tx, arrived_world_rx) = mpsc::channel::<()>();
    let (release_auth_tx, release_auth_rx) = mpsc::channel::<()>();
    let (release_world_tx, release_world_rx) = mpsc::channel::<()>();

    let h_auth = thread::spawn(move || {
        if let Ok((_stream, _)) = auth_listener.accept() {
            let _ = arrived_auth_tx.send(());
            let _ = release_auth_rx.recv_timeout(Duration::from_secs(10));
        }
    });
    let h_world = thread::spawn(move || {
        if let Ok((_stream, _)) = world_listener.accept() {
            let _ = arrived_world_tx.send(());
            let _ = release_world_rx.recv_timeout(Duration::from_secs(10));
        }
    });

    let shared = Arc::new(SharedState::new_for_test());
    let ep = crate::prefs::operator::Endpoints {
        auth_url: auth_url.clone(),
        world_url: world_url.clone(),
        assets_url: "http://127.0.0.1:4004".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    };
    shared.apply_endpoints(&ep);

    let mut prefs = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.clone(),
        world_url: world_url.clone(),
        ..Default::default()
    };
    prefs.reconcile_observed_operator(&auth_url, OP_A, "a.example");

    let started = Instant::now();
    spawn_boot_restore_worker(&shared, prefs, auth_url, world_url, ep.assets_url.clone());
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(200),
        "spawn_boot_restore_worker must return immediately without blocking UI (took {elapsed:?})"
    );
    assert!(shared.boot_restore_in_flight());

    // Confirm background probe actually reached both stalled servers in parallel.
    arrived_auth_rx.recv_timeout(Duration::from_secs(2))?;
    arrived_world_rx.recv_timeout(Duration::from_secs(2))?;

    // User can immediately cancel while both endpoints are stalled.
    shared.cancel_boot_restore();
    assert!(!shared.boot_restore_active());
    assert!(shared.take_boot_restore_if_current().is_none());

    let _ = release_auth_tx.send(());
    let _ = release_world_tx.send(());
    let _ = h_auth.join();
    let _ = h_world.join();
    Ok(())
}

#[test]
fn silent_boot_failure_contract_is_unchanged() {
    let _env_lock = prefs_env_lock_for_tests();
    let _env_restore = EnvRestoreGuard::capture();
    std::env::set_var("AUTH_USER", "ci-bot");
    std::env::set_var("AUTH_PASSWORD", "ci-pass");
    std::env::remove_var("ALCHEMY_AUTH_TOKEN");

    let err = crate::api::auth::try_silent_session("http://127.0.0.1:1");
    assert!(
        err.is_err(),
        "CI / silent boot must still fail synchronously on unreachable auth_url"
    );
}
