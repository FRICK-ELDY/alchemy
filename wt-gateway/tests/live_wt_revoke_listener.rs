//! x0162: loopback internal HTTP revoke → apply_revoke + sticky ConnCancel + live close.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alchemy_protocol::space_transport::PathLimits;
use alchemy_protocol::wt_control::{
    encode_auth_ticket_frame, WtCloseCode, WT_PROTOCOL_PIN,
};
use alchemy_protocol::wt_ticket::VECTOR_NOW_UNIX;
use alchemy_wt_gateway::{
    accept_if_allowed, apply_revoke, bind_revoke_listener, drive_connection, ensure_loopback_addr,
    serve_revoke_listener_from, AuthEvent, AuthGateway, AuthOutcome, ConnCancel, ConnCancelRegistry,
    ConnectionId, GatewayConfig, InMemoryRoomBus, RecordingAllocate, RevokeRequest, TicketVerifier,
    TicketVerifyError, VerifiedTicket,
};
use serde_json::Value;
use wtransport::endpoint::ConnectOptions;
use wtransport::{ClientConfig, Endpoint, Identity, ServerConfig};

struct Dual(VerifiedTicket, VerifiedTicket);

impl TicketVerifier for Dual {
    fn verify_jwt(
        &self,
        token: &str,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        if token.contains("kick") {
            Ok(self.0.clone())
        } else {
            Ok(self.1.clone())
        }
    }

    fn verify_claims(
        &self,
        _claims: &BTreeMap<String, Value>,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        Ok(self.1.clone())
    }
}

fn ticket(sub: &str, jti: &str) -> VerifiedTicket {
    VerifiedTicket {
        sub: sub.into(),
        room_id: "demo-room".into(),
        wire_cap: "wirecap01abcdef".into(),
        role: "guest".into(),
        jti: jti.into(),
        exp: VECTOR_NOW_UNIX + 300,
        renewable_until: VECTOR_NOW_UNIX + 8 * 3600,
        allowed_prefix: "alchemy/dev/room/demo-room/wirecap01abcdef/".into(),
        spk_hash: None,
    }
}

fn post_revoke(addr: SocketAddr, token: &str, room_id: &str, sub: &str) -> u16 {
    let url = format!("http://{addr}/internal/v1/wt/revoke");
    let body = format!(r#"{{"room_id":"{room_id}","sub":"{sub}","reason":"kick"}}"#);
    match ureq::post(&url)
        .set("x-alchemy-internal-token", token)
        .set("content-type", "application/json")
        .send_string(&body)
    {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("post revoke failed: {e}"),
    }
}

#[test]
fn revoke_listen_rejects_non_loopback() {
    assert!(ensure_loopback_addr("0.0.0.0:7451".parse().unwrap()).is_err());
    assert!(ensure_loopback_addr("127.0.0.1:7451".parse().unwrap()).is_ok());
}

#[tokio::test]
async fn sticky_cancel_survives_signal_before_wait() {
    let c = ConnCancel::default();
    c.signal();
    tokio::time::timeout(Duration::from_millis(100), c.cancelled())
        .await
        .expect("sticky cancel must resolve without prior waiter");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_http_signals_target_cancel_only() {
    let kick = ticket("user-kick", "jti-kick");
    let ok = ticket("user-ok", "jti-ok");

    let mut gateway = AuthGateway::new(
        GatewayConfig::new("https://127.0.0.1:4433/wt", ["https://app.example"]),
        Dual(kick.clone(), ok.clone()),
        RecordingAllocate::new(),
    );
    gateway.now_unix = Some(VECTOR_NOW_UNIX);

    for (id, jwt) in [(1u64, "a.kick.b"), (2u64, "a.ok.b")] {
        let conn = ConnectionId(id);
        gateway
            .accept(conn, "https://app.example", &[WT_PROTOCOL_PIN])
            .expect("accept");
        let _ = gateway.handle(conn, AuthEvent::BidiStream { stream_id: 1 });
        let frame = encode_auth_ticket_frame(jwt).unwrap();
        let out = gateway.handle(
            conn,
            AuthEvent::StreamData {
                stream_id: 1,
                data: frame,
            },
        );
        assert!(
            matches!(out, AuthOutcome::Authenticated { .. }),
            "id={id} out={out:?}"
        );
    }

    let gateway = Arc::new(tokio::sync::Mutex::new(gateway));
    let cancels = Arc::new(ConnCancelRegistry::default());
    let (n1, _g1) = cancels.register(ConnectionId(1));
    let (n2, _g2) = cancels.register(ConnectionId(2));

    let token = "test-gw-token";
    let listener = bind_revoke_listener("127.0.0.1:0".parse().unwrap())
        .await
        .expect("bind");
    let addr = listener.local_addr().unwrap();
    {
        let gw = Arc::clone(&gateway);
        let reg = Arc::clone(&cancels);
        tokio::spawn(async move {
            let _ = serve_revoke_listener_from(listener, gw, reg, token.into()).await;
        });
    }
    tokio::task::yield_now().await;

    assert_eq!(post_revoke(addr, "wrong", "demo-room", "user-kick"), 401);
    {
        let g = gateway.lock().await;
        assert!(g.is_authenticated(ConnectionId(1)));
        assert!(g.is_authenticated(ConnectionId(2)));
    }

    assert_eq!(post_revoke(addr, token, "demo-room", "user-kick"), 200);

    // Sticky: waiters may arm *after* signal.
    tokio::time::timeout(Duration::from_secs(1), n1.cancelled())
        .await
        .expect("target sticky cancel");
    assert!(
        !n2.is_cancelled(),
        "survivor must not be cancelled"
    );

    {
        let g = gateway.lock().await;
        assert!(!g.is_authenticated(ConnectionId(1)));
        assert!(g.is_authenticated(ConnectionId(2)));
    }

    assert_eq!(post_revoke(addr, token, "demo-room", "user-kick"), 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_drive_connection_ends_session_revoked_on_http_revoke() {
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

    let kick = ticket("user-kick", "jti-live-kick");
    let mut gateway = AuthGateway::new(
        GatewayConfig::new(url.clone(), ["https://app.example"]),
        Dual(kick.clone(), kick.clone()),
        RecordingAllocate::new(),
    );
    gateway.now_unix = Some(VECTOR_NOW_UNIX);
    let gateway = Arc::new(tokio::sync::Mutex::new(gateway));
    let cancels = Arc::new(ConnCancelRegistry::default());
    let bus_slot: Arc<Mutex<Option<InMemoryRoomBus>>> = Arc::new(Mutex::new(None));

    let token = "live-revoke-token";
    let listener = bind_revoke_listener("127.0.0.1:0".parse().unwrap())
        .await
        .expect("bind");
    let revoke_addr = listener.local_addr().unwrap();
    {
        let gw = Arc::clone(&gateway);
        let reg = Arc::clone(&cancels);
        tokio::spawn(async move {
            let _ = serve_revoke_listener_from(listener, gw, reg, token.into()).await;
        });
    }

    let gw_accept = Arc::clone(&gateway);
    let cancels_drive = Arc::clone(&cancels);
    let slot = Arc::clone(&bus_slot);
    let server_task = tokio::spawn(async move {
        let incoming = server.accept().await;
        let session_request = incoming.await.expect("session request");
        let conn_id = ConnectionId(1);
        let connection = {
            let mut g = gw_accept.lock().await;
            accept_if_allowed(&mut *g, conn_id, session_request)
                .await
                .expect("accept")
        };
        drive_connection(
            gw_accept,
            conn_id,
            connection,
            PathLimits::default(),
            cancels_drive,
            move |ctx| {
                let bus = InMemoryRoomBus::new(ctx.allowed_prefix);
                *slot.lock().expect("bus") = Some(bus.clone());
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
    let frame = encode_auth_ticket_frame("header.kick.sig").expect("ticket");
    send.write_all(&frame).await.expect("write ticket");

    for _ in 0..200 {
        if bus_slot.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bus_slot.lock().unwrap().is_some(), "auth + bus open");

    assert_eq!(
        post_revoke(revoke_addr, token, "demo-room", "user-kick"),
        200
    );

    let result = tokio::time::timeout(Duration::from_secs(3), server_task)
        .await
        .expect("drive_connection should end")
        .expect("join");
    assert_eq!(result, Err(WtCloseCode::SessionRevoked));
}

#[tokio::test]
async fn apply_revoke_plus_signal_closes_session_code() {
    let mut g = AuthGateway::new(
        GatewayConfig::new("https://127.0.0.1:4433/wt", ["https://app.example"]),
        Dual(ticket("user-a", "jti-a"), ticket("user-a", "jti-a")),
        RecordingAllocate::new(),
    );
    g.now_unix = Some(VECTOR_NOW_UNIX);
    let conn = ConnectionId(7);
    g.accept(conn, "https://app.example", &[WT_PROTOCOL_PIN])
        .unwrap();
    let _ = g.handle(conn, AuthEvent::BidiStream { stream_id: 1 });
    let frame = encode_auth_ticket_frame("x.kick.y").unwrap();
    assert!(matches!(
        g.handle(
            conn,
            AuthEvent::StreamData {
                stream_id: 1,
                data: frame
            }
        ),
        AuthOutcome::Authenticated { .. }
    ));

    let cancels = Arc::new(ConnCancelRegistry::default());
    let (n, _guard) = cancels.register(ConnectionId(7));
    // Signal before waiter (sticky).
    let closed = apply_revoke(
        &mut g,
        &RevokeRequest {
            room_id: "demo-room".into(),
            sub: "user-a".into(),
            reason: "kick".into(),
        },
    );
    assert_eq!(closed.len(), 1);
    assert_eq!(
        closed[0].1,
        AuthOutcome::Close(WtCloseCode::SessionRevoked)
    );
    cancels.signal_many(closed.into_iter().map(|(id, _)| id));
    tokio::time::timeout(Duration::from_secs(1), n.cancelled())
        .await
        .expect("sticky after apply_revoke");
}
