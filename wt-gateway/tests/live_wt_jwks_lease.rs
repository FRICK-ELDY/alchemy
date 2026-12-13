//! x0163: live WT with real JWKS HTTP + RS256 ticket; lease renew ACK on the wire.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use alchemy_protocol::space_transport::{decode_space_frame, PathLimits, KIND_LEASE_RENEW_ACK};
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::wt_control::{encode_auth_ticket_frame, WT_PROTOCOL_PIN};
use alchemy_protocol::wt_lease::{
    decode_lease_renew_ack_payload, encode_lease_renew_frame, sign_lease_pop, LEASE_ACK_OK,
};
use alchemy_protocol::wt_ticket::VECTOR_NOW_UNIX;
use alchemy_wt_gateway::{
    accept_if_allowed, drive_connection, spk_hash_hex, AuthGateway, ConnCancelRegistry, ConnIdGen,
    GatewayConfig, InMemoryRoomBus, JwtTicketVerifier, RecordingAllocate, TicketVerifier,
    WtCloseCode,
};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde_json::json;
use wtransport::endpoint::ConnectOptions;
use wtransport::{ClientConfig, Endpoint, Identity, ServerConfig, VarInt};

fn testdata_jwks_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/jwks")
}

fn encoding_key() -> EncodingKey {
    let pem = std::fs::read(testdata_jwks_dir().join("jwt.key.pem")).expect("jwt.key.pem");
    EncodingKey::from_rsa_pem(&pem).expect("EncodingKey")
}

fn serve_jwks() -> (String, thread::JoinHandle<()>) {
    let body = std::fs::read_to_string(testdata_jwks_dir().join("jwks.json")).expect("jwks.json");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind jwks");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}/.well-known/jwks.json");
    let handle = thread::spawn(move || {
        for _ in 0..16 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let ok = req.starts_with("GET ")
                && (req.contains("/.well-known/jwks.json") || req.contains(" / "));
            let (status, payload) = if ok {
                ("200 OK", body.as_str())
            } else {
                ("404 Not Found", "{\"error\":\"not_found\"}")
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (url, handle)
}

fn sign_guest_jwt(endpoint: &str, spk_hash: &str, jti: &str) -> String {
    let claims = json!({
        "iss": "alchemy-world",
        "aud": endpoint,
        "sub": "11111111-2222-3333-4444-555555555555",
        "room_id": "demo-room",
        "wire_cap": "wirecap01abcdef",
        "role": "guest",
        "jti": jti,
        "iat": VECTOR_NOW_UNIX,
        "exp": VECTOR_NOW_UNIX + 300,
        "renewable_until": VECTOR_NOW_UNIX + 8 * 3600,
        "spk_hash": spk_hash,
    });
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("x0163-test".into());
    encode(&header, &claims, &encoding_key()).expect("sign jwt")
}

fn sign_forged_jwt(endpoint: &str) -> String {
    // Different RSA than JWKS fixture → signature fails against published kid key.
    let other = EncodingKey::from_rsa_pem(
        &std::fs::read(testdata_jwks_dir().join("forged.key.pem")).expect("forged.key.pem"),
    )
    .expect("forged EncodingKey");

    let claims = json!({
        "iss": "alchemy-world",
        "aud": endpoint,
        "sub": "11111111-2222-3333-4444-555555555555",
        "room_id": "demo-room",
        "wire_cap": "wirecap01abcdef",
        "role": "guest",
        "jti": "ffffffff-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        "iat": VECTOR_NOW_UNIX,
        "exp": VECTOR_NOW_UNIX + 300,
        "renewable_until": VECTOR_NOW_UNIX + 8 * 3600,
        "spk_hash": "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925",
    });
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("x0163-test".into());
    encode(&header, &claims, &other).expect("forged jwt")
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
async fn live_wt_jwks_ticket_accepted_and_lease_renew_ack() {
    let (jwks_url, _jwks_thread) = serve_jwks();
    let verifier = JwtTicketVerifier::new(&jwks_url);

    let session_sk = generate_signing_key();
    let session_pub = public_key_bytes(&session_sk);
    let spk = spk_hash_hex(&session_pub).expect("spk_hash");

    let identity = Identity::self_signed(["localhost", "127.0.0.1", "::1"]).expect("identity");
    let digest = identity.certificate_chain().as_slice()[0].hash();

    let server_config = ServerConfig::builder()
        .with_bind_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .with_identity(identity)
        .max_idle_timeout(Some(Duration::from_secs(15)))
        .unwrap()
        .build();
    let server = Endpoint::server(server_config).expect("server");
    let bound = server.local_addr().expect("local addr");
    let url = format!("https://127.0.0.1:{}/wt", bound.port());
    let jwt = sign_guest_jwt(&url, &spk, "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee");

    let bus_slot: Arc<Mutex<Option<InMemoryRoomBus>>> = Arc::new(Mutex::new(None));
    let bus_slot_server = Arc::clone(&bus_slot);
    let mut gateway = AuthGateway::new(
        GatewayConfig::new(url.clone(), ["https://app.example"]),
        verifier,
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
        let cancels = Arc::new(ConnCancelRegistry::default());
        drive_connection(
            gw_accept,
            conn_id,
            connection,
            PathLimits::default(),
            cancels,
            move |ctx| {
                let bus = InMemoryRoomBus::new(ctx.allowed_prefix);
                *bus_slot_server.lock().expect("bus slot") = Some(bus.clone());
                Ok(bus)
            },
        )
        .await
    });

    let client_config = ClientConfig::builder()
        .with_bind_default()
        .with_server_certificate_hashes([digest])
        .max_idle_timeout(Some(Duration::from_secs(15)))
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
    let frame = encode_auth_ticket_frame(&jwt).expect("ticket frame");
    send.write_all(&frame).await.expect("write ticket");

    let _bus = wait_bus(&bus_slot).await;
    {
        let g = gateway.lock().await;
        assert_eq!(g.allocate.call_count(), 1);
        assert!(!g.allocate.calls[0].lease_renew);
    }

    let renew_now = VECTOR_NOW_UNIX + 400;
    {
        let mut g = gateway.lock().await;
        g.now_unix = Some(renew_now);
    }
    let sig = sign_lease_pop(
        &session_sk,
        "11111111-2222-3333-4444-555555555555",
        "demo-room",
        "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        renew_now as u64,
        b"x0163-lease-1",
    );
    let renew =
        encode_lease_renew_frame(&session_pub, renew_now as u64, b"x0163-lease-1", &sig).unwrap();
    send.write_all(&renew).await.expect("write renew");

    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(3), recv.read(&mut buf))
        .await
        .expect("ack timeout")
        .expect("ack read")
        .expect("ack eof");
    let (kind, payload) = decode_space_frame(&buf[..n]).expect("ack decode");
    assert_eq!(kind, KIND_LEASE_RENEW_ACK);
    let ack = decode_lease_renew_ack_payload(payload).expect("ack payload");
    assert_eq!(ack.status, LEASE_ACK_OK);

    {
        let g = gateway.lock().await;
        assert_eq!(g.allocate.call_count(), 2);
        assert!(g.allocate.calls[1].lease_renew);
    }

    conn.close(VarInt::from_u32(0), b"done");
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
}

#[tokio::test]
async fn live_wt_jwks_forged_ticket_rejected() {
    let (jwks_url, _jwks_thread) = serve_jwks();
    let verifier = JwtTicketVerifier::new(&jwks_url);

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
    let forged = sign_forged_jwt(&url);

    let bus_slot: Arc<Mutex<Option<InMemoryRoomBus>>> = Arc::new(Mutex::new(None));
    let bus_slot_server = Arc::clone(&bus_slot);
    let mut gateway = AuthGateway::new(
        GatewayConfig::new(url.clone(), ["https://app.example"]),
        verifier,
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
        let cancels = Arc::new(ConnCancelRegistry::default());
        drive_connection(
            gw_accept,
            conn_id,
            connection,
            PathLimits::default(),
            cancels,
            move |ctx| {
                let bus = InMemoryRoomBus::new(ctx.allowed_prefix);
                *bus_slot_server.lock().expect("bus slot") = Some(bus.clone());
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
    let (mut send, _recv) = conn
        .open_bi()
        .await
        .expect("open bi")
        .await
        .expect("bi ready");
    let frame = encode_auth_ticket_frame(&forged).expect("ticket frame");
    send.write_all(&frame).await.expect("write ticket");

    for _ in 0..30 {
        if bus_slot.lock().expect("slot").is_some() {
            panic!("forged JWT must not open RoomBus");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    {
        let g = gateway.lock().await;
        assert_eq!(g.allocate.call_count(), 0);
    }

    let server_result = tokio::time::timeout(Duration::from_secs(3), server_task)
        .await
        .expect("server join timeout")
        .expect("server join");
    assert!(
        matches!(
            server_result,
            Err(WtCloseCode::AuthFailed) | Err(WtCloseCode::AuthTimeout)
        ),
        "got {server_result:?}"
    );
}

#[test]
fn jwt_ticket_verifier_fetches_fixture_jwks_http() {
    let (jwks_url, _t) = serve_jwks();
    let verifier = JwtTicketVerifier::new(&jwks_url);
    let session_sk = generate_signing_key();
    let spk = spk_hash_hex(&public_key_bytes(&session_sk)).unwrap();
    let endpoint = "https://gateway.example/wt";
    let jwt = sign_guest_jwt(endpoint, &spk, "bbbbbbbb-bbbb-4ccc-8ddd-eeeeeeeeeeee");
    let ticket = verifier
        .verify_jwt(&jwt, endpoint, VECTOR_NOW_UNIX)
        .expect("jwks http verify");
    assert_eq!(ticket.room_id, "demo-room");
    assert_eq!(ticket.spk_hash.as_deref(), Some(spk.as_str()));
}

#[test]
fn jwt_ticket_verifier_from_url_str_fail_closed() {
    assert!(JwtTicketVerifier::from_url_str(None).is_err());
    assert!(JwtTicketVerifier::from_url_str(Some("")).is_err());
    assert!(JwtTicketVerifier::from_url_str(Some("   ")).is_err());
    let v = JwtTicketVerifier::from_url_str(Some("http://127.0.0.1:9/jwks")).unwrap();
    assert_eq!(v.jwks_url(), "http://127.0.0.1:9/jwks");
}
