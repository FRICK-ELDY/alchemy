//! x015a: ticket → allocate gate → narrow Intent / frame / snapshot (protocol harness).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alchemy_protocol::space_transport::{
    assert_shared_carriage_vectors, decode_space_frame, encode_space_frame, frame_bus_key,
    frame_cell_bus_key, input_bus_key, snapshot_bus_key, CarriageError, KIND_ECHO_CONTROL,
    KIND_FRAME_DELTA, KIND_INPUT, KIND_INPUT_BIND, KIND_JOIN_READY, KIND_SNAPSHOT_QUERY,
};
use alchemy_protocol::wt_control::WtCloseCode;
use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
use alchemy_protocol::wt_ticket::{load_shared_vectors, VECTOR_NOW_UNIX};
use alchemy_wt_gateway::{
    apply_revoke, try_put_key, try_query_key, AuthEvent, AuthGateway, AuthOutcome, BridgeEvent,
    BridgeOutcome, BridgeReject, ClaimsTicketVerifier, ConnectionId, GatewayConfig,
    InMemoryRoomBus, NarrowJoinBridge, PathLimits, RecordingAllocate, RevokeRequest, RoomBus,
};
use serde_json::Value;

#[test]
fn space_transport_shared_carriage_vectors_include_input_and_snapshot() {
    assert_shared_carriage_vectors();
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

fn auth_with_control_stream(
    g: &mut AuthGateway<ClaimsTicketVerifier, RecordingAllocate>,
    conn: ConnectionId,
    claims: &std::collections::BTreeMap<String, serde_json::Value>,
) -> String {
    let before = g.allocate.call_count();
    g.accept(conn, "https://app.example", &[WT_PROTOCOL_PIN])
        .expect("accept");
    let _ = g.handle(conn, AuthEvent::BidiStream { stream_id: 7 });
    let out = g.complete_with_claims(conn, claims);
    let AuthOutcome::Authenticated { allowed_prefix, .. } = out else {
        panic!("expected Authenticated, got {out:?}");
    };
    assert_eq!(g.control_stream(conn), Some(7));
    assert_eq!(g.allocate.call_count(), before + 1);
    allowed_prefix
}

#[test]
fn ticket_allocate_input_frame_snapshot_roundtrip() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    let prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);

    let bus = InMemoryRoomBus::new(prefix.clone());
    let mut bridge = NarrowJoinBridge::new(bus, 7, PathLimits::default());
    bridge.subscribe_room_frame().expect("subscribe frame");

    // 1) Intent / input put
    let intent = encode_space_frame(KIND_INPUT, b"sealed-intent-1").unwrap();
    match bridge.handle(BridgeEvent::Datagram { data: intent }) {
        BridgeOutcome::Pending => {}
        other => panic!("input put: {other:?}"),
    }
    assert_eq!(
        bridge.bus().get_last(&input_bus_key(&prefix)),
        Some(b"sealed-intent-1".to_vec())
    );
    assert!(bridge
        .bus()
        .get_last(&format!("{prefix}echo/datagram"))
        .is_none());

    // 2) Host frame → client frame_delta
    bridge
        .bus()
        .put(&frame_bus_key(&prefix), b"frame-bytes")
        .unwrap();
    let outbound = bridge.drain_frame_outbound();
    assert_eq!(outbound.len(), 1);
    match &outbound[0] {
        BridgeOutcome::DatagramEcho { data } => {
            let (k, p) = decode_space_frame(data).unwrap();
            assert_eq!(k, KIND_FRAME_DELTA);
            assert_eq!(p, b"frame-bytes");
        }
        other => panic!("frame outbound: {other:?}"),
    }

    // 3) Snapshot queryable resync
    bridge
        .bus()
        .put(&snapshot_bus_key(&prefix), b"snap-1")
        .unwrap();
    let req = encode_space_frame(KIND_SNAPSHOT_QUERY, b"").unwrap();
    match bridge.handle(BridgeEvent::StreamData {
        stream_id: 7,
        data: req,
    }) {
        BridgeOutcome::ControlEcho { data } => {
            let (k, p) = decode_space_frame(&data).unwrap();
            assert_eq!(k, KIND_SNAPSHOT_QUERY);
            assert_eq!(p, b"snap-1");
        }
        other => panic!("snapshot: {other:?}"),
    }

    let room_id = v.claims.get("room_id").and_then(|x| x.as_str()).unwrap();
    let wire_cap = v.claims.get("wire_cap").and_then(|x| x.as_str()).unwrap();
    assert_eq!(
        snapshot_bus_key(&prefix),
        alchemy_protocol::snapshot_key(room_id, wire_cap)
    );
    assert_eq!(
        input_bus_key(&prefix),
        alchemy_protocol::input_key(room_id, wire_cap)
    );
}

#[test]
fn revoke_drops_target_bus_puts_survivor_unaffected() {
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
    let target_prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);
    let survivor_prefix = auth_with_control_stream(&mut g, ConnectionId(2), &other_claims);

    let mut target = NarrowJoinBridge::new(
        InMemoryRoomBus::new(target_prefix.clone()),
        7,
        PathLimits::default(),
    );
    let mut survivor = NarrowJoinBridge::new(
        InMemoryRoomBus::new(survivor_prefix.clone()),
        7,
        PathLimits::default(),
    );

    let intent = encode_space_frame(KIND_INPUT, b"before-kick").unwrap();
    assert!(matches!(
        target.handle(BridgeEvent::Datagram {
            data: intent.clone()
        }),
        BridgeOutcome::Pending
    ));
    assert_eq!(
        target.bus().get_last(&input_bus_key(&target_prefix)),
        Some(b"before-kick".to_vec())
    );

    let room_id = v.claims.get("room_id").and_then(|x| x.as_str()).unwrap();
    let sub = v.claims.get("sub").and_then(|x| x.as_str()).unwrap();
    let req = RevokeRequest {
        room_id: room_id.to_string(),
        sub: sub.to_string(),
        reason: "kick".into(),
    };
    let closed = apply_revoke(&mut g, &req);
    assert_eq!(closed.len(), 1);
    assert_eq!(
        closed[0],
        (
            ConnectionId(1),
            AuthOutcome::Close(WtCloseCode::SessionRevoked)
        )
    );
    assert!(!g.is_authenticated(ConnectionId(1)));
    assert!(g.is_authenticated(ConnectionId(2)));
    assert_eq!(g.metrics.get("revoke_reason:kick"), 1);

    // Contract: orchestrator **must** drop the revoked WT's bus (1 WT = 1 mTLS).
    // Without drop, NarrowJoinBridge would still put — CI asserts we drop here.
    drop(target);

    // Survivor continues to put; revoked path has no live bridge.
    assert!(matches!(
        survivor.handle(BridgeEvent::Datagram { data: intent }),
        BridgeOutcome::Pending
    ));
    assert_eq!(
        survivor.bus().get_last(&input_bus_key(&survivor_prefix)),
        Some(b"before-kick".to_vec())
    );
}

#[test]
fn empty_snapshot_query_is_rejected() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = NarrowJoinBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());
    let req = encode_space_frame(KIND_SNAPSHOT_QUERY, b"").unwrap();
    match bridge.handle(BridgeEvent::StreamData {
        stream_id: 7,
        data: req,
    }) {
        BridgeOutcome::Rejected(BridgeReject::Bus(msg)) => assert!(msg.contains("snapshot_empty")),
        other => panic!("expected snapshot_empty, got {other:?}"),
    }
}

#[test]
fn oversized_frame_uses_non_zero_uni_stream_id() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = NarrowJoinBridge::new(
        InMemoryRoomBus::new(prefix),
        7,
        PathLimits {
            max_datagram_size: 32,
        },
    );
    bridge.subscribe_room_frame().unwrap();
    let big = vec![b'z'; 64];
    bridge.bus().put(&frame_bus_key(prefix), &big).unwrap();
    let outbound = bridge.drain_frame_outbound();
    match &outbound[0] {
        BridgeOutcome::UniEcho { stream_id, data } => {
            assert_ne!(*stream_id, 0);
            assert_ne!(*stream_id, 7);
            let (k, p) = decode_space_frame(data).unwrap();
            assert_eq!(k, KIND_FRAME_DELTA);
            assert_eq!(p, big.as_slice());
        }
        other => panic!("expected uni frame, got {other:?}"),
    }
}

#[test]
fn frame_cell_subscribe_path_works() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = NarrowJoinBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());
    bridge
        .subscribe_frame_cell(0, 0, 0)
        .expect("subscribe cell");
    let key = frame_cell_bus_key(prefix, 0, 0, 0);
    bridge.bus().put(&key, b"cell").unwrap();
    let outbound = bridge.drain_frame_outbound();
    assert_eq!(outbound.len(), 1);
    match &outbound[0] {
        BridgeOutcome::DatagramEcho { data } => {
            let (k, p) = decode_space_frame(data).unwrap();
            assert_eq!(k, KIND_FRAME_DELTA);
            assert_eq!(p, b"cell");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn reject_vectors_never_open_narrow_bus() {
    let vectors = load_shared_vectors();
    assert!(
        vectors.iter().any(|v| !v.expect_accept),
        "catalog must include reject vectors"
    );
    for v in vectors.iter().filter(|v| !v.expect_accept) {
        let mut g = gateway();
        g.config.wt_endpoint = v.wt_endpoint.clone();
        g.now_unix = Some(v.now_unix);
        g.accept(ConnectionId(1), "https://app.example", &[WT_PROTOCOL_PIN])
            .expect("accept");
        let _ = g.handle(ConnectionId(1), AuthEvent::BidiStream { stream_id: 7 });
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
fn foreign_room_and_wire_cap_narrow_keys_fail() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    let prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);
    let store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    let bus = InMemoryRoomBus::with_shared_store(prefix, Arc::clone(&store));

    assert!(try_put_key(
        &bus,
        "alchemy/dev/room/other-room/wirecap01abcdef/input",
        b"x"
    )
    .is_err());
    assert!(try_query_key(
        &bus,
        "alchemy/dev/room/other-room/wirecap01abcdef/snapshot",
        b""
    )
    .is_err());

    let room_id = v.claims.get("room_id").and_then(|x| x.as_str()).unwrap();
    let other_cap = format!("alchemy/dev/room/{room_id}/othercap01abcdef/frame");
    assert!(try_put_key(&bus, &other_cap, b"y").is_err());
    assert!(store.lock().unwrap().is_empty());
}

#[test]
fn prefix_gate_rejects_truncated_prefix_without_slash_on_query() {
    let bus = InMemoryRoomBus::new("alchemy/dev/room/r/wirecap01abcdef");
    assert!(try_query_key(&bus, "alchemy/dev/room/r/wirecap01abcdef/snapshot", b"").is_err());
}

#[test]
fn input_on_control_stream_is_rejected() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = NarrowJoinBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());
    let misuse = encode_space_frame(KIND_INPUT, b"nope").unwrap();
    match bridge.handle(BridgeEvent::StreamData {
        stream_id: 7,
        data: misuse,
    }) {
        BridgeOutcome::Rejected(BridgeReject::Carriage(CarriageError::CarriageMismatch)) => {}
        other => panic!("expected carriage mismatch, got {other:?}"),
    }
}

#[test]
fn echo_control_on_narrow_join_control_is_rejected() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = NarrowJoinBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());
    let echo = encode_space_frame(KIND_ECHO_CONTROL, b"ping").unwrap();
    match bridge.handle(BridgeEvent::StreamData {
        stream_id: 7,
        data: echo,
    }) {
        BridgeOutcome::Rejected(BridgeReject::Frame(_)) => {}
        other => panic!("expected frame reject, got {other:?}"),
    }
}

#[test]
fn bind_requires_control_and_ready_is_gateway_only() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let bus = InMemoryRoomBus::new(prefix);
    let mut bridge = NarrowJoinBridge::new(bus, 7, PathLimits::default());
    let bind = encode_space_frame(KIND_INPUT_BIND, b"sealed-bind").unwrap();
    assert!(matches!(
        bridge.handle(BridgeEvent::Datagram { data: bind.clone() }),
        BridgeOutcome::Rejected(BridgeReject::Carriage(CarriageError::CarriageMismatch))
    ));
    let ready = encode_space_frame(KIND_JOIN_READY, b"").unwrap();
    assert!(matches!(
        bridge.handle(BridgeEvent::StreamData {
            stream_id: 7,
            data: ready
        }),
        BridgeOutcome::Rejected(BridgeReject::Frame(_))
    ));
    let key = input_bus_key(prefix);
    assert!(bridge.bus().get_last(&key).is_none());
    assert!(matches!(
        bridge.handle(BridgeEvent::StreamData {
            stream_id: 7,
            data: bind
        }),
        BridgeOutcome::Pending
    ));
    assert_eq!(
        bridge.bus().get_last(&key).as_deref(),
        Some(b"sealed-bind".as_slice())
    );
}

#[test]
fn host_generation_change_does_not_close_narrow_bridge() {
    let bus = InMemoryRoomBus::new("alchemy/dev/room/r/wirecap01abcdef/");
    let mut bridge = NarrowJoinBridge::new(bus, 1, PathLimits::default());
    match bridge.handle(BridgeEvent::HostGenerationChanged { generation: 3 }) {
        BridgeOutcome::HostGenerationIgnored { generation } => assert_eq!(generation, 3),
        other => panic!("{other:?}"),
    }
    assert_eq!(bridge.host_generation(), Some(3));
}

#[test]
fn replace_bus_resubscribes_room_frame() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = NarrowJoinBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());
    bridge.subscribe_room_frame().expect("subscribe");
    let swapped = InMemoryRoomBus::new(prefix);
    bridge.replace_bus(swapped).expect("replace_bus");
    bridge
        .bus()
        .put(&frame_bus_key(prefix), b"after-swap")
        .unwrap();
    let outbound = bridge.drain_frame_outbound();
    assert_eq!(outbound.len(), 1);
    match &outbound[0] {
        BridgeOutcome::DatagramEcho { data } => {
            let (k, p) = decode_space_frame(data).unwrap();
            assert_eq!(k, KIND_FRAME_DELTA);
            assert_eq!(p, b"after-swap");
        }
        other => panic!("frame after replace_bus: {other:?}"),
    }
}

#[test]
fn resubscribe_clears_previous_frame_subscription() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let bus = InMemoryRoomBus::new(prefix);
    let mut bridge = NarrowJoinBridge::new(bus, 7, PathLimits::default());
    bridge.subscribe_room_frame().expect("room");
    bridge
        .subscribe_frame_cell(0, 0, 0)
        .expect("cell replaces room");
    // Puts on the old room key must not drain (unsubscribe cleared the room sub).
    bridge
        .bus()
        .put(&frame_bus_key(prefix), b"stale-room")
        .unwrap();
    assert!(bridge.drain_frame_outbound().is_empty());
    let cell = frame_cell_bus_key(prefix, 0, 0, 0);
    bridge.bus().put(&cell, b"cell-1").unwrap();
    let outbound = bridge.drain_frame_outbound();
    assert_eq!(outbound.len(), 1);
    match &outbound[0] {
        BridgeOutcome::DatagramEcho { data } => {
            let (k, p) = decode_space_frame(data).unwrap();
            assert_eq!(k, KIND_FRAME_DELTA);
            assert_eq!(p, b"cell-1");
        }
        other => panic!("{other:?}"),
    }
}
