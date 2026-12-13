//! x015d completion-condition tests: lease renew across mTLS TTL, kick deny, access independence.

use std::collections::BTreeMap;

use alchemy_protocol::space_transport::decode_space_frame;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
use alchemy_protocol::wt_lease::{
    decode_lease_renew_ack_payload, encode_lease_renew_frame, sign_lease_pop, KIND_LEASE_RENEW_ACK,
    LEASE_ACK_OK,
};
use alchemy_protocol::wt_ticket::{load_shared_vectors, VECTOR_NOW_UNIX};
use alchemy_wt_gateway::{
    spk_hash_hex, AuthEvent, AuthGateway, AuthOutcome, ClaimsTicketVerifier, ConnectionId,
    GatewayConfig, RecordingAllocate, WtCloseCode,
};
use serde_json::Value;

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

fn patch_spk(claims: &mut BTreeMap<String, Value>, session_pub: &[u8]) {
    let hex = spk_hash_hex(session_pub).expect("openssl sha256 for spk_hash");
    claims.insert("spk_hash".into(), Value::String(hex));
}

fn open_control(g: &mut AuthGateway<ClaimsTicketVerifier, RecordingAllocate>, id: u64) {
    let _ = g.handle(ConnectionId(id), AuthEvent::BidiStream { stream_id: 1 });
}

#[test]
fn lease_renew_keeps_wt_after_mtls_ttl_crossed() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let key = generate_signing_key();
    let pub_bytes = public_key_bytes(&key);
    let mut claims = v.claims.clone();
    patch_spk(&mut claims, &pub_bytes);

    let mut g = gateway();
    accept(&mut g, 1);
    open_control(&mut g, 1);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &claims),
        AuthOutcome::Authenticated { .. }
    ));
    assert_eq!(g.allocate.call_count(), 1);

    // Cross ticket exp (300s) and typical mTLS TTL while still inside renewable_until.
    let past_exp = VECTOR_NOW_UNIX + 400;
    g.now_unix = Some(past_exp);
    assert!(g.is_authenticated(ConnectionId(1)));

    let ticket = g.verified_ticket(ConnectionId(1)).unwrap().clone();
    let nonce = b"lease-1";
    let sig = sign_lease_pop(
        &key,
        &ticket.sub,
        &ticket.room_id,
        &ticket.jti,
        past_exp as u64,
        nonce,
    );
    let frame = encode_lease_renew_frame(&pub_bytes, past_exp as u64, nonce, &sig).unwrap();

    let out = g.handle(
        ConnectionId(1),
        AuthEvent::StreamData {
            stream_id: 1,
            data: frame,
        },
    );
    match out {
        AuthOutcome::LeaseRenewed { ack_frame, .. } => {
            let (kind, payload) = decode_space_frame(&ack_frame).unwrap();
            assert_eq!(kind, KIND_LEASE_RENEW_ACK);
            let ack = decode_lease_renew_ack_payload(payload).unwrap();
            assert_eq!(ack.status, LEASE_ACK_OK);
        }
        other => panic!("expected LeaseRenewed, got {other:?}"),
    }
    assert!(
        g.is_authenticated(ConnectionId(1)),
        "WT / auth session must stay open after successful renew"
    );
    assert_eq!(g.allocate.call_count(), 2);
    assert!(g.allocate.calls[1].lease_renew);
    assert_eq!(g.metrics.get("lease_renew_ok"), 1);
}

#[test]
fn lease_renew_fails_after_kick_requires_new_tokens() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let key = generate_signing_key();
    let pub_bytes = public_key_bytes(&key);
    let mut claims = v.claims.clone();
    patch_spk(&mut claims, &pub_bytes);

    let mut g = gateway();
    accept(&mut g, 1);
    open_control(&mut g, 1);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &claims),
        AuthOutcome::Authenticated { .. }
    ));

    let room_id = claims.get("room_id").and_then(|x| x.as_str()).unwrap();
    let sub = claims.get("sub").and_then(|x| x.as_str()).unwrap();
    let jti = claims.get("jti").and_then(|x| x.as_str()).unwrap();
    let closed = g.revoke(room_id, sub);
    assert_eq!(closed.len(), 1);
    assert!(!g.is_authenticated(ConnectionId(1)));

    let now = VECTOR_NOW_UNIX + 60;
    g.now_unix = Some(now);
    let nonce = b"after-kick";
    let sig = sign_lease_pop(&key, sub, room_id, jti, now as u64, nonce);
    let frame = encode_lease_renew_frame(&pub_bytes, now as u64, nonce, &sig).unwrap();
    let out = g.handle(
        ConnectionId(1),
        AuthEvent::StreamData {
            stream_id: 1,
            data: frame,
        },
    );
    assert_eq!(out, AuthOutcome::Close(WtCloseCode::AuthFailed));
    assert_eq!(
        g.allocate.call_count(),
        1,
        "kick must block further allocate / renew"
    );
}

#[test]
fn lease_renew_closes_when_renewable_until_exceeded() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let key = generate_signing_key();
    let pub_bytes = public_key_bytes(&key);
    let mut claims = v.claims.clone();
    patch_spk(&mut claims, &pub_bytes);

    let mut g = gateway();
    accept(&mut g, 1);
    open_control(&mut g, 1);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &claims),
        AuthOutcome::Authenticated { .. }
    ));

    let ticket = g.verified_ticket(ConnectionId(1)).unwrap().clone();
    let past = ticket.renewable_until + 1;
    g.now_unix = Some(past);
    let nonce = b"past-ceiling";
    let sig = sign_lease_pop(
        &key,
        &ticket.sub,
        &ticket.room_id,
        &ticket.jti,
        past as u64,
        nonce,
    );
    let frame = encode_lease_renew_frame(&pub_bytes, past as u64, nonce, &sig).unwrap();
    let out = g.handle(
        ConnectionId(1),
        AuthEvent::StreamData {
            stream_id: 1,
            data: frame,
        },
    );
    assert_eq!(out, AuthOutcome::Close(WtCloseCode::LeaseDenied));
    assert!(!g.is_authenticated(ConnectionId(1)));
    assert_eq!(g.allocate.call_count(), 1);
}

#[test]
fn lease_renew_independent_of_access_jwt_lifetime() {
    // Gateway never consults access JWT. Renew still works when wall-clock is far past a
    // typical access TTL (e.g. 1h) but inside renewable_until (+8h).
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let key = generate_signing_key();
    let pub_bytes = public_key_bytes(&key);
    let mut claims = v.claims.clone();
    patch_spk(&mut claims, &pub_bytes);

    let mut g = gateway();
    accept(&mut g, 1);
    open_control(&mut g, 1);
    assert!(matches!(
        g.complete_with_claims(ConnectionId(1), &claims),
        AuthOutcome::Authenticated { .. }
    ));

    let after_access = VECTOR_NOW_UNIX + 3600;
    g.now_unix = Some(after_access);
    let ticket = g.verified_ticket(ConnectionId(1)).unwrap().clone();
    assert!(after_access < ticket.renewable_until);
    let nonce = b"access-indep";
    let sig = sign_lease_pop(
        &key,
        &ticket.sub,
        &ticket.room_id,
        &ticket.jti,
        after_access as u64,
        nonce,
    );
    let frame = encode_lease_renew_frame(&pub_bytes, after_access as u64, nonce, &sig).unwrap();
    let out = g.handle(
        ConnectionId(1),
        AuthEvent::StreamData {
            stream_id: 1,
            data: frame,
        },
    );
    assert!(matches!(out, AuthOutcome::LeaseRenewed { .. }));
    assert!(g.is_authenticated(ConnectionId(1)));
}
