use super::*;
use alchemy_protocol::wt_ticket::{load_shared_vectors, VECTOR_NOW_UNIX};
use jsonwebtoken::{encode, Algorithm, DecodingKey, EncodingKey, Header};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Instant;

use crate::capacity::AllocationCapacity;
use crate::openssl_version;
use crate::throughput::{SubjectThroughput, ThroughputLimits};
use crate::{run_openssl, JtiDedupe, KeyCache};

fn openssl_bin() -> PathBuf {
    if let Ok(p) = std::env::var("OPENSSL_BIN") {
        let bin = PathBuf::from(p);
        openssl_version::ensure_supported(&bin).expect("OPENSSL_BIN");
        return bin;
    }
    let mut cands = vec!["openssl"];
    if cfg!(windows) {
        cands.push(r"C:\Program Files\Git\usr\bin\openssl.exe");
        cands.push(r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe");
    }
    for cand in cands {
        if openssl_version::ensure_supported(Path::new(cand)).is_ok() {
            return PathBuf::from(cand);
        }
    }
    panic!("no usable OpenSSL; set OPENSSL_BIN");
}

fn test_state(wt_endpoint: &str) -> AgentState {
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-wt-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    AgentState {
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
        relay_id: "alchemy-official".into(),
        wt_endpoint: wt_endpoint.into(),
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
fn wt_guest_subject_embeds_sub_and_spk() {
    let s = wt_guest_subject(
        "11111111-2222-3333-4444-555555555555",
        Some("66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925"),
    )
    .unwrap();
    assert!(s.starts_with(&format!("/CN={CN_GUEST}/UID=")));
    assert!(s.contains("serialNumber=66687aad"));
    assert!(wt_guest_subject("bad/sub", None).is_err());
}

#[test]
fn protocol_vectors_gate_claim_finish() {
    for v in load_shared_vectors() {
        let result = finish_wt_claims_mode(
            &v.claims,
            &v.wt_endpoint,
            v.now_unix,
            ClaimTimeMode::FreshExp,
        );
        if v.expect_accept {
            assert!(result.is_ok(), "vector {} {:?}", v.id, result);
        } else {
            let reason = v.reason.as_deref().expect("reject reason");
            match result {
                Err(r) => assert_eq!(r.as_str(), reason, "vector {}", v.id),
                Ok(_) => panic!("vector {} expected reject({})", v.id, reason),
            }
        }
    }
}

#[derive(Serialize)]
struct WtClaims<'a> {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    spk_hash: Option<&'a str>,
}

fn rsa_pair(work: &Path, openssl: &Path) -> (EncodingKey, DecodingKey) {
    let priv_pem = work.join("jwt.key.pem");
    let pub_pem = work.join("jwt.pub.pem");
    run_openssl(
        openssl,
        &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
    )
    .unwrap();
    run_openssl(
        openssl,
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
    (
        EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).unwrap(),
        DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).unwrap(),
    )
}

fn encode_wt(encoding: &EncodingKey, claims: &WtClaims<'_>) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-kid".into());
    encode(&header, claims, encoding).unwrap()
}

fn post_wt(state: AgentState, body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let st = Arc::new(state);
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = crate::handle_client(stream, &st);
    });
    let mut client = TcpStream::connect(addr).unwrap();
    let req = format!(
        "POST /v1/wt/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    client.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    resp
}

#[test]
fn http_wt_allocate_400_without_ticket() {
    let state = test_state("https://gateway.example/wt");
    let resp = post_wt(
        state,
        r#"{"csr_pem":"-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----","room_id":"demo-room","wire_cap":"wirecap01abcdef"}"#,
    );
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("wt_ticket_required"), "{resp}");
}

#[test]
fn http_wt_allocate_rejects_protocol_reject_vectors_as_jwt() {
    let endpoint = "https://gateway.example/wt";
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-wt-vec-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let (encoding, decoding) = rsa_pair(&work, &openssl);

    let state = test_state(endpoint);
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());

    // Shared vector `false_aud` claims, with wall-clock exp so JWT crypto is not the reject reason.
    let shared = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "false_aud")
        .expect("false_aud vector");
    assert_eq!(shared.now_unix, VECTOR_NOW_UNIX);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let aud = shared.claims.get("aud").and_then(|v| v.as_str()).unwrap();
    let sub = shared.claims.get("sub").and_then(|v| v.as_str()).unwrap();
    let room_id = shared
        .claims
        .get("room_id")
        .and_then(|v| v.as_str())
        .unwrap();
    let wire_cap = shared
        .claims
        .get("wire_cap")
        .and_then(|v| v.as_str())
        .unwrap();
    let false_aud = encode_wt(
        &encoding,
        &WtClaims {
            iss: ISSUER,
            aud,
            sub,
            room_id,
            wire_cap,
            role: "guest",
            jti: "tamper-aud-1",
            iat: now,
            exp: now + 300,
            renewable_until: now + 8 * 3600,
            spk_hash: None,
        },
    );
    let body = serde_json::json!({
        "wt_ticket": false_aud,
        "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
        "room_id": room_id,
        "wire_cap": wire_cap,
    })
    .to_string();
    let resp = post_wt(state, &body);
    assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
    assert!(resp.contains("invalid_wt_ticket"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_wt_allocate_401_tampered_signature() {
    let endpoint = "https://gateway.example/wt";
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-wt-tamper-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let (encoding, decoding) = rsa_pair(&work, &openssl);
    let state = test_state(endpoint);
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut token = encode_wt(
        &encoding,
        &WtClaims {
            iss: ISSUER,
            aud: endpoint,
            sub: "11111111-2222-3333-4444-555555555555",
            room_id: "demo-room",
            wire_cap: "wirecap01abcdef",
            role: "guest",
            jti: "tamper-sig-1",
            iat: now,
            exp: now + 300,
            renewable_until: now + 8 * 3600,
            spk_hash: None,
        },
    );
    // Flip last char of signature segment.
    if let Some(last) = token.pop() {
        token.push(if last == 'A' { 'B' } else { 'A' });
    }
    let body = serde_json::json!({
        "wt_ticket": token,
        "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
        "room_id": "demo-room",
        "wire_cap": "wirecap01abcdef",
    })
    .to_string();
    let resp = post_wt(state, &body);
    assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
    assert!(resp.contains("invalid_wt_ticket"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_wt_allocate_400_wire_cap_mismatch() {
    let endpoint = "https://gateway.example/wt";
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-wt-wire-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let (encoding, decoding) = rsa_pair(&work, &openssl);
    let state = test_state(endpoint);
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let token = encode_wt(
        &encoding,
        &WtClaims {
            iss: ISSUER,
            aud: endpoint,
            sub: "11111111-2222-3333-4444-555555555555",
            room_id: "demo-room",
            wire_cap: "wirecap01abcdef",
            role: "guest",
            jti: "wire-mismatch-1",
            iat: now,
            exp: now + 300,
            renewable_until: now + 8 * 3600,
            spk_hash: None,
        },
    );
    let body = serde_json::json!({
        "wt_ticket": token,
        "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
        "room_id": "demo-room",
        "wire_cap": "otherwirecap0001",
    })
    .to_string();
    let resp = post_wt(state, &body);
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("wire_cap_mismatch"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_wt_allocate_400_other_room_id() {
    let endpoint = "https://gateway.example/wt";
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-wt-room-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&work).unwrap();
    let (encoding, decoding) = rsa_pair(&work, &openssl);
    let state = test_state(endpoint);
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let token = encode_wt(
        &encoding,
        &WtClaims {
            iss: ISSUER,
            aud: endpoint,
            sub: "11111111-2222-3333-4444-555555555555",
            room_id: "demo-room",
            wire_cap: "wirecap01abcdef",
            role: "guest",
            jti: "room-mismatch-1",
            iat: now,
            exp: now + 300,
            renewable_until: now + 8 * 3600,
            spk_hash: None,
        },
    );
    let body = serde_json::json!({
        "wt_ticket": token,
        "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
        "room_id": "other-room",
        "wire_cap": "wirecap01abcdef",
    })
    .to_string();
    let resp = post_wt(state, &body);
    assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
    assert!(resp.contains("room_id_mismatch"), "{resp}");
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn http_wt_allocate_ok_signs_guest_cert_with_identity() {
    let endpoint = "https://gateway.example/wt";
    let openssl = openssl_bin();
    let work = std::env::temp_dir().join(format!(
        "alchemy-relay-wt-ok-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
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

    let (encoding, decoding) = rsa_pair(&work, &openssl);
    let mut state = test_state(endpoint);
    state.client_ca_cert = ca_cert.clone();
    state.client_ca_key = ca_key;
    state.work_dir = work.join("issue");
    fs::create_dir_all(&state.work_dir).unwrap();
    let mut keys = HashMap::new();
    keys.insert("test-kid".into(), decoding);
    state.install_jwks_for_test(keys, Instant::now());
    let openssl_for_check = state.openssl.clone();

    let csr_pem = {
        let key = work.join("client.key.pem");
        let csr = work.join("client.csr.pem");
        run_openssl(
            &openssl,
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
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let sub = "11111111-2222-3333-4444-555555555555";
    let spk = "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925";
    let token = encode_wt(
        &encoding,
        &WtClaims {
            iss: ISSUER,
            aud: endpoint,
            sub,
            room_id: "demo-room",
            wire_cap: "wirecap01abcdef",
            role: "guest",
            jti: "ok-jti-1",
            iat: now,
            exp: now + 300,
            renewable_until: now + 8 * 3600,
            spk_hash: Some(spk),
        },
    );
    let body = serde_json::json!({
        "wt_ticket": token,
        "csr_pem": csr_pem,
        "room_id": "demo-room",
        "wire_cap": "wirecap01abcdef",
    })
    .to_string();
    let before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let resp = post_wt(state, &body);
    let after = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    let json_start = resp.find('{').expect("json body");
    let parsed: WtAllocateResponse = serde_json::from_str(&resp[json_start..]).unwrap();
    assert_eq!(parsed.cn, CN_GUEST);
    assert_eq!(parsed.sub, sub);
    assert_eq!(parsed.spk_hash.as_deref(), Some(spk));
    assert_eq!(parsed.ticket_jti, "ok-jti-1");
    assert_eq!(parsed.expires_in, CERT_TTL_SECS);
    assert!(!serde_json::to_string(&parsed).unwrap().contains("key_pem"));

    let cert_path = work.join("issued.pem");
    fs::write(&cert_path, &parsed.cert_pem).unwrap();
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
    assert!(text.contains(CN_GUEST), "CN missing: {text}");
    assert!(text.contains(sub), "sub value missing from subject: {text}");
    assert!(
        text.contains(spk),
        "spk_hash value missing from subject: {text}"
    );
    let enddate_line = text
        .lines()
        .find(|l| l.starts_with("notAfter="))
        .expect("enddate");
    let parsed = parse_openssl_enddate(enddate_line.trim());
    let lo = before + CERT_TTL_SECS - 30;
    let hi = after + CERT_TTL_SECS + 30;
    assert!(
        parsed >= lo && parsed <= hi,
        "NotAfter unix={parsed} expected in [{lo},{hi}]; raw={text}"
    );
    let _ = openssl_for_check;
    let _ = ca_cert;
    let _ = fs::remove_dir_all(&work);
}

fn parse_openssl_enddate(line: &str) -> u64 {
    let s = line
        .strip_prefix("notAfter=")
        .unwrap_or(line)
        .trim()
        .trim_end_matches(" GMT")
        .trim_end_matches(" UTC");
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
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era as i64) * 146_097 + (doe as i64) - 719_468;
    (days as u64) * 86_400 + hh * 3600 + mm * 60 + ss
}
