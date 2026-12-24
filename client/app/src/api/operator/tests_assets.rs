//! Unit and local-HTTP tests for 3-service Auth/World/Assets pre-connect operator verification
//! and `assets_url`-only endpoint switching / late-response fencing (s-1101).

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::fetch::verify_pre_connect_with_timeout;
use super::*;
use crate::api::auth::OperatorIdentity;
use crate::prefs::operator::{prefs_env_lock_for_tests, Endpoints};
use crate::scene::SharedState;
use crate::system_ui::{ConnectionPhase, ConnectionStatusState, OperatorVerificationStatus};

pub(super) const OP_A: &str = "11111111-1111-4111-8111-111111111111";
pub(super) const OP_B: &str = "22222222-2222-4222-8222-222222222222";

/// RAII guard restoring process endpoint & onboarding prefs env vars modified by
/// `SharedState::apply_endpoints` or test prefs overrides.
pub(super) struct EndpointsEnvGuard {
    saved: [(&'static str, Option<OsString>); 5],
}

impl EndpointsEnvGuard {
    pub(super) fn capture() -> Self {
        Self {
            saved: [
                ("AUTH_URL", std::env::var_os("AUTH_URL")),
                ("WORLD_URL", std::env::var_os("WORLD_URL")),
                ("ASSETS_URL", std::env::var_os("ASSETS_URL")),
                ("ZENOH_CONNECT", std::env::var_os("ZENOH_CONNECT")),
                (
                    "ALCHEMY_CLIENT_PREFS_DIR",
                    std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR"),
                ),
            ],
        }
    }
}

impl Drop for EndpointsEnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

pub(super) fn sample_info(id: &str) -> PublicOperatorInfo {
    PublicOperatorInfo {
        schema_version: OPERATOR_SCHEMA_VERSION,
        operator_id: id.to_string(),
        display_name: "FRICK Lab A".to_string(),
        handle_domain: "a.example".to_string(),
    }
}

fn operator_json(id: &str, schema_version: u32) -> String {
    format!(
        r#"{{"schema_version":{schema_version},"operator_id":"{id}","display_name":"FRICK Lab","handle_domain":"lab.example"}}"#
    )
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
fn s1101_three_service_parallel_probe_verified_when_all_match(
) -> Result<(), Box<dyn std::error::Error>> {
    let (auth_url, auth_hits, h_a) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;
    let (world_url, world_hits, h_w) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;
    let (assets_url, assets_hits, h_s) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;

    let decision = verify_pre_connect_with_timeout(
        &auth_url,
        &world_url,
        &assets_url,
        Some(OP_A),
        Duration::from_secs(2),
    );
    let _ = h_a.join();
    let _ = h_w.join();
    let _ = h_s.join();

    assert!(decision.is_verified());
    assert_eq!(auth_hits.load(Ordering::SeqCst), 1);
    assert_eq!(world_hits.load(Ordering::SeqCst), 1);
    assert_eq!(assets_hits.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn s1101_assets_404_and_empty_assets_url_are_unconfirmed_distinct_from_failure(
) -> Result<(), Box<dyn std::error::Error>> {
    let _env_lock = prefs_env_lock_for_tests();
    let _env_restore = EndpointsEnvGuard::capture();

    let (auth_url, _, h_a) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;
    let (world_url, _, h_w) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;
    let (assets_404_url, _, h_s) = spawn_one_shot_http(
        "404 Not Found",
        "Content-Type: application/json\r\n",
        r#"{"errors":{"code":"operator_not_configured","detail":"operator not configured"}}"#
            .to_string(),
        Duration::ZERO,
    )?;

    let dec_404 = verify_pre_connect_with_timeout(
        &auth_url,
        &world_url,
        &assets_404_url,
        Some(OP_A),
        Duration::from_secs(2),
    );
    let _ = h_a.join();
    let _ = h_w.join();
    let _ = h_s.join();

    assert_eq!(
        dec_404,
        PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
            service: "assets",
        })
    );

    // Empty assets_url must be classified as Unconfirmed (EndpointUnset), never ConnectionFailed,
    // and runtime AssetsOperatorGate must block empty assets_url fail-closed.
    let (auth_url2, _, h_a2) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;
    let (world_url2, _, h_w2) = spawn_one_shot_http(
        "200 OK",
        "Content-Type: application/json\r\n",
        operator_json(OP_A, 1),
        Duration::ZERO,
    )?;
    let dec_empty = verify_pre_connect_with_timeout(
        &auth_url2,
        &world_url2,
        "   ",
        Some(OP_A),
        Duration::from_secs(2),
    );
    let _ = h_a2.join();
    let _ = h_w2.join();

    assert_eq!(
        dec_empty,
        PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::EndpointUnset { service: "assets" })
    );
    let Some(notice) = dec_empty.notice(&auth_url2) else {
        panic!("expected unconfirmed notice for empty assets_url");
    };
    assert_eq!(notice.category, PreConnectCategory::Unconfirmed);

    let shared = SharedState::new_for_test();
    shared.apply_endpoints(&Endpoints {
        auth_url: auth_url2,
        world_url: world_url2,
        assets_url: String::new(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    assert!(matches!(
        shared.check_assets_bearer_allowed(""),
        Err(AssetsBearerBlocked {
            reason: AssetsBearerBlockReason::EmptyAssetsUrl
        })
    ));
    Ok(())
}

#[test]
fn s1101_assets_timeout_5xx_429_and_connection_refused_are_failure() {
    for kind in [
        OperatorFailureKind::Timeout,
        OperatorFailureKind::ServerError(503),
        OperatorFailureKind::RateLimited,
        OperatorFailureKind::ConnectionFailed,
    ] {
        let decision = evaluate_pre_connect(
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::ServiceFailure(kind),
            Some(OP_A),
        );
        assert_eq!(
            decision,
            PreConnectDecision::Failure(PreConnectFailure {
                service: "assets",
                kind,
            })
        );
        let Some(notice) = decision.notice("https://auth.a.example") else {
            panic!("expected failure notice");
        };
        assert_eq!(notice.category, PreConnectCategory::Failure);
    }
}

#[test]
fn s1101_assets_url_only_switch_a_b_a_rejects_late_responses_and_reevaluates_gate() {
    let _env_lock = prefs_env_lock_for_tests();
    let _env_restore = EndpointsEnvGuard::capture();

    let auth = "https://auth.a.example";
    let world = "https://world.a.example";
    let assets_a = "https://assets-a.example";
    let assets_b = "https://assets-b.example";

    let shared = SharedState::new_for_test();
    let mut status = ConnectionStatusState::default();

    // 1. Start on assets_a (gen_a1).
    shared.apply_endpoints(&Endpoints {
        auth_url: auth.into(),
        world_url: world.into(),
        assets_url: assets_a.into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    let gate_a1 = shared.assets_operator_gate_gen();
    let status_a1 = status.begin_probe(auth, world, assets_a, false);

    // 2. Switch only assets_url to assets_b (gen_b).
    shared.apply_endpoints(&Endpoints {
        auth_url: auth.into(),
        world_url: world.into(),
        assets_url: assets_b.into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    let gate_b = shared.assets_operator_gate_gen();
    let status_b = status.begin_probe(auth, world, assets_b, false);
    assert_ne!(gate_a1, gate_b);

    // Late mismatch from assets_a must be dropped by both gate and ConnectionStatusState.
    let mismatch_a = PreConnectDecision::Mismatch(PreConnectMismatch::AssetsOperatorDisagree {
        auth_world_operator_id: OP_A.into(),
        assets_operator_id: OP_B.into(),
    });
    assert!(!shared.record_assets_operator_decision(gate_a1, auth, world, assets_a, &mismatch_a));
    assert!(!status.apply_decision(status_a1, auth, world, assets_a, &mismatch_a));
    assert!(shared.check_assets_bearer_allowed(assets_b).is_ok());

    // 3. Switch back to assets_a (A -> B -> A): stale gate_a1 and gate_b must both be rejected.
    shared.apply_endpoints(&Endpoints {
        auth_url: auth.into(),
        world_url: world.into(),
        assets_url: assets_a.into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    let gate_a2 = shared.assets_operator_gate_gen();
    let status_a2 = status.begin_probe(auth, world, assets_a, false);
    assert!(!shared.record_assets_operator_decision(gate_a1, auth, world, assets_a, &mismatch_a));
    assert!(!shared.record_assets_operator_decision(gate_b, auth, world, assets_b, &mismatch_a));
    assert!(!status.apply_decision(status_a1, auth, world, assets_a, &mismatch_a));
    assert!(!status.apply_decision(status_b, auth, world, assets_b, &mismatch_a));

    // Current gen_a2 mismatch blocks assets_a; subsequent Verified on retry lifts the block.
    assert!(shared.record_assets_operator_decision(gate_a2, auth, world, assets_a, &mismatch_a));
    assert!(shared.check_assets_bearer_allowed(assets_a).is_err());
    assert!(status.apply_decision(status_a2, auth, world, assets_a, &mismatch_a));
    assert!(matches!(
        status.verification,
        OperatorVerificationStatus::Mismatch { ref detail } if detail.contains("assets=")
    ));

    let verified = PreConnectDecision::Verified {
        operator: OperatorIdentity {
            operator_id: OP_A.into(),
            display_name: "Lab A".into(),
            handle_domain: "a.example".into(),
        },
    };
    let status_retry = status.begin_probe(auth, world, assets_a, true);
    assert!(shared.record_assets_operator_decision(gate_a2, auth, world, assets_a, &verified));
    assert!(shared.check_assets_bearer_allowed(assets_a).is_ok());
    assert!(status.apply_decision(status_retry, auth, world, assets_a, &verified));
    assert_eq!(status.phase, ConnectionPhase::Checked);
    assert!(matches!(
        status.verification,
        OperatorVerificationStatus::Verified { .. }
    ));
}
