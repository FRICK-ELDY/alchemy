use super::*;
use jsonwebtoken::DecodingKey;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use throughput::{SubjectThroughput, ThroughputLimits};

/// Resolve (and version-check) once per test process; each probe spawns a subprocess.
fn openssl_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(resolve_openssl_bin).clone()
}

fn resolve_openssl_bin() -> PathBuf {
    // P1-5: never skip — an unusable OpenSSL fails the run with the reason (found version,
    // requirement, OPENSSL_BIN), instead of an opaque `openssl failed` deep in a sign test.
    if let Ok(p) = std::env::var("OPENSSL_BIN") {
        let bin = PathBuf::from(p);
        if let Err(e) = openssl_version::ensure_supported(&bin) {
            panic!("OPENSSL_BIN is unusable for relay-agent tests: {e:#}");
        }
        return bin;
    }
    let mut tried = Vec::new();
    let mut cands = vec!["openssl"];
    if cfg!(windows) {
        cands.push(r"C:\Program Files\Git\usr\bin\openssl.exe");
        cands.push(r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe");
    }
    for cand in cands {
        match openssl_version::ensure_supported(Path::new(cand)) {
            Ok(_) => return PathBuf::from(cand),
            Err(e) => tried.push(format!("  {cand}: {e:#}")),
        }
    }
    panic!(
        "no usable OpenSSL {}+ found; set OPENSSL_BIN. Tried:\n{}",
        openssl_version::MIN_VERSION,
        tried.join("\n")
    );
}

#[test]
fn asn1_utc_epoch() {
    assert_eq!(asn1_utc_from_unix(0), "19700101000000Z");
    // 2026-11-01 00:00:00 UTC
    assert_eq!(asn1_utc_from_unix(1_793_491_200), "20261101000000Z");
}

#[test]
fn loopback_listen_accepts_only_loopback() {
    assert!(is_loopback_listen("127.0.0.1:7450"));
    assert!(is_loopback_listen("localhost:7450"));
    assert!(is_loopback_listen("[::1]:7450"));
    assert!(is_loopback_listen("::1:7450"));
    assert!(!is_loopback_listen("0.0.0.0:7450"));
    assert!(!is_loopback_listen("192.168.1.10:7450"));
    assert!(!is_loopback_listen("localhost.evil.example:7450"));
}

#[test]
fn content_length_over_limit_detects() {
    let headers = b"POST /v1/allocate HTTP/1.1\r\nContent-Length: 20000\r\n\r\n";
    assert!(content_length_over_limit(headers, MAX_BODY_BYTES));
    let ok = b"POST /v1/allocate HTTP/1.1\r\nContent-Length: 100\r\n\r\n";
    assert!(!content_length_over_limit(ok, MAX_BODY_BYTES));
}

#[test]
fn jti_dedupe_rejects_reuse() {
    let mut d = JtiDedupe::new();
    let now = Instant::now();
    assert!(d.try_insert("a", now));
    assert!(!d.try_insert("a", now));
    assert!(d.try_insert("b", now));
}

#[test]
fn jwks_hard_stale_rejects_when_refresh_fails() {
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-jwks-hard-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    // Empty CA paths unused for this test.
    let state = AgentState {
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
        relay_id: "alchemy-official".into(),
        wt_endpoint: "https://gateway.example/wt".into(),
        client_ca_cert: work.join("missing-ca.pem"),
        client_ca_key: work.join("missing-key.pem"),
        work_dir: work.join("w"),
        cache: RwLock::new(KeyCache {
            keys: HashMap::new(),
            fetched_at: Instant::now() - JWKS_HARD_TTL - Duration::from_secs(1),
        }),
        openssl,
        cert_issue_lock: Mutex::new(()),
        in_flight: Arc::new(Mutex::new(0)),
        connections: Arc::new(Mutex::new(0)),
        jti_seen: Mutex::new(JtiDedupe::new()),
        unknown_kid_until: Mutex::new(HashMap::new()),
        throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        capacity: Mutex::new(AllocationCapacity::default()),
    };
    // Minimal unsigned JWT header.kid present — verify fails on hard stale before decode.
    let token = "eyJhbGciOiJSUzI1NiIsImtpZCI6InRlc3QifQ.e30.e30";
    let err = state.verify_allocation(token).unwrap_err().to_string();
    assert!(
        err.contains("hard stale") || err.contains("JWKS"),
        "unexpected err={err}"
    );
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_health_ok_without_inflight_slot() {
    let state = test_state_minimal();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        handle_client(stream, &st).unwrap();
    });
    let mut client = TcpStream::connect(addr).unwrap();
    client
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
}

#[test]
fn http_oversize_content_length_is_413() {
    let state = test_state_minimal();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = handle_client(stream, &st);
    });
    let mut client = TcpStream::connect(addr).unwrap();
    let req = format!(
        "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY_BYTES + 1
    );
    client.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 413"), "{resp}");
}

fn test_state_minimal() -> AgentState {
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-http-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    AgentState {
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
        relay_id: "alchemy-official".into(),
        wt_endpoint: "https://gateway.example/wt".into(),
        client_ca_cert: work.join("missing-ca.pem"),
        client_ca_key: work.join("missing-key.pem"),
        work_dir: work.join("w"),
        cache: RwLock::new(KeyCache {
            keys: HashMap::new(),
            fetched_at: Instant::now(),
        }),
        openssl,
        cert_issue_lock: Mutex::new(()),
        in_flight: Arc::new(Mutex::new(0)),
        connections: Arc::new(Mutex::new(0)),
        jti_seen: Mutex::new(JtiDedupe::new()),
        unknown_kid_until: Mutex::new(HashMap::new()),
        throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        capacity: Mutex::new(AllocationCapacity::default()),
    }
}

#[test]
fn http_allocate_503_when_inflight_full() {
    let state = test_state_minimal();
    *state.in_flight.lock().unwrap() = MAX_IN_FLIGHT;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = handle_client(stream, &st);
    });
    let mut client = TcpStream::connect(addr).unwrap();
    let body = br#"{"allocation_token":"x"}"#;
    let req = format!(
        "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    client.write_all(req.as_bytes()).unwrap();
    client.write_all(body).unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 503"), "{resp}");
    assert!(resp.contains("too_many_requests"), "{resp}");
}

#[test]
fn jti_lease_renew_requires_prior_reserve() {
    let state = test_state_minimal();
    assert!(
        state.allow_jti_lease_renew("never-seen").is_err(),
        "lease_renew must not mint first cert"
    );
    state.try_reserve_jti("j-renew").unwrap();
    state.allow_jti_lease_renew("j-renew").unwrap();
    // Still reserved after refresh — a plain try_reserve must fail.
    assert!(state.try_reserve_jti("j-renew").is_err());
    // Second renew OK while still in the table.
    state.allow_jti_lease_renew("j-renew").unwrap();
}

#[test]
fn jti_reserve_release_roundtrip() {
    let state = test_state_minimal();
    state.try_reserve_jti("j1").unwrap();
    assert!(state.try_reserve_jti("j1").is_err());
    state.release_jti("j1");
    state.try_reserve_jti("j1").unwrap();
}

fn room_jti_verify_fixture() -> (AgentState, jsonwebtoken::EncodingKey, PathBuf) {
    use jsonwebtoken::{DecodingKey, EncodingKey};

    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-room-jti-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let priv_pem = work.join("jwt.key.pem");
    let pub_pem = work.join("jwt.pub.pem");
    run_openssl(
        &openssl,
        &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
    )
    .unwrap();
    run_openssl(
        &openssl,
        &[
            "rsa",
            "-in",
            priv_pem.to_str().unwrap(),
            "-pubout",
            "-out",
            pub_pem.to_str().unwrap(),
        ],
    )
    .unwrap();

    let mut state = test_state_minimal();
    state.openssl = openssl;
    let decoding = DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).expect("DecodingKey");
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());
    let encoding = EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).expect("EncodingKey");
    (state, encoding, work)
}

fn encode_alloc_claims(encoding: &jsonwebtoken::EncodingKey, room_jti: &str) -> String {
    use jsonwebtoken::{encode, Algorithm, Header};
    use serde::Serialize;

    #[derive(Serialize)]
    struct Claims<'a> {
        sub: &'a str,
        room_id: &'a str,
        role: &'a str,
        wire_cap: &'a str,
        relay_id: &'a str,
        jti: &'a str,
        room_jti: &'a str,
        exp: i64,
        iss: &'a str,
        aud: &'a str,
    }

    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-kid".into());
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    encode(
        &header,
        &Claims {
            sub: "u1",
            room_id: "r1",
            role: "guest",
            wire_cap: "wire-a",
            relay_id: "alchemy-official",
            jti: "alloc-1",
            room_jti,
            exp,
            iss: ISSUER,
            aud: AUDIENCE,
        },
        encoding,
    )
    .unwrap()
}

#[test]
fn room_jti_empty_rejected_after_decode() {
    let (state, encoding, work) = room_jti_verify_fixture();
    let token = encode_alloc_claims(&encoding, "");
    let err = state.verify_allocation(&token).unwrap_err();
    assert!(
        err.to_string().contains("room_jti"),
        "expected room_jti error, got {err:#}"
    );
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn room_jti_slash_rejected_after_decode() {
    let (state, encoding, work) = room_jti_verify_fixture();
    let token = encode_alloc_claims(&encoding, "bad/jti");
    let err = state.verify_allocation(&token).unwrap_err();
    assert!(
        err.to_string().contains("room_jti"),
        "expected room_jti error, got {err:#}"
    );
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn room_jti_claim_missing_rejected() {
    use jsonwebtoken::{encode, Algorithm, Header};
    use serde::Serialize;

    #[derive(Serialize)]
    struct ClaimsNoRoomJti<'a> {
        sub: &'a str,
        room_id: &'a str,
        role: &'a str,
        wire_cap: &'a str,
        relay_id: &'a str,
        jti: &'a str,
        exp: i64,
        iss: &'a str,
        aud: &'a str,
    }

    let (state, encoding, work) = room_jti_verify_fixture();
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-kid".into());
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let token = encode(
        &header,
        &ClaimsNoRoomJti {
            sub: "u1",
            room_id: "r1",
            role: "guest",
            wire_cap: "wire-a",
            relay_id: "alchemy-official",
            jti: "alloc-1",
            exp,
            iss: ISSUER,
            aud: AUDIENCE,
        },
        &encoding,
    )
    .unwrap();
    let err = state.verify_allocation(&token).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("allocation verify") || msg.contains("room_jti") || msg.contains("missing"),
        "expected missing room_jti decode failure, got {err:#}"
    );
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_allocate_401_jti_reused() {
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    use serde::Serialize;

    #[derive(Serialize)]
    struct Claims<'a> {
        sub: &'a str,
        room_id: &'a str,
        role: &'a str,
        wire_cap: &'a str,
        relay_id: &'a str,
        jti: &'a str,
        room_jti: &'a str,
        exp: i64,
        iss: &'a str,
        aud: &'a str,
    }

    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-jti-http-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let priv_pem = work.join("jwt.key.pem");
    let pub_pem = work.join("jwt.pub.pem");
    run_openssl(
        &openssl,
        &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
    )
    .unwrap();
    run_openssl(
        &openssl,
        &[
            "rsa",
            "-in",
            priv_pem.to_str().unwrap(),
            "-pubout",
            "-out",
            pub_pem.to_str().unwrap(),
        ],
    )
    .unwrap();

    let mut state = test_state_minimal();
    state.openssl = openssl;
    let decoding = DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).expect("DecodingKey");
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());

    let encoding = EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).expect("EncodingKey");
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-kid".into());
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let token = encode(
        &header,
        &Claims {
            sub: "u1",
            room_id: "r1",
            role: "guest",
            wire_cap: "wire-a",
            relay_id: "alchemy-official",
            jti: "reuse-me",
            room_jti: "room-jti-1",
            exp,
            iss: ISSUER,
            aud: AUDIENCE,
        },
        &encoding,
    )
    .unwrap();

    state.try_reserve_jti("reuse-me").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = handle_client(stream, &st);
    });
    let body = serde_json::json!({
        "allocation_token": token,
        "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n"
    })
    .to_string();
    let mut client = TcpStream::connect(addr).unwrap();
    let req = format!(
        "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    client.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
    assert!(resp.contains("jti_reused"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

fn throughput_http_fixture(
    limits: ThroughputLimits,
) -> (AgentState, jsonwebtoken::EncodingKey, PathBuf) {
    use jsonwebtoken::{DecodingKey, EncodingKey};

    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-throughput-http-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let priv_pem = work.join("jwt.key.pem");
    let pub_pem = work.join("jwt.pub.pem");
    run_openssl(
        &openssl,
        &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
    )
    .unwrap();
    run_openssl(
        &openssl,
        &[
            "rsa",
            "-in",
            priv_pem.to_str().unwrap(),
            "-pubout",
            "-out",
            pub_pem.to_str().unwrap(),
        ],
    )
    .unwrap();

    let mut state = test_state_minimal();
    state.openssl = openssl;
    *state.throughput.lock().unwrap() = SubjectThroughput::new(limits);
    let decoding = DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).expect("DecodingKey");
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());
    let encoding = EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).expect("EncodingKey");
    (state, encoding, work)
}

fn encode_throughput_claims(encoding: &jsonwebtoken::EncodingKey, sub: &str, jti: &str) -> String {
    use jsonwebtoken::{encode, Algorithm, Header};
    use serde::Serialize;

    #[derive(Serialize)]
    struct Claims<'a> {
        sub: &'a str,
        room_id: &'a str,
        role: &'a str,
        wire_cap: &'a str,
        relay_id: &'a str,
        jti: &'a str,
        room_jti: &'a str,
        exp: i64,
        iss: &'a str,
        aud: &'a str,
    }

    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-kid".into());
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    encode(
        &header,
        &Claims {
            sub,
            room_id: "r1",
            role: "guest",
            wire_cap: "wire-a",
            relay_id: "alchemy-official",
            jti,
            room_jti: "room-jti-1",
            exp,
            iss: ISSUER,
            aud: AUDIENCE,
        },
        encoding,
    )
    .unwrap()
}

fn post_allocate_with_state(state: AgentState, body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = handle_client(stream, &st);
    });
    let mut client = TcpStream::connect(addr).unwrap();
    let req = format!(
        "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    client.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    resp
}

fn stub_csr_allocate_body(token: &str) -> String {
    serde_json::json!({
        "allocation_token": token,
        "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n"
    })
    .to_string()
}

#[test]
fn http_allocate_429_when_sub_throughput_exceeded() {
    let (state, encoding, work) = throughput_http_fixture(ThroughputLimits {
        short_window: Duration::from_secs(10),
        long_window: Duration::from_secs(60),
        sub_short: 1,
        sub_long: 100,
        ip_short: 100,
        ip_long: 100,
    });
    state
        .hit_throughput("u1", IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        .unwrap();
    let token = encode_throughput_claims(&encoding, "u1", "throughput-1");
    let resp = post_allocate_with_state(state, &stub_csr_allocate_body(&token));
    assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
    assert!(resp.contains("rate_limited"), "{resp}");
    assert!(resp.to_ascii_lowercase().contains("retry-after:"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_allocate_other_sub_not_blocked_by_peer_sub_limit() {
    let (state, encoding, work) = throughput_http_fixture(ThroughputLimits {
        short_window: Duration::from_secs(10),
        long_window: Duration::from_secs(60),
        sub_short: 1,
        sub_long: 100,
        ip_short: 100,
        ip_long: 100,
    });
    state
        .hit_throughput("u1", IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        .unwrap();
    let token = encode_throughput_claims(&encoding, "u2", "throughput-other");
    let resp = post_allocate_with_state(state, &stub_csr_allocate_body(&token));
    // Wired path must not 429 for a different sub (openssl may still fail on stub CSR).
    assert!(!resp.starts_with("HTTP/1.1 429"), "{resp}");
    assert!(!resp.contains("rate_limited"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_allocate_429_when_ip_throughput_exceeded() {
    let (state, encoding, work) = throughput_http_fixture(ThroughputLimits {
        short_window: Duration::from_secs(10),
        long_window: Duration::from_secs(60),
        sub_short: 100,
        sub_long: 100,
        ip_short: 1,
        ip_long: 100,
    });
    // Fill loopback IP bucket; HTTP peer is also 127.0.0.1.
    state
        .hit_throughput("seed", IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        .unwrap();
    let token = encode_throughput_claims(&encoding, "other-sub", "throughput-ip");
    let resp = post_allocate_with_state(state, &stub_csr_allocate_body(&token));
    assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
    assert!(resp.contains("rate_limited"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

fn post_allocate_body(body: &[u8]) -> String {
    let state = test_state_minimal();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = handle_client(stream, &st);
    });
    let mut client = TcpStream::connect(addr).unwrap();
    let req = format!(
        "POST /v1/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    client.write_all(req.as_bytes()).unwrap();
    client.write_all(body).unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    resp
}

#[test]
fn http_allocate_400_when_csr_pem_field_missing() {
    let resp = post_allocate_body(br#"{"allocation_token":"x"}"#);
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("csr_pem_required"), "{resp}");
    assert!(!resp.contains("invalid_json"), "{resp}");
}

#[test]
fn http_allocate_400_when_csr_pem_blank() {
    let resp = post_allocate_body(br#"{"allocation_token":"x","csr_pem":"  "}"#);
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("csr_pem_required"), "{resp}");
}

#[test]
fn http_allocate_400_when_csr_pem_null() {
    let resp = post_allocate_body(br#"{"allocation_token":"x","csr_pem":null}"#);
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("csr_pem_required"), "{resp}");
    assert!(!resp.contains("invalid_json"), "{resp}");
}

#[test]
fn ensure_bound_loopback_accepts_127() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    ensure_bound_loopback(&listener).expect("loopback bind");
}

#[test]
fn ensure_bound_loopback_rejects_unspecified() {
    // `0.0.0.0:0` binds all interfaces; local_addr is not loopback.
    let listener = TcpListener::bind("0.0.0.0:0").unwrap();
    let err = ensure_bound_loopback(&listener).unwrap_err().to_string();
    assert!(err.contains("not loopback"), "{err}");
}

fn make_client_csr(openssl: &Path, work: &Path) -> String {
    let key = work.join("client.key.pem");
    let csr = work.join("client.csr.pem");
    run_openssl(
        openssl,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            key.to_str().unwrap(),
            "-out",
            csr.to_str().unwrap(),
            "-subj",
            "/CN=alchemy-ephemeral-request",
        ],
    )
    .unwrap();
    fs::read_to_string(&csr).unwrap()
}

#[test]
fn sign_csr_not_after_matches_ttl_and_forces_cn() {
    let openssl = openssl_bin();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work = std::env::temp_dir().join(format!("alchemy-relay-agent-test-{stamp}"));
    fs::create_dir_all(&work).unwrap();
    let ca_key = work.join("ca.key.pem");
    let ca_cert = work.join("ca.cert.pem");
    run_openssl(
        &openssl,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            ca_key.to_str().unwrap(),
            "-out",
            ca_cert.to_str().unwrap(),
            "-days",
            "1",
            "-subj",
            "/CN=alchemy-test-client-ca",
        ],
    )
    .unwrap();

    let state = AgentState {
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
        relay_id: "alchemy-official".into(),
        wt_endpoint: "https://gateway.example/wt".into(),
        client_ca_cert: ca_cert,
        client_ca_key: ca_key,
        work_dir: work.join("issue"),
        cache: RwLock::new(KeyCache {
            keys: HashMap::new(),
            fetched_at: Instant::now(),
        }),
        openssl: openssl.clone(),
        cert_issue_lock: Mutex::new(()),
        in_flight: Arc::new(Mutex::new(0)),
        connections: Arc::new(Mutex::new(0)),
        jti_seen: Mutex::new(JtiDedupe::new()),
        unknown_kid_until: Mutex::new(HashMap::new()),
        throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        capacity: Mutex::new(AllocationCapacity::default()),
    };
    fs::create_dir_all(&state.work_dir).unwrap();

    let csr_pem = make_client_csr(&openssl, &work);
    let before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (cert_pem, ca_pem) = state.sign_csr(&csr_pem, "guest").expect("sign");
    let after = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(ca_pem.contains("BEGIN CERTIFICATE"));
    assert!(
        !cert_pem.contains("PRIVATE KEY"),
        "signed cert must not embed a private key"
    );

    let cert_path = work.join("issued.pem");
    fs::write(&cert_path, &cert_pem).unwrap();
    let out = Command::new(&openssl)
        .args([
            "x509",
            "-in",
            cert_path.to_str().unwrap(),
            "-noout",
            "-enddate",
            "-subject",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(CN_GUEST),
        "forced CN missing in subject: {text}"
    );
    let enddate_line = text
        .lines()
        .find(|l| l.starts_with("notAfter="))
        .expect("enddate line");
    let parsed = parse_openssl_enddate(enddate_line.trim());
    let lo = before + CERT_TTL_SECS - 30;
    let hi = after + CERT_TTL_SECS + 30;
    assert!(
        parsed >= lo && parsed <= hi,
        "NotAfter unix={parsed} expected in [{lo},{hi}]; raw={text}"
    );

    let resp = AllocateResponse {
        role: "guest".into(),
        room_id: "r1".into(),
        wire_cap: "w".into(),
        cert_pem,
        ca_pem,
        expires_in: CERT_TTL_SECS,
        cn: CN_GUEST.into(),
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(
        !json.contains("key_pem"),
        "AllocateResponse must not serialize key_pem: {json}"
    );

    let _ = fs::remove_dir_all(&work);
}

fn parse_openssl_enddate(line: &str) -> u64 {
    // "notAfter=Nov  1 14:45:03 2026 GMT"
    let s = line
        .strip_prefix("notAfter=")
        .unwrap_or(line)
        .trim()
        .trim_end_matches(" GMT")
        .trim_end_matches(" UTC");
    // Use openssl itself to convert to unix when available is hard; parse month.
    let parts: Vec<&str> = s.split_whitespace().collect();
    assert!(parts.len() >= 4, "bad enddate {s}");
    let mon = match parts[0] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        other => panic!("month {other}"),
    };
    let day: u64 = parts[1].parse().unwrap();
    let time = parts[2];
    let year: i32 = parts[3].parse().unwrap();
    let hm: Vec<u64> = time.split(':').map(|x| x.parse().unwrap()).collect();
    civil_to_unix(year, mon, day, hm[0], hm[1], hm[2])
}

fn civil_to_unix(y: i32, m: u64, d: u64, hh: u64, mm: u64, ss: u64) -> u64 {
    // Inverse of asn1 path via days since epoch (Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era as i64) * 146_097 + (doe as i64) - 719_468;
    (days as u64) * 86_400 + hh * 3600 + mm * 60 + ss
}
