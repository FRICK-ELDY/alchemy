use alchemy_protocol::decode_limits::{decode_input_checked, MAX_JWT_STRING_BYTES};
use alchemy_protocol::frame_delta::{
    encode_signed_frame_delta_into, entity_to_pose, FlatBufferBuilder, FrameDeltaInput,
};
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use alchemy_protocol::wire_crypto::{
    manifest_seal_blake3_hex, public_key_bytes, sign_frame, sign_input, verify_input, SigningKey,
};
use alchemy_protocol::{
    Entity, InputEvent, RenderFrame, SceneManifest, SnapshotQueryRequest, PROTOCOL_PIN,
    USER_ROOT_ENTITY_FIRST, USER_ROOT_SLOTS_MAX,
};
use alchemy_web_guest::GuestWireSession;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use prost::Message as _;
use serde_json::{json, Value};

const ROOM: &str = "web-live";
const EPOCH: u64 = 4;
const ROOM_KEY: [u8; ROOM_KEY_LEN] = [42; ROOM_KEY_LEN];
const NOW: u64 = 1_800_000_000;

fn join(session_key: &SigningKey) -> GuestWireSession {
    GuestWireSession::new(
        ROOM,
        &URL_SAFE_NO_PAD.encode(ROOM_KEY),
        EPOCH,
        &public_key_bytes(session_key),
    )
    .expect("valid World room key and WebCrypto public key")
}

fn host_seal(kind: AeadKind, message: impl prost::Message) -> Vec<u8> {
    wire_aead::seal(&ROOM_KEY, ROOM, EPOCH, kind, &message.encode_to_vec())
        .expect("Host can seal a fixture")
}

struct TestJwt {
    compact: String,
    payload: String,
}

fn browser_verified_fixture(claims: &Value) -> TestJwt {
    // Rust tests cover the post-WebCrypto boundary, not the browser's RS256 algorithm.
    let payload = claims.to_string();
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","kid":"world-key","typ":"JWT"}"#);
    let compact = format!("{header}.{}.c2ln", URL_SAFE_NO_PAD.encode(&payload));
    TestJwt { compact, payload }
}

struct ManifestFixture {
    envelope: Vec<u8>,
    seal: TestJwt,
    attest: TestJwt,
}

fn manifest_fixture(
    host: &SigningKey,
    generation: u64,
    revision: u64,
    change_seal: impl FnOnce(&mut Value),
    change_attest: impl FnOnce(&mut Value),
) -> ManifestFixture {
    let mut manifest = SceneManifest {
        room_id: ROOM.into(),
        protocol_pin: PROTOCOL_PIN.into(),
        host_pub: public_key_bytes(host),
        host_generation: generation,
        revision,
        ..Default::default()
    };
    let mut attestation_claims = json!({
        "iss": "alchemy-world",
        "aud": "alchemy-host-attestation",
        "typ": "host_attestation",
        "sub": "host-user",
        "room_id": ROOM,
        "host_generation": generation,
        "host_pub": URL_SAFE_NO_PAD.encode(&manifest.host_pub),
        "exp": NOW + 60,
    });
    change_attest(&mut attestation_claims);
    let attest = browser_verified_fixture(&attestation_claims);
    manifest.host_attestation.clone_from(&attest.compact);
    let mut seal_claims = json!({
        "iss": "alchemy-world",
        "aud": ["alchemy-manifest-seal"],
        "typ": "manifest_seal",
        "sub": "host-user",
        "room_id": ROOM,
        "host_generation": generation,
        "revision": revision,
        "manifest_blake3": manifest_seal_blake3_hex(&manifest),
        "exp": NOW + 60,
    });
    change_seal(&mut seal_claims);
    let seal = browser_verified_fixture(&seal_claims);
    manifest.world_seal.clone_from(&seal.compact);
    ManifestFixture {
        envelope: host_seal(AeadKind::Manifest, manifest),
        seal,
        attest,
    }
}

fn valid_manifest(host: &SigningKey, generation: u64, revision: u64) -> ManifestFixture {
    manifest_fixture(host, generation, revision, |_| {}, |_| {})
}

fn accept(
    guest: &mut GuestWireSession,
    fixture: &ManifestFixture,
) -> Result<Value, alchemy_web_guest::GuestWireError> {
    guest
        .accept_manifest(
            &fixture.seal.compact,
            &fixture.attest.compact,
            &fixture.seal.payload,
            &fixture.attest.payload,
            NOW,
        )
        .map(|result| serde_json::from_str(&result).expect("pose metadata JSON"))
}

fn manifest(guest: &mut GuestWireSession, fixture: &ManifestFixture) -> Value {
    let tokens = guest
        .manifest_jwts(&fixture.envelope)
        .expect("Manifest can be opened");
    assert_eq!(
        serde_json::from_str::<Value>(&tokens).unwrap(),
        json!({
            "world_seal": fixture.seal.compact,
            "host_attestation": fixture.attest.compact,
        })
    );
    accept(guest, fixture).expect("verified Manifest can be accepted")
}

fn host_seal_bytes(kind: AeadKind, plaintext: &[u8]) -> Vec<u8> {
    wire_aead::seal(&ROOM_KEY, ROOM, EPOCH, kind, plaintext)
        .unwrap_or_else(|e| panic!("Host can seal a fixture: {e}"))
}

fn frame_delta_sealed(host: &SigningKey, input: &FrameDeltaInput<'_>) -> Vec<u8> {
    let mut builder = FlatBufferBuilder::with_capacity(512);
    let mut plain = Vec::with_capacity(512);
    encode_signed_frame_delta_into(host, &mut builder, input, &mut plain)
        .unwrap_or_else(|e| panic!("encode signed frame delta: {e}"));
    host_seal_bytes(AeadKind::Frame, &plain)
}

fn frame(host: &SigningKey, kind: AeadKind, tick: u64) -> Vec<u8> {
    let entity = Entity {
        id: USER_ROOT_ENTITY_FIRST,
        x: 1.25,
        z: -6.5,
        qw: 1.0,
        ..Default::default()
    };
    match kind {
        AeadKind::Frame => {
            let upserts = [entity_to_pose(&entity)];
            let removes = [17u32];
            let acked = [u64::MAX];
            let input = FrameDeltaInput {
                tick,
                host_time_ms: 0,
                sim_tick: tick,
                scene_rev: 1,
                redundancy: 0,
                upserts: &upserts,
                removes: &removes,
                acked_intent_seq: &acked,
                visual_overrides: &[],
            };
            frame_delta_sealed(host, &input)
        }
        AeadKind::Snapshot => {
            let mut poses = RenderFrame {
                tick,
                acked_intent_seq: vec![u64::MAX],
                upserts: vec![entity],
                removes: vec![17],
                ..Default::default()
            };
            sign_frame(host, &mut poses);
            host_seal(AeadKind::Snapshot, poses)
        }
        other => panic!("unexpected frame kind {other:?}"),
    }
}

#[test]
fn intent_and_snapshot_request_match_host_wire() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let guest = join(&key);
    for (token, seq) in [("world-room-token", 1), ("", u64::MAX)] {
        let bytes = guest
            .intent_signing_bytes(token, seq, NOW * 1_000, -0.5, 0.75)
            .unwrap();
        let mut event = InputEvent::decode(bytes.as_slice()).unwrap();
        assert_eq!(event.room_token, token);
        assert_eq!(event.session_pub, public_key_bytes(&key));
        assert_eq!(event.intent_seq, seq);
        assert_eq!(event.client_time_ms, NOW * 1_000);
        assert_eq!(
            (event.move_x, event.move_y, event.move_z),
            (-0.5, 0.0, 0.75)
        );
        assert!(event.intent_sig.is_empty());
        sign_input(&key, &mut event);
        let payload = guest
            .seal_intent(token, seq, NOW * 1_000, -0.5, 0.75, &event.intent_sig)
            .unwrap();
        let plaintext = wire_aead::open(&ROOM_KEY, ROOM, EPOCH, AeadKind::Input, &payload).unwrap();
        let decoded = decode_input_checked(&plaintext).unwrap();
        assert_eq!(decoded, event);
        assert!(verify_input(&decoded).is_ok());
        assert!(guest
            .seal_intent(token, seq, NOW * 1_000, 0.5, 0.75, &event.intent_sig)
            .is_err());
    }
    let query = guest.snapshot_query().unwrap();
    assert!(query.len() <= 256, "Host request ceiling");
    let plaintext = wire_aead::open(&ROOM_KEY, ROOM, EPOCH, AeadKind::Snapshot, &query).unwrap();
    let request = SnapshotQueryRequest::decode(plaintext.as_slice()).unwrap();
    assert_eq!(request.session_pub, public_key_bytes(&key));
    assert!(guest.intent_signing_bytes("", 0, 1, 0.0, 0.0).is_err());
    assert!(guest.intent_signing_bytes("", 1, 1, f32::NAN, 0.0).is_err());
    assert!(guest.intent_signing_bytes("", 1, 1, 0.0, 1.01).is_err());
    assert!(guest
        .intent_signing_bytes(&"x".repeat(MAX_JWT_STRING_BYTES + 1), 1, 1, 0.0, 0.0)
        .is_err());
    assert!(guest.seal_intent("", 1, 1, 0.0, 0.0, &[0; 63]).is_err());
}

#[test]
fn verified_manifest_enables_snapshot_then_consecutive_poses() {
    let key = SigningKey::from_bytes(&[1; 32]);
    let host = SigningKey::from_bytes(&[2; 32]);
    let mut guest = join(&key);
    let fixture = valid_manifest(&host, 1, u64::MAX);
    let tick = u64::MAX - 10;
    let snap = frame(&host, AeadKind::Snapshot, tick);
    assert_eq!(
        guest.open_snapshot_json(&snap).unwrap_err().to_string(),
        "manifest_required"
    );
    guest.manifest_jwts(&fixture.envelope).unwrap();
    assert!(
        guest.open_snapshot_json(&snap).is_err(),
        "staging is not trust"
    );
    assert_eq!(
        accept(&mut guest, &fixture).unwrap(),
        json!({"host_generation": "1", "revision": u64::MAX.to_string(), "generation_changed": false})
    );
    let delta = frame(&host, AeadKind::Frame, tick + 1);
    let future_delta = frame(&host, AeadKind::Frame, tick + 2);
    assert_eq!(guest.verified_frame_tick(&future_delta).unwrap(), tick + 2);
    assert_eq!(guest.verified_frame_tick(&delta).unwrap(), tick + 1);
    assert!(guest.verified_frame_tick(&snap).is_err());
    assert_eq!(
        guest.open_frame_json(&delta).unwrap_err().to_string(),
        "snapshot_required"
    );
    assert!(
        guest.open_frame_json(&snap).is_err(),
        "AEAD kinds are distinct"
    );
    let poses = guest.open_snapshot_json(&snap).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&poses).unwrap(),
        json!({
            "tick": tick.to_string(),
            "acked_intent_seq": [u64::MAX.to_string()],
            "upserts": [{"id": USER_ROOT_ENTITY_FIRST, "x": 1.25, "y": 0.0, "z": -6.5, "user_slot": 0}],
            "removes": [17],
        })
    );
    assert!(guest.open_frame_json(&delta).is_ok());
    assert_eq!(
        guest.open_frame_json(&delta).unwrap_err().to_string(),
        "frame_stale"
    );
    assert_eq!(
        guest
            .open_frame_json(&frame(&host, AeadKind::Frame, tick + 3))
            .unwrap_err()
            .to_string(),
        "snapshot_required"
    );
    assert!(guest.open_frame_json(&future_delta).is_ok());
}

#[test]
fn malformed_or_untrusted_poses_do_not_advance_the_tick() {
    let host = SigningKey::from_bytes(&[2; 32]);
    let mut guest = join(&SigningKey::from_bytes(&[1; 32]));
    manifest(&mut guest, &valid_manifest(&host, 1, 1));
    guest
        .open_snapshot_json(&frame(&host, AeadKind::Snapshot, 5))
        .unwrap();
    let other = SigningKey::from_bytes(&[3; 32]);
    assert_eq!(
        guest
            .open_frame_json(&frame(&other, AeadKind::Frame, 6))
            .unwrap_err()
            .to_string(),
        "frame_signature"
    );
    let bad_pose = [entity_to_pose(&Entity {
        x: f64::NAN,
        qw: 1.0,
        ..Default::default()
    })];
    let bad_input = FrameDeltaInput {
        tick: 6,
        upserts: &bad_pose,
        ..Default::default()
    };
    match guest.open_frame_json(&frame_delta_sealed(&host, &bad_input)) {
        Ok(_) => panic!("non-finite pose must be rejected"),
        Err(err) => assert_eq!(err.to_string(), "frame_pose"),
    }
    let too_many_acked = vec![0u64; USER_ROOT_SLOTS_MAX + 1];
    let malformed_input = FrameDeltaInput {
        tick: 6,
        acked_intent_seq: &too_many_acked,
        ..Default::default()
    };
    match guest.open_frame_json(&frame_delta_sealed(&host, &malformed_input)) {
        Ok(_) => panic!("oversized acked_intent_seq must be rejected"),
        Err(err) => assert_eq!(err.to_string(), "frame_decode"),
    }
    // Legacy Protobuf RenderFrame wrapped in AeadKind::Frame must fail closed at domain header.
    let mut legacy_pb = RenderFrame {
        tick: 6,
        ..Default::default()
    };
    sign_frame(&host, &mut legacy_pb);
    match guest.open_frame_json(&host_seal(AeadKind::Frame, legacy_pb)) {
        Ok(_) => panic!("legacy Protobuf RenderFrame on AeadKind::Frame must fail closed"),
        Err(err) => assert_eq!(err.to_string(), "frame_decode"),
    }
    let mut empty = RenderFrame {
        tick: 0,
        ..Default::default()
    };
    sign_frame(&host, &mut empty);
    assert_eq!(
        guest
            .open_snapshot_json(&host_seal(AeadKind::Snapshot, empty))
            .unwrap_err()
            .to_string(),
        "snapshot_empty"
    );
    assert!(guest
        .open_frame_json(&frame(&host, AeadKind::Frame, 6))
        .is_ok());
}

#[test]
fn manifest_claims_are_bound_and_validated_before_the_host_key_is_adopted() {
    let host = SigningKey::from_bytes(&[2; 32]);
    let mut guest = join(&SigningKey::from_bytes(&[1; 32]));
    let fixture = valid_manifest(&host, 1, 7);
    let previous = valid_manifest(&host, 1, 6);
    guest.manifest_jwts(&previous.envelope).unwrap();
    guest.manifest_jwts(&fixture.envelope).unwrap();
    assert!(
        accept(&mut guest, &previous).is_err(),
        "asynchronous verification of stale JWT"
    );
    assert!(
        guest
            .accept_manifest(
                &fixture.seal.compact,
                &fixture.attest.compact,
                &previous.seal.payload,
                &fixture.attest.payload,
                NOW
            )
            .is_err(),
        "claims must be the exact payloads"
    );
    for (claim, wrong) in [
        ("typ", json!("host_attestation")),
        ("iss", json!("untrusted-world")),
        ("aud", json!("alchemy-host-attestation")),
        ("exp", json!(NOW)),
        ("exp", json!(u64::MAX)),
        ("nbf", json!(NOW + 1)),
        ("room_id", json!("other-room")),
        ("host_generation", json!(2)),
        ("revision", json!(6)),
        ("manifest_blake3", json!("00".repeat(32))),
    ] {
        let altered = manifest_fixture(&host, 1, 7, |seal| seal[claim] = wrong, |_| {});
        guest.manifest_jwts(&altered.envelope).unwrap();
        assert!(
            accept(&mut guest, &altered).is_err(),
            "accepted invalid {claim}"
        );
    }
    for (claim, wrong) in [
        ("typ", json!("manifest_seal")),
        ("room_id", json!("other-room")),
        ("host_generation", json!(2)),
        ("host_pub", json!(URL_SAFE_NO_PAD.encode([0; 32]))),
        ("exp", json!(NOW - 1)),
    ] {
        let altered = manifest_fixture(&host, 1, 7, |_| {}, |attest| attest[claim] = wrong);
        guest.manifest_jwts(&altered.envelope).unwrap();
        assert!(
            accept(&mut guest, &altered).is_err(),
            "accepted invalid {claim}"
        );
    }
    assert_eq!(
        guest
            .open_snapshot_json(&frame(&host, AeadKind::Snapshot, 1))
            .unwrap_err()
            .to_string(),
        "manifest_required"
    );
    manifest(&mut guest, &fixture);
}

#[test]
fn manifest_identity_aead_and_generation_gates_preserve_the_accepted_host() {
    let host = SigningKey::from_bytes(&[2; 32]);
    let new_host = SigningKey::from_bytes(&[3; 32]);
    let mut guest = join(&SigningKey::from_bytes(&[1; 32]));
    let fixture = valid_manifest(&host, 5, 6);
    let bytes = wire_aead::open(
        &ROOM_KEY,
        ROOM,
        EPOCH,
        AeadKind::Manifest,
        &fixture.envelope,
    )
    .unwrap();
    let wrong_epoch = wire_aead::seal(&ROOM_KEY, ROOM, 0, AeadKind::Manifest, &bytes).unwrap();
    assert!(guest.manifest_jwts(&wrong_epoch).is_err());
    let mut wrong_identity = SceneManifest::decode(bytes.as_slice()).unwrap();
    wrong_identity.protocol_pin = "wrong-pin".into();
    assert!(guest
        .manifest_jwts(&host_seal(AeadKind::Manifest, wrong_identity.clone()))
        .is_err());
    wrong_identity.protocol_pin = PROTOCOL_PIN.into();
    wrong_identity.room_id = "other-room".into();
    assert!(guest
        .manifest_jwts(&host_seal(AeadKind::Manifest, wrong_identity))
        .is_err());
    manifest(&mut guest, &fixture);
    guest
        .open_snapshot_json(&frame(&host, AeadKind::Snapshot, 9))
        .unwrap();
    for (key, generation, revision) in [
        (&host, 0, 8),
        (&host, 4, 8),
        (&host, 5, 5),
        (&new_host, 5, 7),
    ] {
        let invalid = valid_manifest(key, generation, revision);
        guest.manifest_jwts(&invalid.envelope).unwrap();
        assert_eq!(
            accept(&mut guest, &invalid).unwrap_err().to_string(),
            "manifest_gen_rev"
        );
    }
    let refreshed = valid_manifest(&host, 5, 7);
    assert_eq!(
        manifest(&mut guest, &refreshed)["generation_changed"],
        false
    );
    guest
        .open_frame_json(&frame(&host, AeadKind::Frame, 10))
        .unwrap();
    let handoff = valid_manifest(&new_host, 6, 0);
    assert_eq!(manifest(&mut guest, &handoff)["generation_changed"], true);
    assert_eq!(
        guest
            .open_snapshot_json(&frame(&host, AeadKind::Snapshot, 10))
            .unwrap_err()
            .to_string(),
        "frame_signature"
    );
    assert_eq!(
        guest
            .open_frame_json(&frame(&new_host, AeadKind::Frame, 1))
            .unwrap_err()
            .to_string(),
        "snapshot_required"
    );
    assert!(guest
        .open_snapshot_json(&frame(&new_host, AeadKind::Snapshot, 0))
        .is_ok());
    assert!(guest
        .open_frame_json(&frame(&new_host, AeadKind::Frame, 1))
        .is_ok());
}
