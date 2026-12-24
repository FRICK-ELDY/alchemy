use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{encode, Algorithm, DecodingKey, EncodingKey, Header};
use serde::Serialize;

use super::{AllocationCapacity, CapacityError, CapacityLimits};
use crate::http_server::handle_client_with_metrics;
use crate::metrics::RelayMetrics;
use crate::openssl_version;
use crate::throughput::{SubjectThroughput, ThroughputLimits};
use crate::{run_openssl, AgentState, JtiDedupe, KeyCache, AUDIENCE, ISSUER};

type TestResult = Result<(), Box<dyn Error>>;

#[derive(Serialize)]
struct TestAllocClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    room_id: &'a str,
    role: &'a str,
    wire_cap: &'a str,
    relay_id: &'a str,
    jti: &'a str,
    room_jti: &'a str,
    exp: i64,
}

#[derive(Serialize)]
struct TestWtClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    room_id: &'a str,
    wire_cap: &'a str,
    role: &'a str,
    jti: &'a str,
    iat: i64,
    exp: i64,
    renewable_until: i64,
}

fn openssl_bin() -> Result<PathBuf, Box<dyn Error>> {
    if let Ok(p) = std::env::var("OPENSSL_BIN") {
        let bin = PathBuf::from(p);
        openssl_version::ensure_supported(&bin)?;
        return Ok(bin);
    }
    let mut cands = vec!["openssl"];
    if cfg!(windows) {
        cands.push(r"C:\Program Files\Git\usr\bin\openssl.exe");
        cands.push(r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe");
    }
    for cand in cands {
        if openssl_version::ensure_supported(Path::new(cand)).is_ok() {
            return Ok(PathBuf::from(cand));
        }
    }
    Err("no usable OpenSSL 3.4+ found".into())
}

fn temp_work_dir(tag: &str) -> Result<PathBuf, Box<dyn Error>> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("alchemy-relay-{tag}-{nanos}-{seq}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn generate_ca_and_jwt_keys(
    work: &Path,
    openssl: &Path,
) -> Result<(PathBuf, PathBuf, EncodingKey, DecodingKey), Box<dyn Error>> {
    let ca_key = work.join("ca-key.pem");
    let ca_cert = work.join("ca-cert.pem");
    run_openssl(
        openssl,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            ca_key.to_str().ok_or("non-utf8 ca_key")?,
            "-out",
            ca_cert.to_str().ok_or("non-utf8 ca_cert")?,
            "-days",
            "1",
            "-subj",
            "/CN=alchemy-test-ca",
        ],
    )?;

    let jwt_priv = work.join("jwt-priv.pem");
    let jwt_pub = work.join("jwt-pub.pem");
    run_openssl(
        openssl,
        &[
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
            jwt_priv.to_str().ok_or("non-utf8 jwt_priv")?,
        ],
    )?;
    run_openssl(
        openssl,
        &[
            "rsa",
            "-in",
            jwt_priv.to_str().ok_or("non-utf8 jwt_priv")?,
            "-pubout",
            "-out",
            jwt_pub.to_str().ok_or("non-utf8 jwt_pub")?,
        ],
    )?;
    let enc = EncodingKey::from_rsa_pem(&fs::read(&jwt_priv)?)?;
    let dec = DecodingKey::from_rsa_pem(&fs::read(&jwt_pub)?)?;
    Ok((ca_cert, ca_key, enc, dec))
}

fn generate_csr(work: &Path, openssl: &Path) -> Result<String, Box<dyn Error>> {
    let key = work.join("client.key.pem");
    let csr = work.join("client.csr.pem");
    let out = Command::new(openssl)
        .args([
            "req",
            "-new",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            key.to_str().ok_or("non-utf8 client key")?,
            "-out",
            csr.to_str().ok_or("non-utf8 client csr")?,
            "-subj",
            "/CN=client-ignored",
        ])
        .output()?;
    if !out.status.success() {
        return Err(format!("csr gen failed: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(fs::read_to_string(&csr)?)
}

fn build_agent_state(
    relay_id: &str,
    work: &Path,
    ca_cert: PathBuf,
    ca_key: PathBuf,
    dec: DecodingKey,
    openssl: PathBuf,
    cap_limits: CapacityLimits,
) -> Result<(Arc<AgentState>, Arc<RelayMetrics>), Box<dyn Error>> {
    let issue_dir = work.join(format!("issue-{relay_id}"));
    fs::create_dir_all(&issue_dir)?;
    let mut keys = HashMap::new();
    keys.insert("k1".to_string(), dec);
    let state = Arc::new(AgentState {
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
        relay_id: relay_id.to_string(),
        wt_endpoint: "https://gateway.example/wt".into(),
        client_ca_cert: ca_cert,
        client_ca_key: ca_key,
        work_dir: issue_dir,
        cache: RwLock::new(KeyCache {
            keys,
            fetched_at: Instant::now(),
        }),
        openssl,
        cert_issue_lock: Mutex::new(()),
        in_flight: Arc::new(Mutex::new(0)),
        connections: Arc::new(Mutex::new(0)),
        jti_seen: Mutex::new(JtiDedupe::new()),
        unknown_kid_until: Mutex::new(HashMap::new()),
        throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits {
            short_window: Duration::from_secs(10),
            long_window: Duration::from_secs(60),
            sub_short: 100,
            sub_long: 100,
            ip_short: 100,
            ip_long: 100,
        })),
        capacity: Mutex::new(AllocationCapacity::new(cap_limits)),
    });
    let metrics = Arc::new(RelayMetrics::default());
    let state_for_metrics = Arc::clone(&state);
    metrics.set_active_provider(Arc::new(move || {
        state_for_metrics
            .capacity_snapshot()
            .map(|snap| snap.active as u64)
            .unwrap_or(0)
    }));
    Ok((state, metrics))
}

fn sign_alloc_jwt(
    enc: &EncodingKey,
    relay_id: &str,
    sub: &str,
    jti: &str,
) -> Result<String, Box<dyn Error>> {
    let exp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64 + 300;
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".to_string());
    let claims = TestAllocClaims {
        iss: ISSUER,
        aud: AUDIENCE,
        sub,
        room_id: "room-multi",
        role: "guest",
        wire_cap: "cap_multi_01",
        relay_id,
        jti,
        room_jti: "room-jti-1",
        exp,
    };
    Ok(encode(&header, &claims, enc)?)
}

fn sign_wt_ticket(enc: &EncodingKey, sub: &str, jti: &str) -> Result<String, Box<dyn Error>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".to_string());
    let claims = TestWtClaims {
        iss: ISSUER,
        aud: "https://gateway.example/wt",
        sub,
        room_id: "room-wt",
        wire_cap: "cap_wt_01",
        role: "guest",
        jti,
        iat: now,
        exp: now + 300,
        renewable_until: now + 3600,
    };
    Ok(encode(&header, &claims, enc)?)
}

fn send_http(
    state: &Arc<AgentState>,
    metrics: &Arc<RelayMetrics>,
    raw_request: &[u8],
) -> Result<String, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let st = Arc::clone(state);
    let m = Arc::clone(metrics);
    let handle = thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let _ = handle_client_with_metrics(stream, &st, &m);
        }
    });
    let mut client = TcpStream::connect(addr)?;
    client.write_all(raw_request)?;
    let mut resp = String::new();
    client.read_to_string(&mut resp)?;
    let _ = handle.join();
    Ok(resp)
}

fn post_allocate(
    state: &Arc<AgentState>,
    metrics: &Arc<RelayMetrics>,
    token: &str,
    csr_pem: &str,
) -> Result<String, Box<dyn Error>> {
    let body = serde_json::json!({
        "allocation_token": token,
        "csr_pem": csr_pem,
    })
    .to_string();
    let req = format!(
        "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    send_http(state, metrics, req.as_bytes())
}

fn post_wt_allocate(
    state: &Arc<AgentState>,
    metrics: &Arc<RelayMetrics>,
    ticket: &str,
    csr_pem: &str,
    lease_renew: bool,
) -> Result<String, Box<dyn Error>> {
    let body = serde_json::json!({
        "wt_ticket": ticket,
        "csr_pem": csr_pem,
        "room_id": "room-wt",
        "wire_cap": "cap_wt_01",
        "lease_renew": lease_renew,
    })
    .to_string();
    let req = format!(
        "POST /v1/wt/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    send_http(state, metrics, req.as_bytes())
}

fn get_health(
    state: &Arc<AgentState>,
    metrics: &Arc<RelayMetrics>,
) -> Result<String, Box<dyn Error>> {
    send_http(
        state,
        metrics,
        b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n",
    )
}

#[test]
fn soft_and_hard_limits_enforce_and_reclaim_on_release_and_expiry() {
    let mut cap = AllocationCapacity::new(CapacityLimits {
        soft_limit: 2,
        hard_limit: 3,
        retry_after_secs: 7,
        lease_ttl: Duration::from_secs(30),
    });
    let t0 = Instant::now();

    let a1 = match cap.try_acquire("j1", t0) {
        Ok(v) => v,
        Err(e) => panic!("j1 should succeed: {e:?}"),
    };
    assert_eq!(a1.active, 1);
    assert!(!a1.soft_exceeded);

    let a2 = match cap.try_acquire("j2", t0) {
        Ok(v) => v,
        Err(e) => panic!("j2 should succeed: {e:?}"),
    };
    assert_eq!(a2.active, 2);
    assert!(a2.soft_exceeded);

    let a3 = match cap.try_acquire("j3", t0) {
        Ok(v) => v,
        Err(e) => panic!("j3 should succeed: {e:?}"),
    };
    assert_eq!(a3.active, 3);
    assert!(a3.soft_exceeded);

    assert_eq!(
        cap.try_acquire("j4", t0),
        Err(CapacityError::HardLimitReached {
            active: 3,
            hard_limit: 3,
            retry_after_secs: 7,
        })
    );

    assert_eq!(cap.release("j2", t0), 2);
    let a4 = match cap.try_acquire("j4", t0 + Duration::from_secs(1)) {
        Ok(v) => v,
        Err(e) => panic!("j4 should succeed after release: {e:?}"),
    };
    assert_eq!(a4.active, 3);

    let r1 = match cap.renew("j1", t0 + Duration::from_secs(10)) {
        Ok(v) => v,
        Err(e) => panic!("j1 renew should succeed: {e:?}"),
    };
    assert_eq!(r1.active, 3);

    let snap_mid = cap.snapshot(t0 + Duration::from_secs(32));
    assert_eq!(snap_mid.active, 1);
    assert!(!snap_mid.is_overloaded());

    let snap_end = cap.snapshot(t0 + Duration::from_secs(41));
    assert_eq!(snap_end.active, 0);
}

#[test]
fn rollback_renew_restores_prior_expiration_and_removes_reacquired() {
    let mut cap = AllocationCapacity::new(CapacityLimits {
        soft_limit: 1,
        hard_limit: 2,
        retry_after_secs: 5,
        lease_ttl: Duration::from_secs(30),
    });
    let t0 = Instant::now();

    let initial = match cap.try_acquire("j1", t0) {
        Ok(v) => v,
        Err(e) => panic!("initial acquire failed: {e:?}"),
    };
    assert_eq!(initial.prior_expires_at, None);

    // Renew at t0 + 20s extends j1 to t0 + 50s, but rolling back restores t0 + 30s.
    let renewed = match cap.renew("j1", t0 + Duration::from_secs(20)) {
        Ok(v) => v,
        Err(e) => panic!("renew failed: {e:?}"),
    };
    assert!(renewed.prior_expires_at.is_some());
    assert_eq!(
        cap.rollback_renew(
            "j1",
            renewed.expires_at,
            renewed.prior_expires_at,
            t0 + Duration::from_secs(20)
        ),
        1
    );
    // At t0 + 31s, j1 must have expired because the failed renew did not extend TTL.
    assert_eq!(cap.snapshot(t0 + Duration::from_secs(31)).active, 0);

    // Renewing an already-expired jti re-acquires with prior_expires_at == None; rollback removes it.
    let reacquired = match cap.renew("j1", t0 + Duration::from_secs(32)) {
        Ok(v) => v,
        Err(e) => panic!("re-acquire failed: {e:?}"),
    };
    assert_eq!(reacquired.prior_expires_at, None);
    assert_eq!(
        cap.rollback_renew(
            "j1",
            reacquired.expires_at,
            reacquired.prior_expires_at,
            t0 + Duration::from_secs(32)
        ),
        0
    );

    // Concurrent renew CAS: renew A fails after renew B already succeeded with a later expires_at.
    // Rolling back A must NOT overwrite or delete B's active slot.
    let renew_a = match cap.renew("j2", t0 + Duration::from_secs(40)) {
        Ok(v) => v,
        Err(e) => panic!("renew A failed: {e:?}"),
    };
    let renew_b = match cap.renew("j2", t0 + Duration::from_secs(41)) {
        Ok(v) => v,
        Err(e) => panic!("renew B failed: {e:?}"),
    };
    assert_ne!(renew_a.expires_at, renew_b.expires_at);
    assert_eq!(
        cap.rollback_renew(
            "j2",
            renew_a.expires_at,
            renew_a.prior_expires_at,
            t0 + Duration::from_secs(42)
        ),
        1
    );
    // B's slot remains active until t0 + 71s.
    assert_eq!(cap.snapshot(t0 + Duration::from_secs(70)).active, 1);
    assert_eq!(cap.snapshot(t0 + Duration::from_secs(72)).active, 0);
}

#[test]
fn sanitize_clamps_zero_and_inverted_limits() {
    let lim = CapacityLimits {
        soft_limit: 50,
        hard_limit: 10,
        retry_after_secs: 0,
        lease_ttl: Duration::ZERO,
    }
    .sanitize();
    assert_eq!(lim.soft_limit, 10);
    assert_eq!(lim.hard_limit, 10);
    assert_eq!(lim.retry_after_secs, 1);
    assert_eq!(lim.lease_ttl, Duration::from_secs(1));

    let zero_hard = CapacityLimits {
        soft_limit: 5,
        hard_limit: 0,
        retry_after_secs: 3,
        lease_ttl: Duration::from_secs(10),
    }
    .sanitize();
    assert_eq!(zero_hard.hard_limit, 1);
    assert_eq!(zero_hard.soft_limit, 1);
}

#[test]
fn http_allocate_429_when_hard_capacity_exceeded_and_metrics_sync_on_scrape() -> TestResult {
    let openssl = openssl_bin()?;
    let work = temp_work_dir("cap-429")?;
    let (ca_cert, ca_key, enc, dec) = generate_ca_and_jwt_keys(&work, &openssl)?;
    let csr_pem = generate_csr(&work, &openssl)?;

    let (state, metrics) = build_agent_state(
        "relay-a",
        &work,
        ca_cert,
        ca_key,
        dec,
        openssl,
        CapacityLimits {
            soft_limit: 1,
            hard_limit: 2,
            retry_after_secs: 6,
            lease_ttl: Duration::from_secs(300),
        },
    )?;

    let tok1 = sign_alloc_jwt(&enc, "relay-a", "user-1", "jti-cap-1")?;
    let resp1 = post_allocate(&state, &metrics, &tok1, &csr_pem)?;
    assert!(resp1.starts_with("HTTP/1.1 200"), "{resp1}");
    let health1 = get_health(&state, &metrics)?;
    assert!(health1.starts_with("HTTP/1.1 200"), "{health1}");
    assert!(health1.contains("\"soft_exceeded\":true"), "{health1}");
    assert!(health1.contains("\"active_allocations\":1"), "{health1}");

    let tok2 = sign_alloc_jwt(&enc, "relay-a", "user-2", "jti-cap-2")?;
    let resp2 = post_allocate(&state, &metrics, &tok2, &csr_pem)?;
    assert!(resp2.starts_with("HTTP/1.1 200"), "{resp2}");
    let health2 = get_health(&state, &metrics)?;
    assert!(health2.starts_with("HTTP/1.1 429"), "{health2}");
    assert!(health2.contains("Retry-After: 6"), "{health2}");
    assert!(health2.contains("\"overloaded\":true"), "{health2}");

    let tok3 = sign_alloc_jwt(&enc, "relay-a", "user-3", "jti-cap-3")?;
    let resp3 = post_allocate(&state, &metrics, &tok3, &csr_pem)?;
    assert!(resp3.starts_with("HTTP/1.1 429"), "{resp3}");
    assert!(resp3.contains("Retry-After: 6"), "{resp3}");
    assert!(resp3.contains("capacity_exceeded"), "{resp3}");

    // Prometheus text reflects active gauge = 2 and rejected capacity counter = 1.
    let prom = metrics.render_prometheus();
    assert!(
        prom.contains("alchemy_relay_active_allocations 2\n"),
        "{prom}"
    );
    assert!(
        prom.contains("alchemy_relay_rejected_capacity_total 1\n"),
        "{prom}"
    );

    // Releasing an allocation immediately updates live scrape gauge and restores /health.
    assert_eq!(state.release_capacity("jti-cap-1"), 1);
    let prom_after = metrics.render_prometheus();
    assert!(
        prom_after.contains("alchemy_relay_active_allocations 1\n"),
        "{prom_after}"
    );
    let health3 = get_health(&state, &metrics)?;
    assert!(health3.starts_with("HTTP/1.1 200"), "{health3}");

    // Retrying tok3 now succeeds because its jti was rolled back on 429.
    let resp3_retry = post_allocate(&state, &metrics, &tok3, &csr_pem)?;
    assert!(resp3_retry.starts_with("HTTP/1.1 200"), "{resp3_retry}");

    let _ = fs::remove_dir_all(&work);
    Ok(())
}

#[test]
fn http_allocate_signing_failure_releases_capacity_without_leak() -> TestResult {
    let openssl = openssl_bin()?;
    let work = temp_work_dir("cap-rollback")?;
    let (_ca_cert, _ca_key, enc, dec) = generate_ca_and_jwt_keys(&work, &openssl)?;
    let csr_pem = generate_csr(&work, &openssl)?;

    let (state, metrics) = build_agent_state(
        "relay-a",
        &work,
        work.join("missing-ca.pem"),
        work.join("missing-key.pem"),
        dec,
        openssl,
        CapacityLimits {
            soft_limit: 1,
            hard_limit: 1,
            retry_after_secs: 5,
            lease_ttl: Duration::from_secs(300),
        },
    )?;

    let tok = sign_alloc_jwt(&enc, "relay-a", "user-1", "jti-fail-1")?;
    let resp = post_allocate(&state, &metrics, &tok, &csr_pem)?;
    assert!(resp.starts_with("HTTP/1.1 500"), "{resp}");
    assert!(resp.contains("cert_issue_failed"), "{resp}");

    let snap = state
        .capacity_snapshot()
        .map_err(|e| format!("snapshot err: {e:?}"))?;
    assert_eq!(snap.active, 0, "failed allocate must not leak active count");
    assert!(metrics
        .render_prometheus()
        .contains("alchemy_relay_active_allocations 0\n"));

    let _ = fs::remove_dir_all(&work);
    Ok(())
}

#[test]
fn multi_relay_allocation_token_rejected_by_other_relay_agent() -> TestResult {
    let openssl = openssl_bin()?;
    let work = temp_work_dir("multi-relay-bind")?;
    let (ca_cert, ca_key, enc, dec) = generate_ca_and_jwt_keys(&work, &openssl)?;
    let csr_pem = generate_csr(&work, &openssl)?;

    let (agent_a, metrics_a) = build_agent_state(
        "relay-a",
        &work,
        ca_cert.clone(),
        ca_key.clone(),
        dec.clone(),
        openssl.clone(),
        CapacityLimits::default(),
    )?;
    let (agent_b, metrics_b) = build_agent_state(
        "relay-b",
        &work,
        ca_cert,
        ca_key,
        dec,
        openssl,
        CapacityLimits::default(),
    )?;

    let tok_for_a = sign_alloc_jwt(&enc, "relay-a", "user-1", "jti-relay-a")?;
    let deny_on_b = post_allocate(&agent_b, &metrics_b, &tok_for_a, &csr_pem)?;
    assert!(deny_on_b.starts_with("HTTP/1.1 401"), "{deny_on_b}");
    assert!(
        deny_on_b.contains("invalid_allocation_token"),
        "{deny_on_b}"
    );
    assert_eq!(
        agent_b
            .capacity_snapshot()
            .map_err(|e| format!("{e:?}"))?
            .active,
        0
    );

    let ok_on_a = post_allocate(&agent_a, &metrics_a, &tok_for_a, &csr_pem)?;
    assert!(ok_on_a.starts_with("HTTP/1.1 200"), "{ok_on_a}");
    assert_eq!(
        agent_a
            .capacity_snapshot()
            .map_err(|e| format!("{e:?}"))?
            .active,
        1
    );

    let tok_for_b = sign_alloc_jwt(&enc, "relay-b", "user-2", "jti-relay-b")?;
    let deny_on_a = post_allocate(&agent_a, &metrics_a, &tok_for_b, &csr_pem)?;
    assert!(deny_on_a.starts_with("HTTP/1.1 401"), "{deny_on_a}");
    assert!(
        deny_on_a.contains("invalid_allocation_token"),
        "{deny_on_a}"
    );

    let ok_on_b = post_allocate(&agent_b, &metrics_b, &tok_for_b, &csr_pem)?;
    assert!(ok_on_b.starts_with("HTTP/1.1 200"), "{ok_on_b}");
    assert_eq!(
        agent_b
            .capacity_snapshot()
            .map_err(|e| format!("{e:?}"))?
            .active,
        1
    );

    let _ = fs::remove_dir_all(&work);
    Ok(())
}

#[test]
fn http_wt_allocate_enforces_capacity_429_and_lease_renew_does_not_double_count() -> TestResult {
    let openssl = openssl_bin()?;
    let work = temp_work_dir("wt-cap")?;
    let (ca_cert, ca_key, enc, dec) = generate_ca_and_jwt_keys(&work, &openssl)?;
    let csr_pem = generate_csr(&work, &openssl)?;

    let (state, metrics) = build_agent_state(
        "relay-a",
        &work,
        ca_cert,
        ca_key,
        dec,
        openssl,
        CapacityLimits {
            soft_limit: 1,
            hard_limit: 1,
            retry_after_secs: 8,
            lease_ttl: Duration::from_secs(300),
        },
    )?;

    // 1st WT allocate succeeds (1/1).
    let wt1 = sign_wt_ticket(&enc, "guest-1", "wt-jti-1")?;
    let r1 = post_wt_allocate(&state, &metrics, &wt1, &csr_pem, false)?;
    assert!(r1.starts_with("HTTP/1.1 200"), "{r1}");
    assert_eq!(
        state
            .capacity_snapshot()
            .map_err(|e| format!("{e:?}"))?
            .active,
        1
    );

    // Lease renew on wt1 succeeds at 1/1 without double-counting.
    let r1_renew = post_wt_allocate(&state, &metrics, &wt1, &csr_pem, true)?;
    assert!(r1_renew.starts_with("HTTP/1.1 200"), "{r1_renew}");
    assert_eq!(
        state
            .capacity_snapshot()
            .map_err(|e| format!("{e:?}"))?
            .active,
        1
    );

    // 2nd distinct WT ticket rejected with 429 + Retry-After + capacity_exceeded.
    let wt2 = sign_wt_ticket(&enc, "guest-2", "wt-jti-2")?;
    let r2 = post_wt_allocate(&state, &metrics, &wt2, &csr_pem, false)?;
    assert!(r2.starts_with("HTTP/1.1 429"), "{r2}");
    assert!(r2.contains("Retry-After: 8"), "{r2}");
    assert!(r2.contains("capacity_exceeded"), "{r2}");

    let prom = metrics.render_prometheus();
    assert!(
        prom.contains("alchemy_relay_active_allocations 1\n"),
        "{prom}"
    );
    assert!(
        prom.contains("alchemy_relay_rejected_capacity_total 1\n"),
        "{prom}"
    );
    assert!(
        prom.contains("alchemy_relay_wt_allocate_errors_total 1\n"),
        "{prom}"
    );

    let _ = fs::remove_dir_all(&work);
    Ok(())
}
