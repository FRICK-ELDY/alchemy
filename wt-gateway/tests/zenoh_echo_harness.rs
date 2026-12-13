//! x0158: ticket → allocate gate → control/Datagram Echo (protocol harness).
//!
//! CI uses in-memory room bus (completion condition 1: integration test). Live
//! co-located zenohd is exercised via [`alchemy_wt_gateway::bind_zenoh_echo`] and
//! the ignored `live_zenoh_mtls_smoke` when env PEMs are set.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alchemy_protocol::space_transport::{
    assert_shared_carriage_vectors, encode_space_frame, CarriageError, KIND_ECHO_CONTROL,
    KIND_ECHO_DATAGRAM, KIND_FRAME_DELTA,
};
use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
use alchemy_protocol::wt_ticket::{load_shared_vectors, VECTOR_NOW_UNIX};
use alchemy_wt_gateway::{
    try_put_key, AuthEvent, AuthGateway, AuthOutcome, BridgeEvent, BridgeOutcome, BridgeReject,
    ClaimsTicketVerifier, ConnectionId, EchoBridge, GatewayConfig, InMemoryRoomBus, PathLimits,
    RecordingAllocate, RoomBus,
};

#[test]
fn space_transport_shared_carriage_vectors() {
    // D19: Gateway consumes protocol vectors — no local carriage JSON copy.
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
    g.accept(conn, "https://app.example", &[WT_PROTOCOL_PIN])
        .expect("accept");
    let _ = g.handle(conn, AuthEvent::BidiStream { stream_id: 7 });
    let out = g.complete_with_claims(conn, claims);
    let AuthOutcome::Authenticated { allowed_prefix, .. } = out else {
        panic!("expected Authenticated, got {out:?}");
    };
    assert_eq!(g.control_stream(conn), Some(7));
    assert_eq!(g.allocate.call_count(), 1);
    allowed_prefix
}

#[test]
fn ticket_allocate_control_and_datagram_echo_roundtrip() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    let prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);

    let bus = InMemoryRoomBus::new(prefix.clone());
    let mut bridge = EchoBridge::new(bus, 7, PathLimits::default());

    let ctrl = encode_space_frame(KIND_ECHO_CONTROL, b"ctrl-ping").unwrap();
    match bridge.handle(BridgeEvent::StreamData {
        stream_id: 7,
        data: ctrl.clone(),
    }) {
        BridgeOutcome::ControlEcho { data } => assert_eq!(data, ctrl),
        other => panic!("control echo: {other:?}"),
    }
    assert_eq!(
        bridge.bus().get_last(&format!("{prefix}echo/control")),
        Some(b"ctrl-ping".to_vec())
    );

    let dg = encode_space_frame(KIND_ECHO_DATAGRAM, b"dg-ping").unwrap();
    match bridge.handle(BridgeEvent::Datagram { data: dg.clone() }) {
        BridgeOutcome::DatagramEcho { data } => assert_eq!(data, dg),
        other => panic!("datagram echo: {other:?}"),
    }
    assert_eq!(
        bridge.bus().get_last(&format!("{prefix}echo/datagram")),
        Some(b"dg-ping".to_vec())
    );
}

#[test]
fn control_kind_on_datagram_is_rejected() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    let prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);
    let mut bridge = EchoBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());

    let misuse = encode_space_frame(KIND_ECHO_CONTROL, b"nope").unwrap();
    match bridge.handle(BridgeEvent::Datagram { data: misuse }) {
        BridgeOutcome::Rejected(BridgeReject::Carriage(CarriageError::CarriageMismatch)) => {}
        other => panic!("expected carriage mismatch, got {other:?}"),
    }
    assert!(bridge.bus().get_last("unused").is_none());
}

#[test]
fn datagram_kind_on_control_stream_is_rejected() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    let prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);
    let mut bridge = EchoBridge::new(InMemoryRoomBus::new(prefix), 7, PathLimits::default());

    let misuse = encode_space_frame(KIND_ECHO_DATAGRAM, b"nope").unwrap();
    match bridge.handle(BridgeEvent::StreamData {
        stream_id: 7,
        data: misuse,
    }) {
        BridgeOutcome::Rejected(BridgeReject::Carriage(CarriageError::CarriageMismatch)) => {}
        other => panic!("expected carriage mismatch, got {other:?}"),
    }
}

#[test]
fn foreign_room_and_wire_cap_puts_fail() {
    let v = load_shared_vectors()
        .into_iter()
        .find(|v| v.id == "valid_guest")
        .expect("valid_guest");
    let mut g = gateway();
    let prefix = auth_with_control_stream(&mut g, ConnectionId(1), &v.claims);
    let store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    let bus = InMemoryRoomBus::with_shared_store(prefix, Arc::clone(&store));

    let other_room = "alchemy/dev/room/other-room/wirecap01abcdef/echo/control";
    assert!(try_put_key(&bus, other_room, b"x").is_err());

    let room_id = v.claims.get("room_id").and_then(|x| x.as_str()).unwrap();
    let other_cap = format!("alchemy/dev/room/{room_id}/othercap01abcdef/echo/datagram");
    assert!(try_put_key(&bus, &other_cap, b"y").is_err());
    assert!(store.lock().unwrap().is_empty());
}

#[test]
fn host_generation_change_does_not_close_bridge() {
    let bus = InMemoryRoomBus::new("alchemy/dev/room/r/wirecap01abcdef/");
    let mut bridge = EchoBridge::new(bus, 1, PathLimits::default());
    match bridge.handle(BridgeEvent::HostGenerationChanged { generation: 9 }) {
        BridgeOutcome::HostGenerationIgnored { generation } => assert_eq!(generation, 9),
        other => panic!("{other:?}"),
    }
    assert_eq!(bridge.host_generation(), Some(9));
    // Still accepts Echo after generation bump.
    let ctrl = encode_space_frame(KIND_ECHO_CONTROL, b"still").unwrap();
    assert!(matches!(
        bridge.handle(BridgeEvent::StreamData {
            stream_id: 1,
            data: ctrl,
        }),
        BridgeOutcome::ControlEcho { .. }
    ));
}

#[test]
fn one_wt_one_bus_no_pooling() {
    let a = InMemoryRoomBus::new("alchemy/dev/room/r/wirecap01abcdef/");
    let b = InMemoryRoomBus::new("alchemy/dev/room/r/wirecap01abcdef/");
    a.put("alchemy/dev/room/r/wirecap01abcdef/echo/control", b"a")
        .unwrap();
    assert!(b
        .get_last("alchemy/dev/room/r/wirecap01abcdef/echo/control")
        .is_none());
}

#[test]
fn oversized_frame_delta_echoes_on_uni_stream() {
    let prefix = "alchemy/dev/room/r/wirecap01abcdef/";
    let mut bridge = EchoBridge::new(
        InMemoryRoomBus::new(prefix),
        7,
        PathLimits {
            max_datagram_size: 32,
        },
    );
    let payload = vec![b'x'; 64];
    let frame = encode_space_frame(KIND_FRAME_DELTA, &payload).unwrap();
    let _ = bridge.handle(BridgeEvent::UniStream { stream_id: 99 });
    // Split across two UniData writes to exercise buffering.
    let (a, b) = frame.split_at(8);
    assert!(matches!(
        bridge.handle(BridgeEvent::UniData {
            stream_id: 99,
            data: a.to_vec(),
        }),
        BridgeOutcome::Pending
    ));
    match bridge.handle(BridgeEvent::UniData {
        stream_id: 99,
        data: b.to_vec(),
    }) {
        BridgeOutcome::UniEcho { stream_id, data } => {
            assert_eq!(stream_id, 99);
            assert_eq!(data, frame);
        }
        other => panic!("uni echo: {other:?}"),
    }
    assert_eq!(
        bridge.bus().get_last(&format!("{prefix}echo/datagram")),
        Some(payload)
    );
}

#[test]
fn prefix_gate_rejects_truncated_prefix_without_slash() {
    let bus = InMemoryRoomBus::new("alchemy/dev/room/r/wirecap01abcdef"); // missing trailing /
    assert!(try_put_key(
        &bus,
        "alchemy/dev/room/r/wirecap01abcdef/echo/control",
        b"x"
    )
    .is_err());
}

#[test]
fn guest_identity_debug_redacts_key_pem() {
    use alchemy_wt_gateway::GuestIdentity;
    use std::path::PathBuf;
    let id = GuestIdentity {
        cert_pem: "CERT".into(),
        key_pem: "SECRET_KEY_MATERIAL".into(),
        ca_pem: "CA".into(),
        cert_path: PathBuf::from("c.pem"),
        key_path: PathBuf::from("k.pem"),
    };
    let s = format!("{id:?}");
    assert!(!s.contains("SECRET_KEY_MATERIAL"));
    assert!(s.contains("<redacted>"));
}

#[test]
fn http_wt_allocate_posts_csr_and_returns_identity() {
    use alchemy_wt_gateway::{AllocateClient, AllocateRequest, HttpWtAllocate};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).expect("read");
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&raw[..pos]);
                let content_len = header.lines().find_map(|l| {
                    let l = l.to_ascii_lowercase();
                    l.strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                });
                let body_start = pos + 4;
                if let Some(len) = content_len {
                    if raw.len() >= body_start + len {
                        break;
                    }
                } else if n < chunk.len() {
                    break;
                }
            }
        }
        let req = String::from_utf8_lossy(&raw);
        assert!(req.contains("POST /v1/wt/allocate"));
        assert!(req.contains("wt_ticket"));
        assert!(req.contains("BEGIN CERTIFICATE REQUEST"));
        let body = r#"{"cert_pem":"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n","ca_pem":"-----BEGIN CERTIFICATE-----\nCA\n-----END CERTIFICATE-----\n","role":"guest","room_id":"demo-room","wire_cap":"wirecap01abcdef","expires_in":300,"cn":"alchemy-guest","sub":"user-1","ticket_jti":"jti-1"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).expect("write");
    });

    let work = std::env::temp_dir().join(format!("alchemy-wt-http-alloc-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&work);
    let mut client = HttpWtAllocate::new(format!("http://{addr}"), work.clone());
    let resp = client
        .allocate(&AllocateRequest {
            sub: "user-1".into(),
            room_id: "demo-room".into(),
            wire_cap: "wirecap01abcdef".into(),
            allowed_prefix: "alchemy/dev/room/demo-room/wirecap01abcdef/".into(),
            ticket_jwt: "aaa.bbb.ccc".into(),
            lease_renew: false,
        })
        .expect("allocate");
    assert!(resp.ok);
    let id = resp.identity.expect("identity");
    assert!(id.cert_pem.contains("BEGIN CERTIFICATE"));
    assert!(id.key_path.is_file());
    server.join().expect("server");
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn bind_zenoh_echo_requires_readable_pem_paths() {
    use alchemy_wt_gateway::{bind_zenoh_echo, GuestIdentity, PathLimits};
    use std::path::PathBuf;
    let id = GuestIdentity {
        cert_pem: String::new(),
        key_pem: String::new(),
        ca_pem: String::new(),
        cert_path: PathBuf::from("/no/such/cert.pem"),
        key_path: PathBuf::from("/no/such/key.pem"),
    };
    assert!(bind_zenoh_echo(
        &id,
        "alchemy/dev/room/r/wirecap01abcdef/",
        "tcp/127.0.0.1:1",
        1,
        PathLimits::default(),
    )
    .is_err());
}

/// Live zenohd mTLS Echo — run manually with co-located router + guest certs.
#[test]
#[ignore = "requires ZENOH_CONNECT + guest PEM env; co-located zenohd"]
fn live_zenoh_mtls_smoke() {
    use alchemy_wt_gateway::{bind_zenoh_echo, GuestIdentity, PathLimits};
    use std::path::PathBuf;
    let endpoint = std::env::var("ZENOH_CONNECT").expect("ZENOH_CONNECT");
    let cert = std::env::var("ZENOH_TLS_CONNECT_CERT").expect("cert");
    let key = std::env::var("ZENOH_TLS_CONNECT_KEY").expect("key");
    let prefix = std::env::var("ALCHEMY_ALLOWED_PREFIX").expect("prefix");
    let id = GuestIdentity {
        cert_pem: String::new(),
        key_pem: String::new(),
        ca_pem: String::new(),
        cert_path: PathBuf::from(cert),
        key_path: PathBuf::from(key),
    };
    let bridge = bind_zenoh_echo(&id, prefix, &endpoint, 1, PathLimits::default()).expect("bind");
    let key = format!("{}echo/control", bridge.bus().allowed_prefix());
    bridge.bus().put(&key, b"live").expect("put");
}
