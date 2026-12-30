use super::super::timing::{hard_expire_deadline, hard_expire_deadline_wall};
use super::auth_session::{
    parent_broker_expires_in_from_env_parse, resolve_auth_login_credentials,
};
use super::host_token::{
    fetch_host_token_for_refresh, is_tos_reconsent_body, parse_room_visibility,
    room_token_env_bypass_from, ROOM_VISIBILITY_ALLOWED, TOS_RECONSENT_REQUIRED,
};
use super::*;
use anyhow::anyhow;
use base64::Engine;
use std::time::{Duration, Instant, SystemTime};

#[test]
fn tos_reconsent_refusal_is_recognized_through_context_chain() {
    assert!(is_tos_reconsent_body(
        r#"{"error":"tos_reconsent_required"}"#
    ));
    assert!(!is_tos_reconsent_body(r#"{"error":"sub_denied"}"#));

    let err = anyhow!("{TOS_RECONSENT_REQUIRED} (403): agree; body={{}}")
        .context("bootstrap auth → host Room Token → HostAttestation");
    assert!(is_tos_reconsent_error(&err));

    let other = anyhow!("host Room Token forbidden (not active host): {{}}")
        .context("bootstrap auth → host Room Token → HostAttestation");
    assert!(!is_tos_reconsent_error(&other));
}

#[test]
fn parse_room_visibility_allowlist() {
    assert_eq!(parse_room_visibility("friends_plus"), Some("friends_plus"));
    assert_eq!(parse_room_visibility("  lan "), Some("lan"));
    assert_eq!(parse_room_visibility("nope"), None);
    assert_eq!(parse_room_visibility(""), None);
    assert_eq!(parse_room_visibility("public"), Some("public"));
}

#[test]
fn room_visibility_allowlist_matches_client_access_level_set() {
    // Drift guard vs client `access_level::AccessLevel::ALL` / world Visibility.
    // Order here is env allowlist (unsorted membership); set equality matters.
    let mut got: Vec<&str> = ROOM_VISIBILITY_ALLOWED.to_vec();
    got.sort_unstable();
    let mut want = vec![
        "followers",
        "followers_plus",
        "friends",
        "friends_plus",
        "lan",
        "private",
        "public",
    ];
    want.sort_unstable();
    assert_eq!(got, want);
}

#[test]
fn release_credentials_fail_closed_without_env() {
    let err = resolve_auth_login_credentials(None, None, false).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("AUTH_USER"));
    assert!(!msg.contains("Password1"));
    assert!(!msg.contains("alice"));
}

#[test]
fn release_credentials_require_password_when_user_set() {
    let err = resolve_auth_login_credentials(Some("bob".into()), None, false).unwrap_err();
    assert!(err.to_string().contains("AUTH_PASSWORD"));
    assert!(!err.to_string().contains("Password1"));
}

#[test]
#[cfg(debug_assertions)]
fn debug_seed_allowed_when_flag_set() {
    let (user, password) =
        resolve_auth_login_credentials(None, None, true).expect("seed ok in debug");
    assert_eq!(user, "alice");
    assert_eq!(password, "Password1");
}

#[test]
#[cfg(not(debug_assertions))]
fn release_build_rejects_allow_seed_flag() {
    let err = resolve_auth_login_credentials(None, None, true).unwrap_err();
    assert!(!err.to_string().contains("Password1"));
    assert!(!err.to_string().contains("alice"));
}

#[test]
fn room_token_env_bypass_release_closed() {
    assert!(room_token_env_bypass_from(Some("tok".into()), false).is_none());
    assert_eq!(
        room_token_env_bypass_from(Some("tok".into()), true).as_deref(),
        Some("tok")
    );
    assert!(room_token_env_bypass_from(Some("".into()), true).is_none());
}

fn soft(
    auth_mono: Option<Instant>,
    auth_wall: Option<SystemTime>,
    host_mono: Instant,
    host_wall: Option<SystemTime>,
    attest_mono: Instant,
    attest_wall: Option<SystemTime>,
) -> CredentialSoftDeadlines {
    CredentialSoftDeadlines {
        auth_mono,
        auth_wall,
        host_mono,
        host_wall,
        attest_mono,
        attest_wall,
    }
}

#[test]
fn plan_refresh_none_when_nothing_due() {
    let now = Instant::now();
    let wall = SystemTime::now();
    assert!(plan_credential_refresh(
        now,
        wall,
        soft(
            Some(now + Duration::from_secs(10)),
            Some(wall + Duration::from_secs(10)),
            now + Duration::from_secs(10),
            Some(wall + Duration::from_secs(10)),
            now + Duration::from_secs(10),
            Some(wall + Duration::from_secs(10)),
        ),
    )
    .is_none());
    assert!(plan_credential_refresh(
        now,
        wall,
        soft(
            None,
            None,
            now + Duration::from_secs(10),
            Some(wall + Duration::from_secs(10)),
            now + Duration::from_secs(10),
            Some(wall + Duration::from_secs(10)),
        ),
    )
    .is_none());
}

#[test]
fn plan_refresh_auth_due_implies_host_not_attest() {
    let now = Instant::now();
    let wall = SystemTime::now();
    let plan = plan_credential_refresh(
        now,
        wall,
        soft(
            Some(now - Duration::from_secs(1)),
            None,
            now + Duration::from_secs(60),
            None,
            now + Duration::from_secs(60),
            None,
        ),
    )
    .expect("due");
    assert_eq!(
        plan,
        CredentialRefreshPlan {
            refresh_auth: true,
            refresh_host: true,
            refresh_attest: false,
        }
    );
}

#[test]
fn plan_refresh_host_only_skips_attest() {
    let now = Instant::now();
    let wall = SystemTime::now();
    let plan = plan_credential_refresh(
        now,
        wall,
        soft(
            Some(now + Duration::from_secs(60)),
            None,
            now - Duration::from_secs(1),
            None,
            now + Duration::from_secs(60),
            None,
        ),
    )
    .expect("due");
    assert_eq!(
        plan,
        CredentialRefreshPlan {
            refresh_auth: false,
            refresh_host: true,
            refresh_attest: false,
        }
    );
}

#[test]
fn plan_refresh_attest_only() {
    let now = Instant::now();
    let wall = SystemTime::now();
    let plan = plan_credential_refresh(
        now,
        wall,
        soft(
            None,
            None,
            now + Duration::from_secs(60),
            None,
            now - Duration::from_secs(1),
            None,
        ),
    )
    .expect("due");
    assert_eq!(
        plan,
        CredentialRefreshPlan {
            refresh_auth: false,
            refresh_host: false,
            refresh_attest: true,
        }
    );
}

#[test]
fn plan_refresh_all_layers_when_all_due() {
    let now = Instant::now();
    let wall = SystemTime::now();
    let plan = plan_credential_refresh(now, wall, soft(Some(now), None, now, None, now, None))
        .expect("due");
    assert_eq!(
        plan,
        CredentialRefreshPlan {
            refresh_auth: true,
            refresh_host: true,
            refresh_attest: true,
        }
    );
}

#[test]
fn plan_refresh_auth_due_when_wall_passes_mono_future() {
    // Issue #311 path b: Instant still inside soft TTL, wall JWT soft-due.
    let now = Instant::now();
    let wall = SystemTime::now();
    let plan = plan_credential_refresh(
        now,
        wall,
        soft(
            Some(now + Duration::from_secs(3600)),
            Some(wall - Duration::from_secs(1)),
            now + Duration::from_secs(3600),
            Some(wall + Duration::from_secs(3600)),
            now + Duration::from_secs(3600),
            Some(wall + Duration::from_secs(3600)),
        ),
    )
    .expect("wall auth due");
    assert!(plan.refresh_auth);
    assert!(plan.refresh_host);
    assert!(!plan.refresh_attest);
}

#[test]
fn invalid_auth_token_error_detects_typed_401() {
    assert!(body_is_invalid_auth_token(
        r#"{"error":"invalid_auth_token"}"#
    ));
    assert!(!body_is_invalid_auth_token(r#"{"error":"room_exists"}"#));
    assert!(!body_is_invalid_auth_token("not-json"));

    let err: anyhow::Error = AuthRejectedError {
        status: 401,
        body: r#"{"error":"invalid_auth_token"}"#.into(),
        stage: "create_room",
    }
    .into();
    let wrapped = err.context("refresh host Room Token");
    assert!(is_invalid_auth_token_error(&wrapped));

    // String-only messages must not trigger path-b retry (typed only).
    let plain = anyhow!("create room failed status=401 body={{\"error\":\"invalid_auth_token\"}}");
    assert!(!is_invalid_auth_token_error(&plain));

    let wrong_status: anyhow::Error = AuthRejectedError {
        status: 403,
        body: r#"{"error":"invalid_auth_token"}"#.into(),
        stage: "issue_host_token",
    }
    .into();
    assert!(!is_invalid_auth_token_error(&wrong_status));
}

fn test_chain(source: AuthCredentialSource) -> HostCredentialChain {
    let pop = alchemy_protocol::wire_crypto::generate_signing_key();
    let wall_soft = SystemTime::now() + Duration::from_secs(120);
    let wall_hard = SystemTime::now() + Duration::from_secs(300);
    HostCredentialChain {
        auth: HostAuthSession {
            access_token: "old".into(),
            refresh_token: Some("rt".into()),
            expires_in: 60,
            source,
        },
        auth_refresh_at: None,
        auth_refresh_wall_at: None,
        auth_hard_expire_at: hard_expire_deadline(60),
        auth_hard_expire_wall_at: hard_expire_deadline_wall(60),
        host_token: "host".into(),
        pop_key: pop.clone(),
        host_sub: "sub".into(),
        host_refresh_at: Instant::now() + Duration::from_secs(120),
        host_refresh_wall_at: wall_soft,
        host_hard_expire_at: Instant::now() + Duration::from_secs(300),
        host_hard_expire_wall_at: wall_hard,
        host_attestation: "att".into(),
        host_generation: 1,
        attest_refresh_at: Instant::now() + Duration::from_secs(120),
        attest_refresh_wall_at: wall_soft,
        attest_hard_expire_at: Instant::now() + Duration::from_secs(300),
        attest_hard_expire_wall_at: wall_hard,
        wire_cap: "cap".into(),
        room_key: [0u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        room_key_epoch: 0,
        room_key_prev: None,
        allocation_token: String::new(),
        http_auth: SharedHostHttpAuth::new("host".into(), pop, "sub".into()),
    }
}

#[test]
fn apply_parent_auth_push_sets_broker_and_hard_expiry() {
    let mut chain = test_chain(AuthCredentialSource::ParentBroker);
    let changed = chain
        .apply_parent_auth_push(&alchemy_protocol::host_ipc::AuthPush {
            expires_in: 900,
            access_jwt: "new.jwt.here".into(),
        })
        .expect("ParentBroker accepts push");
    assert!(changed);
    assert_eq!(chain.auth.access_token, "new.jwt.here");
    assert!(chain.auth.refresh_token.is_none());
    assert_eq!(chain.auth.source, AuthCredentialSource::ParentBroker);
    assert!(chain.auth_refresh_at.is_none());
    assert!(chain.auth_hard_expire_at.is_some());
    assert!(chain.host_refresh_at <= Instant::now());
}

#[test]
fn apply_parent_auth_push_rejects_password_session() {
    // Documents IPC OK ≠ applied: inbox may have ACKed, but PasswordSession
    // rejects here and the push is already consumed (parent must not push durable hosts).
    let mut chain = test_chain(AuthCredentialSource::PasswordSession);
    let err = chain
        .apply_parent_auth_push(&alchemy_protocol::host_ipc::AuthPush {
            expires_in: 900,
            access_jwt: "new.jwt.here".into(),
        })
        .expect_err("PasswordSession must reject");
    assert!(err.to_string().contains("ParentBroker"));
    assert_eq!(chain.auth.access_token, "old");
    assert_eq!(chain.auth.refresh_token.as_deref(), Some("rt"));
    assert_eq!(chain.auth.source, AuthCredentialSource::PasswordSession);
}

#[test]
fn parent_broker_expires_in_parse_rejects_missing_or_zero() {
    // Missing EXPIRES_IN must not become 1 (parent spawn + child bootstrap both fail-closed).
    assert!(parent_broker_expires_in_from_env_parse(None).is_none());
    assert!(parent_broker_expires_in_from_env_parse(Some("".into())).is_none());
    assert!(parent_broker_expires_in_from_env_parse(Some("0".into())).is_none());
    assert!(parent_broker_expires_in_from_env_parse(Some("nope".into())).is_none());
    assert_eq!(
        parent_broker_expires_in_from_env_parse(Some("90".into())),
        Some(90)
    );
}

#[test]
fn parent_broker_push_schedules_host_token_refresh_plan() {
    // Regression: AUTH_PUSH must make the next credential plan refresh_host (new Bearer).
    let mut chain = test_chain(AuthCredentialSource::ParentBroker);
    chain
        .apply_parent_auth_push(&alchemy_protocol::host_ipc::AuthPush {
            expires_in: 600,
            access_jwt: "brokered.jwt".into(),
        })
        .unwrap();
    let now = Instant::now();
    let wall = SystemTime::now();
    let plan = plan_credential_refresh(now, wall, CredentialSoftDeadlines::from_chain(&chain))
        .expect("host soft-due after push");
    assert!(!plan.refresh_auth);
    assert!(plan.refresh_host);
    assert_eq!(chain.auth.access_token, "brokered.jwt");
}

fn read_http_request_head_and_body(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read as _;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let mut header_end = None;
    let mut content_length = 0usize;
    loop {
        let n = stream.read(&mut chunk).expect("read request");
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..n]);
        if header_end.is_none() {
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
                let headers = String::from_utf8_lossy(&raw[..pos]);
                for line in headers.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_length = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
            }
        }
        if let Some(end) = header_end {
            if raw.len() >= end + content_length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

fn spawn_mock_world(
    responses: Vec<(&'static str, String)>,
) -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::Write as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock world");
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking mock world");
    let addr = listener.local_addr().expect("mock world addr");
    let handle = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for (status_line, body) in responses {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "mock world timed out waiting for request #{}",
                            seen.len() + 1
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(err) => panic!("accept request failed: {err}"),
                }
            };
            stream
                .set_nonblocking(false)
                .expect("set_nonblocking stream");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("set_read_timeout");
            let req = read_http_request_head_and_body(&mut stream);
            let first_line = req.lines().next().unwrap_or_default();
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or_default();
            let path = parts.next().unwrap_or_default();
            seen.push(format!("{method} {path}"));
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).expect("write response");
            let _ = stream.flush();
        }
        seen
    });
    (format!("http://{addr}"), handle)
}

fn mock_token_json() -> String {
    let room_key_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode([7u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]);
    serde_json::json!({
        "token": "mock.host.jwt",
        "expires_in": 300,
        "wire_cap": "mock-wire-cap",
        "room_key": room_key_b64,
        "room_key_epoch": 1,
        "allocation_token": ""
    })
    .to_string()
}

#[test]
fn fetch_host_token_for_refresh_skips_room_create_when_room_exists() {
    let (url, handle) = spawn_mock_world(vec![("200 OK", mock_token_json())]);
    let bundle = fetch_host_token_for_refresh(&url, "r1", "auth-jwt", None)
        .expect("refresh should succeed without creating room");
    assert_eq!(bundle.token, "mock.host.jwt");
    let seen = handle.join().expect("mock world thread");
    assert_eq!(seen, vec!["POST /api/v1/rooms/r1/tokens"]);
}

#[test]
fn fetch_host_token_for_refresh_recreates_room_once_on_404() {
    let (url, handle) = spawn_mock_world(vec![
        ("404 Not Found", r#"{"error":"room_not_found"}"#.to_string()),
        ("201 Created", r#"{"room_id":"r1"}"#.to_string()),
        ("200 OK", mock_token_json()),
    ]);
    let bundle = fetch_host_token_for_refresh(&url, "r1", "auth-jwt", None)
        .expect("refresh should recreate room on 404 and succeed");
    assert_eq!(bundle.token, "mock.host.jwt");
    let seen = handle.join().expect("mock world thread");
    assert_eq!(
        seen,
        vec![
            "POST /api/v1/rooms/r1/tokens",
            "POST /api/v1/rooms",
            "POST /api/v1/rooms/r1/tokens",
        ]
    );
}

#[test]
fn fetch_host_token_for_refresh_fails_if_still_404_after_recreate() {
    let (url, handle) = spawn_mock_world(vec![
        ("404 Not Found", r#"{"error":"room_not_found"}"#.to_string()),
        ("201 Created", r#"{"room_id":"r1"}"#.to_string()),
        ("404 Not Found", r#"{"error":"room_not_found"}"#.to_string()),
    ]);
    let err = fetch_host_token_for_refresh(&url, "r1", "auth-jwt", None)
        .expect_err("must fail after single recreate retry");
    assert!(err.to_string().contains("room not found after create"));
    let seen = handle.join().expect("mock world thread");
    assert_eq!(
        seen,
        vec![
            "POST /api/v1/rooms/r1/tokens",
            "POST /api/v1/rooms",
            "POST /api/v1/rooms/r1/tokens",
        ]
    );
}

#[test]
fn pipe_broker_jwt_becomes_parent_broker_without_env_token() {
    if std::env::var("ALCHEMY_AUTH_TOKEN")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
        || std::env::var("AUTH_USER")
            .ok()
            .is_some_and(|s| !s.trim().is_empty())
    {
        return;
    }
    let broker = alchemy_protocol::host_ipc::ParentBrokerBootstrap {
        expires_in: 600,
        access_jwt: "hdr.payload.sig".into(),
    };
    let sess = match fetch_auth_session_with_pipe_broker("http://127.0.0.1:1", Some(&broker)) {
        Ok(sess) => sess,
        Err(err) => panic!("pipe ParentBroker JWT: {err:#}"),
    };
    assert_eq!(sess.source, AuthCredentialSource::ParentBroker);
    assert_eq!(sess.expires_in, 600);
    assert_eq!(sess.access_token, "hdr.payload.sig");
    assert!(sess.refresh_token.is_none());
}

#[test]
fn fetch_host_token_bootstrap_creates_room_before_token() {
    let (url, handle) = spawn_mock_world(vec![
        ("201 Created", r#"{"room_id":"r1"}"#.to_string()),
        ("200 OK", mock_token_json()),
    ]);
    let bundle = fetch_host_token(&url, "r1", "auth-jwt", None)
        .expect("bootstrap should create room then issue token");
    assert_eq!(bundle.token, "mock.host.jwt");
    let seen = handle.join().expect("mock world thread");
    assert_eq!(
        seen,
        vec!["POST /api/v1/rooms", "POST /api/v1/rooms/r1/tokens"]
    );
}
