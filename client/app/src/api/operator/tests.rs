//! Unit and local-HTTP tests for pre-connect operator verification (s-966).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::*;
use crate::api::auth::{AuthSession, AuthUser};
use crate::api::refresh_vault::MemoryRefreshVault;
use crate::prefs::operator::{
    load, load_refresh_secret, persist_remember_me_for_binding, prefs_env_lock_for_tests, save,
    OnboardingPrefs,
};

const OP_A: &str = "11111111-1111-4111-8111-111111111111";
const OP_B: &str = "22222222-2222-4222-8222-222222222222";

fn sample_info(id: &str) -> PublicOperatorInfo {
    PublicOperatorInfo {
        schema_version: OPERATOR_SCHEMA_VERSION,
        operator_id: id.to_string(),
        display_name: "FRICK Lab A".to_string(),
        handle_domain: "a.example".to_string(),
    }
}

fn spawn_one_shot_http(
    status_line: &'static str,
    headers: &'static str,
    body: String,
    delay: Duration,
) -> Result<(String, Arc<AtomicUsize>, thread::JoinHandle<()>), std::io::Error> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf);
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            let resp = format!(
                "HTTP/1.1 {status_line}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    Ok((format!("http://{addr}"), hits, handle))
}

#[test]
fn verified_only_when_auth_world_saved_and_schema_all_match() {
    let decision = evaluate_pre_connect(
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        Some(OP_A),
    );
    assert!(decision.is_verified());
    assert!(decision.notice("https://a.example").is_none());
}

#[test]
fn mismatch_on_auth_world_disagreement() {
    let decision = evaluate_pre_connect(
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        Some(OP_A),
    );
    assert_eq!(
        decision,
        PreConnectDecision::Mismatch(PreConnectMismatch::AuthWorldDisagree {
            auth_operator_id: OP_A.to_string(),
            world_operator_id: OP_B.to_string(),
        })
    );
    let Some(notice) = decision.notice("https://a.example") else {
        panic!("expected mismatch notice");
    };
    assert_eq!(notice.category, PreConnectCategory::Mismatch);
}

#[test]
fn mismatch_on_saved_operator_disagreement() {
    let decision = evaluate_pre_connect(
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        Some(OP_A),
    );
    assert!(matches!(
        decision,
        PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
            ref expected_operator_id,
            ref observed_operator_id,
            ..
        }) if expected_operator_id == OP_A && observed_operator_id == OP_B
    ));
    let Some(notice) = decision.notice("https://a.example") else {
        panic!("expected mismatch notice");
    };
    assert_eq!(notice.category, PreConnectCategory::Mismatch);
    assert!(notice.affiliation_override.is_some());
}

#[test]
fn mismatch_on_unknown_schema_version() {
    let mut bad = sample_info(OP_A);
    bad.schema_version = 2;
    let decision = evaluate_pre_connect(
        OperatorFetchOutcome::Ok(bad),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        Some(OP_A),
    );
    assert_eq!(
        decision,
        PreConnectDecision::Mismatch(PreConnectMismatch::UnknownSchemaVersion {
            service: "auth",
            schema_version: 2,
        })
    );
    let Some(notice) = decision.notice("https://a.example") else {
        panic!("expected mismatch notice");
    };
    assert_eq!(notice.category, PreConnectCategory::Mismatch);
}

#[test]
fn unconfirmed_on_404_not_configured_and_legacy_404() -> Result<(), Box<dyn std::error::Error>> {
    let (auth_url, _hits_a, h_a) = spawn_one_shot_http(
        "404 Not Found",
        "Content-Type: application/json\r\n",
        r#"{"errors":{"code":"operator_not_configured","detail":"operator not configured"}}"#
            .to_string(),
        Duration::ZERO,
    )?;
    let (world_url, _hits_w, h_w) = spawn_one_shot_http(
        "404 Not Found",
        "Content-Type: text/plain\r\n",
        "Not Found".to_string(),
        Duration::ZERO,
    )?;

    let auth_out = fetch_operator_info(&auth_url, Duration::from_secs(2));
    let world_out = fetch_operator_info(&world_url, Duration::from_secs(2));
    let _ = h_a.join();
    let _ = h_w.join();

    assert_eq!(auth_out, OperatorFetchOutcome::NotConfigured);
    assert_eq!(world_out, OperatorFetchOutcome::NotConfigured);

    let decision = evaluate_pre_connect(
        auth_out,
        world_out,
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        Some(OP_A),
    );
    assert_eq!(
        decision,
        PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
            service: "auth",
        })
    );
    let Some(notice) = decision.notice(&auth_url) else {
        panic!("expected unconfirmed notice");
    };
    assert_eq!(notice.category, PreConnectCategory::Unconfirmed);
    Ok(())
}

#[test]
fn unconfirmed_on_200_with_legacy_profile_missing_saved_operator_id() {
    let decision = evaluate_pre_connect(
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        OperatorFetchOutcome::Ok(sample_info(OP_A)),
        None,
    );
    assert!(matches!(
        decision,
        PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::NoSavedOperatorId { .. })
    ));
    let Some(notice) = decision.notice("https://a.example") else {
        panic!("expected unconfirmed notice");
    };
    assert_eq!(notice.category, PreConnectCategory::Unconfirmed);
}

#[test]
fn failure_on_timeout_5xx_429_and_connection_refused() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Timeout
    let (slow_url, _hits_s, h_s) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        format!(
            r#"{{"schema_version":1,"operator_id":"{OP_A}","display_name":"Lab","handle_domain":"a.example"}}"#
        ),
        Duration::from_millis(350),
    )?;
    let timeout_out = fetch_operator_info(&slow_url, Duration::from_millis(100));
    let _ = h_s.join();
    assert_eq!(
        timeout_out,
        OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::Timeout)
    );

    // 2. 5xx
    let (err500_url, _hits_5, h_5) = spawn_one_shot_http(
        "503 Service Unavailable",
        "Content-Type: application/json\r\n",
        r#"{"errors":{"detail":"unavailable"}}"#.to_string(),
        Duration::ZERO,
    )?;
    let err500_out = fetch_operator_info(&err500_url, Duration::from_secs(2));
    let _ = h_5.join();
    assert_eq!(
        err500_out,
        OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::ServerError(503))
    );

    // 3. 429
    let (rl_url, _hits_429, h_429) = spawn_one_shot_http(
        "429 Too Many Requests",
        "Content-Type: application/json\r\nRetry-After: 5\r\n",
        r#"{"errors":{"detail":"Too Many Requests"}}"#.to_string(),
        Duration::ZERO,
    )?;
    let rl_out = fetch_operator_info(&rl_url, Duration::from_secs(2));
    let _ = h_429.join();
    assert_eq!(
        rl_out,
        OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::RateLimited)
    );

    // 4. Connection refused (bind then drop listener immediately).
    let closed_listener = TcpListener::bind("127.0.0.1:0")?;
    let closed_addr = closed_listener.local_addr()?;
    drop(closed_listener);
    let conn_out = fetch_operator_info(&format!("http://{closed_addr}"), Duration::from_secs(1));
    assert_eq!(
        conn_out,
        OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::ConnectionFailed)
    );

    for out in [timeout_out, err500_out, rl_out, conn_out] {
        let decision = evaluate_pre_connect(
            out,
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            Some(OP_A),
        );
        let Some(notice) = decision.notice("https://a.example") else {
            panic!("expected failure notice");
        };
        assert_eq!(notice.category, PreConnectCategory::Failure);
    }
    Ok(())
}

#[test]
fn refuses_http_redirect_and_ignores_urls_in_json_body() -> Result<(), Box<dyn std::error::Error>> {
    // Evil redirect target that must NEVER be contacted.
    let target_listener = TcpListener::bind("127.0.0.1:0")?;
    let target_addr = target_listener.local_addr()?;
    target_listener.set_nonblocking(true)?;
    let evil_hits = Arc::new(AtomicUsize::new(0));
    let evil_hits_srv = Arc::clone(&evil_hits);
    let target_handle = thread::spawn(move || {
        for _ in 0..20 {
            if target_listener.accept().is_ok() {
                evil_hits_srv.fetch_add(1, Ordering::SeqCst);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });

    // Server returns 302 pointing to evil target.
    let redirect_listener = TcpListener::bind("127.0.0.1:0")?;
    let redirect_addr = redirect_listener.local_addr()?;
    let redirect_handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = redirect_listener.accept() {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/api/v1/operator\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let out = fetch_operator_info(&format!("http://{redirect_addr}"), Duration::from_secs(2));
    let _ = redirect_handle.join();
    let _ = target_handle.join();

    assert_eq!(out, OperatorFetchOutcome::RedirectRejected { status: 302 });
    assert_eq!(
        evil_hits.load(Ordering::SeqCst),
        0,
        "client must never follow redirect Location"
    );

    // Extra URL / verified fields inside 200 JSON must be dropped, never followed.
    let body_with_extra = format!(
        r#"{{"schema_version":1,"operator_id":"{OP_A}","display_name":"Lab A","handle_domain":"a.example","verified":true,"redirect_url":"http://{target_addr}/steal","auth_url":"http://{target_addr}"}}"#
    );
    assert_eq!(
        parse_public_operator_body(&body_with_extra),
        OperatorFetchOutcome::Ok(PublicOperatorInfo {
            schema_version: 1,
            operator_id: OP_A.to_string(),
            display_name: "Lab A".to_string(),
            handle_domain: "a.example".to_string(),
        })
    );
    Ok(())
}

#[test]
fn boot_gate_preserves_credentials_on_failure_and_blocks_refresh_on_non_verified(
) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = prefs_env_lock_for_tests();
    let tmp_dir =
        std::env::temp_dir().join(format!("alchemy_s966_boot_gate_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir)?;
    let prefs_path = tmp_dir.join("onboarding.json");
    std::env::set_var("ALCHEMY_ONBOARDING_PREFS", &prefs_path);

    let auth_url = "https://auth.a.example";
    let world_url = "https://world.a.example";
    let assets_url = "https://assets.a.example";
    let vault = MemoryRefreshVault::new();

    let mut initial = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.to_string(),
        world_url: world_url.to_string(),
        assets_url: assets_url.to_string(),
        ..Default::default()
    };
    let _ = initial.reconcile_observed_operator(auth_url, OP_A, "a.example");
    save(&initial);

    let _ = persist_remember_me_for_binding(
        auth_url,
        Some(OP_A),
        "alice",
        "secret-refresh-token",
        &vault,
        |_| {},
    );

    // 1. Service failure: must NOT call refresh AND must keep saved credentials intact.
    let mut prefs = load();
    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&refresh_calls);
    let outcome = gate_boot_auto_restore(
        &mut prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        |_, _, _, _| {
            PreConnectDecision::Failure(PreConnectFailure {
                service: "world",
                kind: OperatorFailureKind::Timeout,
            })
        },
        move |_, _| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            Err(anyhow::anyhow!("should not be called"))
        },
    );
    assert!(matches!(
        outcome,
        BootRestoreOutcome::Blocked(ref n) if n.category == PreConnectCategory::Failure
    ));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("secret-refresh-token"),
        "service failure must not delete saved credentials"
    );

    // 2. Unconfirmed (404): must NOT call refresh AND must keep saved credentials.
    let mut prefs = load();
    let calls_ref = Arc::clone(&refresh_calls);
    let outcome = gate_boot_auto_restore(
        &mut prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        |_, _, _, _| {
            PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
                service: "auth",
            })
        },
        move |_, _| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            Err(anyhow::anyhow!("should not be called"))
        },
    );
    assert!(matches!(
        outcome,
        BootRestoreOutcome::Blocked(ref n) if n.category == PreConnectCategory::Unconfirmed
    ));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("secret-refresh-token")
    );

    // 3. Verified: calls refresh once and restores session.
    let mut prefs = load();
    let calls_ref = Arc::clone(&refresh_calls);
    let outcome = gate_boot_auto_restore(
        &mut prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        |_, _, _, _| {
            let Some(op) = OperatorIdentity::new(OP_A, "FRICK Lab A", "a.example") else {
                panic!("valid operator");
            };
            PreConnectDecision::Verified { operator: op }
        },
        move |_, rt| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            assert_eq!(rt, "secret-refresh-token");
            Ok(AuthSession {
                access_token: "access-1".to_string(),
                token_type: "bearer".to_string(),
                expires_in: 900,
                refresh_token: Some("secret-refresh-token-2".to_string()),
                user: AuthUser {
                    user_id: "u1".to_string(),
                    username: "alice".to_string(),
                    email: "alice@a.example".to_string(),
                    email_verified: true,
                },
            })
        },
    );
    assert!(matches!(outcome, BootRestoreOutcome::Restored));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

    // 4. SavedOperatorDisagree: must NOT call refresh AND halts auto-resend in prefs.
    let mut prefs = load();
    let calls_ref = Arc::clone(&refresh_calls);
    let outcome = gate_boot_auto_restore(
        &mut prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        |_, _, _, _| {
            PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
                expected_operator_id: OP_A.to_string(),
                observed_operator_id: OP_B.to_string(),
                observed_display_name: "Evil Lab".to_string(),
                observed_handle_domain: "evil.example".to_string(),
            })
        },
        move |_, _| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            Err(anyhow::anyhow!("should not be called"))
        },
    );
    assert!(matches!(
        outcome,
        BootRestoreOutcome::Blocked(ref n) if n.category == PreConnectCategory::Mismatch
    ));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);
    assert!(load().is_auto_resend_blocked_for(auth_url));
    assert!(load_refresh_secret(&load(), &vault).is_none());

    std::env::remove_var("ALCHEMY_ONBOARDING_PREFS");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(())
}
