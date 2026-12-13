//! x0156 completion-condition tests (protocol vectors; T1; pre-auth discard; P2 prefix).

use std::collections::BTreeMap;

use alchemy_protocol::wt_control::{
    allowed_prefix, encode_auth_ticket_frame, WtCloseCode, WT_PROTOCOL_PIN,
};
use alchemy_protocol::wt_ticket::{load_shared_vectors, VECTOR_NOW_UNIX};
use alchemy_wt_gateway::{
    AuthEvent, AuthGateway, AuthOutcome, ClaimsTicketVerifier, ConnectionId, GatewayConfig,
    RecordingAllocate, TicketVerifier, TicketVerifyError, VerifiedTicket,
};
use serde_json::Value;

/// Test double: accepts any JWT string and returns a fixed verified ticket (frame path only).
struct FixedJwtVerifier(VerifiedTicket);

impl TicketVerifier for FixedJwtVerifier {
    fn verify_jwt(
        &self,
        _token: &str,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        Ok(self.0.clone())
    }

    fn verify_claims(
        &self,
        _claims: &BTreeMap<String, Value>,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        Ok(self.0.clone())
    }
}

fn gateway() -> AuthGateway<ClaimsTicketVerifier, RecordingAllocate> {
    let mut g = AuthGateway::new(
        GatewayConfig::new("https://gateway.example/wt", ["https://app.example"]),
        ClaimsTicketVerifier,
        RecordingAllocate::new(),
    );
    g.now_unix = Some(VECTOR_NOW_UNIX);
    g
}

fn accept(g: &mut AuthGateway<ClaimsTicketVerifier, RecordingAllocate>, id: u64) {
    g.accept(ConnectionId(id), "https://app.example", &[WT_PROTOCOL_PIN])
        .expect("accept");
}

#[test]
fn protocol_vectors_never_allocate_on_reject() {
    let vectors = load_shared_vectors();
    assert!(
        vectors.iter().any(|v| !v.expect_accept),
        "catalog must include reject vectors"
    );

    for v in vectors.iter().filter(|v| !v.expect_accept) {
        let mut g = gateway();
        // Per-vector endpoint (trailing-slash / false_aud cases).
        g.config.wt_endpoint = v.wt_endpoint.clone();
        g.now_unix = Some(v.now_unix);
        accept(&mut g, 1);
        // Pre-auth noise must not be processed.
        let _ = g.handle(
            ConnectionId(1),
            AuthEvent::Datagram {
                data: b"noise".to_vec(),
            },
        );
        let out = g.complete_with_claims(ConnectionId(1), &v.claims);
        assert!(
            matches!(out, AuthOutcome::Close(WtCloseCode::AuthFailed)),
            "vector {} expected AuthFailed, got {out:?}",
            v.id
        );
        assert_eq!(
            g.allocate.call_count(),
            0,
            "vector {} must not allocate",
            v.id
        );
    }
}

#[test]
fn valid_vector_allocates_once_with_p2_prefix() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    accept(&mut g, 1);
    let out = g.complete_with_claims(ConnectionId(1), &v.claims);
    match out {
        AuthOutcome::Authenticated {
            allowed_prefix: p,
            ticket,
            allocate,
        } => {
            assert_eq!(p, "alchemy/dev/room/demo-room/wirecap01abcdef/");
            assert_eq!(ticket.allowed_prefix, p);
            assert!(allocate.ok);
            assert!(allocate.identity.is_none());
        }
        other => panic!("expected Authenticated, got {other:?}"),
    }
    assert_eq!(g.allocate.call_count(), 1);
    assert_eq!(
        g.allocate.calls[0].allowed_prefix,
        "alchemy/dev/room/demo-room/wirecap01abcdef/"
    );
}

#[test]
fn third_session_conflict_keeps_existing_two() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");

    let mut g = gateway();
    for id in [1u64, 2, 3] {
        accept(&mut g, id);
    }
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert!(matches!(
        g.complete_with_claims(ConnectionId(2), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    let third = g.complete_with_claims(ConnectionId(3), &v.claims);
    assert_eq!(third, AuthOutcome::Close(WtCloseCode::SessionConflict));
    assert!(g.is_authenticated(ConnectionId(1)));
    assert!(g.is_authenticated(ConnectionId(2)));
    assert!(!g.is_authenticated(ConnectionId(3)));
    // Two successful allocates only (third never allocates).
    assert_eq!(g.allocate.call_count(), 2);
    assert_eq!(
        g.metrics.get("session_conflict"),
        1,
        "session_conflict metric"
    );
}

#[test]
fn revoke_closes_matching_sessions_only() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");

    let mut other_claims = v.claims.clone();
    other_claims.insert(
        "sub".into(),
        Value::String("aaaaaaaa-bbbb-4ccc-8ddd-ffffffffffff".into()),
    );
    other_claims.insert(
        "jti".into(),
        Value::String("bbbbbbbb-cccc-4ddd-8eee-ffffffffffff".into()),
    );

    let mut g = gateway();
    for id in [1u64, 2, 3] {
        accept(&mut g, id);
    }
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert!(matches!(
        g.complete_with_claims(ConnectionId(2), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert!(matches!(
        g.complete_with_claims(ConnectionId(3), &other_claims),
        AuthOutcome::Authenticated { .. }
    ));

    let room_id = v.claims.get("room_id").and_then(|x| x.as_str()).unwrap();
    let sub = v.claims.get("sub").and_then(|x| x.as_str()).unwrap();
    let closed = g.revoke(room_id, sub);
    assert_eq!(closed.len(), 2);
    for (_, out) in &closed {
        assert_eq!(out, &AuthOutcome::Close(WtCloseCode::SessionRevoked));
    }
    assert!(!g.is_authenticated(ConnectionId(1)));
    assert!(!g.is_authenticated(ConnectionId(2)));
    assert!(
        g.is_authenticated(ConnectionId(3)),
        "non-target (sub, room_id) must survive revoke"
    );
    assert_eq!(g.metrics.get("session_revoked"), 2);
    assert_eq!(g.metrics.get("revoke"), 1);
    assert_eq!(g.metrics.get("revoke_no_match"), 0);

    // Idempotent second revoke: no match, survivor untouched.
    assert!(g.revoke(room_id, sub).is_empty());
    assert_eq!(g.metrics.get("revoke_no_match"), 1);
    assert!(g.is_authenticated(ConnectionId(3)));

    // apply_revoke reason metric only after a real close.
    let req = alchemy_wt_gateway::RevokeRequest {
        room_id: room_id.to_string(),
        sub: "aaaaaaaa-bbbb-4ccc-8ddd-ffffffffffff".into(),
        reason: "denied".into(),
    };
    let closed = alchemy_wt_gateway::apply_revoke(&mut g, &req);
    assert_eq!(closed.len(), 1);
    assert_eq!(g.metrics.get("revoke_reason:denied"), 1);
    assert!(!g.is_authenticated(ConnectionId(3)));
    // No-match apply must not bump reason counters.
    assert!(alchemy_wt_gateway::apply_revoke(&mut g, &req).is_empty());
    assert_eq!(g.metrics.get("revoke_reason:denied"), 1);
}

#[test]
fn heartbeat_miss_frees_t1_slot_without_replacing_survivor() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");

    let mut g = gateway();
    for id in [1u64, 2, 3] {
        accept(&mut g, id);
    }
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert!(matches!(
        g.complete_with_claims(ConnectionId(2), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    // Full: third still conflict (x0156 regression).
    assert_eq!(
        g.complete_with_claims(ConnectionId(3), &v.claims),
        AuthOutcome::Close(WtCloseCode::SessionConflict)
    );
    assert!(g.is_authenticated(ConnectionId(2)));

    // HB miss on conn 1 frees one slot; conn 2 stays (no oldest-steal of survivors).
    // No application close code — same cleanup as transport disconnect.
    let miss = g.handle(ConnectionId(1), AuthEvent::HeartbeatMiss);
    assert_eq!(miss, AuthOutcome::Pending);
    assert!(!g.is_authenticated(ConnectionId(1)));
    assert!(g.is_authenticated(ConnectionId(2)));
    assert_eq!(g.metrics.get("heartbeat_miss"), 1);
    assert_eq!(
        g.metrics.get("auth_timeout"),
        0,
        "HB miss must not reuse AuthTimeout close metric"
    );
    // Late HB miss after disconnect: still no close code.
    assert_eq!(
        g.handle(ConnectionId(1), AuthEvent::HeartbeatMiss),
        AuthOutcome::Pending
    );

    accept(&mut g, 3);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(3), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert!(g.is_authenticated(ConnectionId(2)));
    assert!(g.is_authenticated(ConnectionId(3)));
}

#[test]
fn pre_auth_datagram_and_extra_stream_not_processed() {
    let mut g = gateway();
    accept(&mut g, 1);
    let d = g.handle(
        ConnectionId(1),
        AuthEvent::Datagram {
            data: b"datagram".to_vec(),
        },
    );
    assert_eq!(d, AuthOutcome::Pending);
    let u = g.handle(ConnectionId(1), AuthEvent::UniStream { stream_id: 9 });
    assert_eq!(u, AuthOutcome::Pending);
    // First bidi becomes control; second bidi discarded.
    assert_eq!(
        g.handle(ConnectionId(1), AuthEvent::BidiStream { stream_id: 1 }),
        AuthOutcome::Pending
    );
    assert_eq!(
        g.handle(ConnectionId(1), AuthEvent::BidiStream { stream_id: 2 }),
        AuthOutcome::Pending
    );
    assert_eq!(
        g.handle(
            ConnectionId(1),
            AuthEvent::StreamData {
                stream_id: 2,
                data: b"should-ignore".to_vec(),
            }
        ),
        AuthOutcome::Pending
    );
    assert!(g.pre_auth_discard_count() >= 3);
    assert_eq!(g.allocate.call_count(), 0);
    assert!(!g.is_authenticated(ConnectionId(1)));
}

#[test]
fn allowed_prefix_p2_unit() {
    assert_eq!(
        allowed_prefix("demo-room", "wirecap01abcdef").unwrap(),
        "alchemy/dev/room/demo-room/wirecap01abcdef/"
    );
}

#[test]
fn control_frame_roundtrip_matches_protocol() {
    let jwt = "eyJhbGciOiJSUzI1NiJ9.e30.sig";
    let frame = encode_auth_ticket_frame(jwt).unwrap();
    let mut g = gateway();
    accept(&mut g, 1);
    g.handle(ConnectionId(1), AuthEvent::BidiStream { stream_id: 1 });
    // ClaimsTicketVerifier rejects JWT path — still proves frame is parsed (auth_failed, no allocate).
    let out = g.handle(
        ConnectionId(1),
        AuthEvent::StreamData {
            stream_id: 1,
            data: frame,
        },
    );
    assert_eq!(out, AuthOutcome::Close(WtCloseCode::AuthFailed));
    assert_eq!(g.allocate.call_count(), 0);
}

#[test]
fn control_stream_frame_path_allocates_once() {
    let ticket = VerifiedTicket {
        sub: "user-1".into(),
        room_id: "demo-room".into(),
        wire_cap: "wirecap01abcdef".into(),
        role: "guest".into(),
        jti: "jti-1".into(),
        exp: VECTOR_NOW_UNIX + 300,
        renewable_until: VECTOR_NOW_UNIX + 8 * 3600,
        allowed_prefix: "alchemy/dev/room/demo-room/wirecap01abcdef/".into(),
        spk_hash: None,
    };
    let mut g = AuthGateway::new(
        GatewayConfig::new("https://gateway.example/wt", ["https://app.example"]),
        FixedJwtVerifier(ticket.clone()),
        RecordingAllocate::new(),
    );
    g.now_unix = Some(VECTOR_NOW_UNIX);
    g.accept(ConnectionId(1), "https://app.example", &[WT_PROTOCOL_PIN])
        .unwrap();
    g.handle(ConnectionId(1), AuthEvent::BidiStream { stream_id: 1 });
    let frame = encode_auth_ticket_frame("header.payload.sig").unwrap();
    let out = g.handle(
        ConnectionId(1),
        AuthEvent::StreamData {
            stream_id: 1,
            data: frame,
        },
    );
    assert!(matches!(out, AuthOutcome::Authenticated { .. }));
    assert_eq!(g.allocate.call_count(), 1);
    assert_eq!(g.allocate.calls[0].allowed_prefix, ticket.allowed_prefix);
}

#[test]
fn origin_denied_before_session() {
    let mut g = gateway();
    let err = g
        .accept(ConnectionId(1), "https://evil.example", &[WT_PROTOCOL_PIN])
        .unwrap_err();
    assert_eq!(err, WtCloseCode::OriginDenied);
    assert_eq!(g.allocate.call_count(), 0);
}

#[test]
fn false_aud_vector_named() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "false_aud")
        .expect("false_aud");
    let mut g = gateway();
    accept(&mut g, 1);
    let out = g.complete_with_claims(ConnectionId(1), &v.claims);
    assert_eq!(out, AuthOutcome::Close(WtCloseCode::AuthFailed));
    assert_eq!(g.allocate.call_count(), 0);
    assert_eq!(g.metrics.get("aud_mismatch"), 1);
}

#[test]
fn auth_deadline_closes_without_allocate() {
    let mut g = gateway();
    g.config.auth_deadline_ms = 0;
    accept(&mut g, 1);
    // Force Instant elapsed by sleeping past zero deadline.
    std::thread::sleep(std::time::Duration::from_millis(2));
    let out = g.handle(ConnectionId(1), AuthEvent::Deadline);
    assert_eq!(out, AuthOutcome::Close(WtCloseCode::AuthTimeout));
    assert_eq!(g.allocate.call_count(), 0);
}

#[test]
fn reauth_same_conn_does_not_double_allocate() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    accept(&mut g, 1);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert_eq!(g.allocate.call_count(), 1);
    assert_eq!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Pending
    );
    assert_eq!(g.allocate.call_count(), 1);
}

#[test]
fn accept_reuse_clears_session_then_allocates_once_more() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    accept(&mut g, 1);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert_eq!(g.allocate.call_count(), 1);
    // Re-accept same id must drop T1 registration, then a fresh auth may allocate once.
    accept(&mut g, 1);
    assert!(!g.is_authenticated(ConnectionId(1)));
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &v.claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert_eq!(g.allocate.call_count(), 2);
}
