//! x015f: live wtransport server ↔ client narrow join (Intent / frame / snapshot).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alchemy_protocol::space_transport::{
    decode_space_frame, encode_space_frame, frame_bus_key, input_bus_key, snapshot_bus_key,
    PathLimits, KIND_FRAME_DELTA, KIND_INPUT, KIND_SNAPSHOT_QUERY,
};
use alchemy_protocol::wt_control::{encode_auth_ticket_frame, WT_PROTOCOL_PIN};
use alchemy_protocol::wt_ticket::VECTOR_NOW_UNIX;
use alchemy_wt_gateway::{
    accept_if_allowed, drive_connection, AuthGateway, ConnCancelRegistry, ConnIdGen, GatewayConfig,
    InMemoryRoomBus, RecordingAllocate, RoomBus, TicketVerifier, TicketVerifyError, VerifiedTicket,
};
use serde_json::Value;
use wtransport::endpoint::ConnectOptions;
use wtransport::{ClientConfig, Endpoint, Identity, ServerConfig, VarInt};

/// Test double: accepts any JWT string and returns a fixed verified ticket.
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

fn demo_ticket() -> VerifiedTicket {
    VerifiedTicket {
        sub: "user-live-1".into(),
        room_id: "demo-room".into(),
        wire_cap: "wirecap01abcdef".into(),
        role: "guest".into(),
        jti: "jti-live-1".into(),
        exp: VECTOR_NOW_UNIX + 300,
        renewable_until: VECTOR_NOW_UNIX + 8 * 3600,
        allowed_prefix: "alchemy/dev/room/demo-room/wirecap01abcdef/".into(),
        spk_hash: None,
    }
}

async fn wait_bus(slot: &Arc<Mutex<Option<InMemoryRoomBus>>>) -> InMemoryRoomBus {
    for _ in 0..200 {
        if let Some(bus) = slot.lock().expect("bus slot").clone() {
            return bus;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("server did not publish InMemoryRoomBus after auth");
}

#[tokio::test]
async fn live_wt_intent_frame_snapshot_roundtrip() {
    let identity = Identity::self_signed(["localhost", "127.0.0.1", "::1"]).expect("identity");
    let digest = identity.certificate_chain().as_slice()[0].hash();

    let server_config = ServerConfig::builder()
        .with_bind_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .with_identity(identity)
        .max_idle_timeout(Some(Duration::from_secs(10)))
        .unwrap()
        .build();

    let server = Endpoint::server(server_config).expect("server");
    let bound = server.local_addr().expect("local addr");
    let url = format!("https://127.0.0.1:{}/wt", bound.port());

    let ticket = demo_ticket();
    let prefix = ticket.allowed_prefix.clone();
    let bus_slot: Arc<Mutex<Option<InMemoryRoomBus>>> = Arc::new(Mutex::new(None));
    let bus_slot_server = Arc::clone(&bus_slot);

    let mut gateway = AuthGateway::new(
        GatewayConfig::new(url.clone(), ["https://app.example"]),
        FixedJwtVerifier(ticket),
        RecordingAllocate::new(),
    );
    gateway.now_unix = Some(VECTOR_NOW_UNIX);
    let gateway = Arc::new(tokio::sync::Mutex::new(gateway));
    let ids = Arc::new(ConnIdGen::default());

    let gw_accept = Arc::clone(&gateway);
    let ids_accept = Arc::clone(&ids);
    let server_task = tokio::spawn(async move {
        let incoming = server.accept().await;
        let session_request = incoming.await.expect("session request");
        let conn_id = ids_accept.next();
        let mut g = gw_accept.lock().await;
        let connection = accept_if_allowed(&mut *g, conn_id, session_request)
            .await
            .expect("accept");
        drop(g);
        let slot = bus_slot_server;
        let cancels = Arc::new(ConnCancelRegistry::default());
        drive_connection(
            gw_accept,
            conn_id,
            connection,
            PathLimits::default(),
            cancels,
            move |ctx| {
                let bus = InMemoryRoomBus::new(ctx.allowed_prefix);
                *slot.lock().expect("bus slot") = Some(bus.clone());
                Ok(bus)
            },
        )
        .await
    });

    let client_config = ClientConfig::builder()
        .with_bind_default()
        .with_server_certificate_hashes([digest])
        .max_idle_timeout(Some(Duration::from_secs(10)))
        .unwrap()
        .build();
    let client = Endpoint::client(client_config).expect("client");
    let connect_opts = ConnectOptions::builder(&url)
        .add_header("origin", "https://app.example")
        .add_header("wt-available-protocols", WT_PROTOCOL_PIN)
        .build();
    let conn = client.connect(connect_opts).await.expect("connect");

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .expect("open bi")
        .await
        .expect("bi ready");
    let frame = encode_auth_ticket_frame("header.payload.sig").expect("ticket frame");
    send.write_all(&frame).await.expect("write ticket");

    let bus = wait_bus(&bus_slot).await;

    // 1) Intent / input put
    let intent = encode_space_frame(KIND_INPUT, b"sealed-intent-live").unwrap();
    conn.send_datagram(intent).expect("intent datagram");
    for _ in 0..50 {
        if bus.get_last(&input_bus_key(&prefix)).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        bus.get_last(&input_bus_key(&prefix)),
        Some(b"sealed-intent-live".to_vec())
    );

    // 2) Host frame → client frame_delta datagram
    bus.put(&frame_bus_key(&prefix), b"frame-live-1")
        .expect("host frame put");
    let mut got_frame = false;
    for _ in 0..50 {
        if let Ok(dgram) =
            tokio::time::timeout(Duration::from_millis(20), conn.receive_datagram()).await
        {
            let data = dgram.expect("datagram").to_vec();
            let (k, p) = decode_space_frame(&data).expect("frame decode");
            assert_eq!(k, KIND_FRAME_DELTA);
            assert_eq!(p, b"frame-live-1");
            got_frame = true;
            break;
        }
    }
    assert!(got_frame, "expected KIND_FRAME_DELTA datagram");

    // 3) Snapshot query on control stream
    bus.put(&snapshot_bus_key(&prefix), b"snap-live-1")
        .expect("snapshot put");
    let req = encode_space_frame(KIND_SNAPSHOT_QUERY, b"").unwrap();
    send.write_all(&req).await.expect("snapshot query");
    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(2), recv.read(&mut buf))
        .await
        .expect("snapshot timeout")
        .expect("snapshot read")
        .expect("snapshot eof");
    let (k, p) = decode_space_frame(&buf[..n]).expect("snapshot decode");
    assert_eq!(k, KIND_SNAPSHOT_QUERY);
    assert_eq!(p, b"snap-live-1");

    conn.close(VarInt::from_u32(0), b"done");
    let server_result = tokio::time::timeout(Duration::from_secs(2), server_task)
        .await
        .expect("server task timeout")
        .expect("server task join");
    assert!(
        server_result.is_ok(),
        "drive_connection ended with {server_result:?}"
    );
}
