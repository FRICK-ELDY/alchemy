//! x0160: **local-only** WebTransport Gateway demo for browser shell verification.
//!
//! # Guarantees
//! - Loopback self-signed WT accept (`live-wt`) wired to AuthGateway + NarrowJoinBridge.
//! - Prints SHA-256 cert hash (base64url, no padding) and a ready `?live=1` URL.
//! - Fixed JWT verifier: **any** ticket string authenticates (never use in production).
//! - After auth, seeds snapshot + periodic frame puts on [`InMemoryRoomBus`].
//!
//! # Non-guarantees
//! - Production JWKS / allocate / zenohd / multi-tenant isolation.
//! - Binding outside loopback (refuses non-loopback IPs; never `0.0.0.0` / `::`).
//!
//! ```text
//! cargo run --features live-wt --bin alchemy-wt-gateway-demo
//! ```

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use alchemy_protocol::space_transport::{frame_bus_key, snapshot_bus_key, PathLimits};
use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
use alchemy_wt_gateway::{
    accept_if_allowed, drive_connection, revoke_listen_config_from_env, serve_revoke_listener,
    AuthGateway, ConnCancelRegistry, ConnIdGen, GatewayConfig, InMemoryRoomBus, RecordingAllocate,
    RoomBus, TicketVerifier, TicketVerifyError, VerifiedTicket,
};
use serde_json::Value;
use wtransport::{Endpoint, Identity, ServerConfig};

const DEFAULT_BIND: &str = "127.0.0.1:4433";
const DEFAULT_SHELL_ORIGIN: &str = "http://127.0.0.1:8080";
const DEMO_PREFIX: &str = "alchemy/dev/room/demo-room/wirecap01abcdef/";

/// Accepts any JWT bytes and returns a fixed demo ticket (local verify only).
struct DemoJwtVerifier {
    ticket: VerifiedTicket,
}

impl TicketVerifier for DemoJwtVerifier {
    fn verify_jwt(
        &self,
        _token: &str,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        Ok(self.ticket.clone())
    }

    fn verify_claims(
        &self,
        _claims: &BTreeMap<String, Value>,
        _wt_endpoint: &str,
        _now_unix: i64,
    ) -> Result<VerifiedTicket, TicketVerifyError> {
        Ok(self.ticket.clone())
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}

fn demo_ticket(now: i64) -> VerifiedTicket {
    VerifiedTicket {
        sub: "demo-user".into(),
        room_id: "demo-room".into(),
        wire_cap: "wirecap01abcdef".into(),
        role: "guest".into(),
        jti: "demo-jti".into(),
        exp: now + 3600,
        renewable_until: now + 8 * 3600,
        allowed_prefix: DEMO_PREFIX.into(),
        spk_hash: None,
    }
}

fn base64url_nopad(bytes: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= bytes.len() {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | (bytes[i + 2] as u32);
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push(T[(n & 63) as usize] as char);
        i += 3;
    }
    match bytes.len() - i {
        1 => {
            let n = (bytes[i] as u32) << 16;
            out.push(T[((n >> 18) & 63) as usize] as char);
            out.push(T[((n >> 12) & 63) as usize] as char);
        }
        2 => {
            let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
            out.push(T[((n >> 18) & 63) as usize] as char);
            out.push(T[((n >> 12) & 63) as usize] as char);
            out.push(T[((n >> 6) & 63) as usize] as char);
        }
        _ => {}
    }
    out
}

fn assert_loopback(addr: SocketAddr) {
    // True loopback only — never 0.0.0.0 / :: (would expose Fixed JWT on all interfaces).
    match addr.ip() {
        IpAddr::V4(v4) if v4.is_loopback() => {}
        IpAddr::V6(v6) if v6.is_loopback() => {}
        other => {
            eprintln!("refusing non-loopback bind {other} (demo is local-only; use 127.0.0.1)");
            std::process::exit(2);
        }
    }
}

fn seed_bus(bus: &InMemoryRoomBus) {
    let prefix = bus.allowed_prefix().to_string();
    let _ = bus.put(&snapshot_bus_key(&prefix), b"demo-snap-1");
    let _ = bus.put(&frame_bus_key(&prefix), b"demo-frame-1");
}

#[tokio::main]
async fn main() {
    eprintln!("=== alchemy-wt-gateway-demo (x0160) ===");
    eprintln!("LOCAL DEMO ONLY — Fixed JWT accepts any ticket; no JWKS / zenohd.");
    eprintln!("Do not expose this process beyond loopback.");

    let bind: SocketAddr = std::env::var("WT_DEMO_BIND")
        .unwrap_or_else(|_| DEFAULT_BIND.into())
        .parse()
        .unwrap_or_else(|e| {
            eprintln!("bad WT_DEMO_BIND: {e}");
            std::process::exit(2);
        });
    assert_loopback(bind);

    let shell_origin =
        std::env::var("WT_DEMO_SHELL_ORIGIN").unwrap_or_else(|_| DEFAULT_SHELL_ORIGIN.into());
    if !(shell_origin.starts_with("http://127.0.0.1:")
        || shell_origin.starts_with("http://localhost:")
        || shell_origin.starts_with("http://[::1]:"))
    {
        eprintln!(
            "refusing WT_DEMO_SHELL_ORIGIN={shell_origin} (use http://127.0.0.1:… / localhost / [::1])"
        );
        std::process::exit(2);
    }

    let identity =
        Identity::self_signed(["localhost", "127.0.0.1", "::1"]).expect("self-signed identity");
    let digest = identity.certificate_chain().as_slice()[0].hash();
    let certhash = base64url_nopad(digest.as_ref());

    let server_config = ServerConfig::builder()
        .with_bind_address(bind)
        .with_identity(identity)
        .max_idle_timeout(Some(Duration::from_secs(30)))
        .expect("idle timeout")
        .build();
    let server = Endpoint::server(server_config).expect("server endpoint");
    let local = server.local_addr().expect("local addr");
    let host = match local.ip() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(_) => "127.0.0.1".to_string(),
    };
    let wt_url = format!("https://{host}:{}/wt", local.port());
    let endpoint_for_config = wt_url.clone();

    let now = now_unix();
    let mut gateway = AuthGateway::new(
        GatewayConfig::new(
            endpoint_for_config,
            [shell_origin.as_str(), "http://localhost:8080"],
        ),
        DemoJwtVerifier {
            ticket: demo_ticket(now),
        },
        RecordingAllocate::new(),
    );
    gateway.now_unix = Some(now);
    let gateway = Arc::new(tokio::sync::Mutex::new(gateway));
    let ids = Arc::new(ConnIdGen::default());
    let cancels = Arc::new(ConnCancelRegistry::default());

    match revoke_listen_config_from_env() {
        Ok(Some(cfg)) => {
            let gw = Arc::clone(&gateway);
            let reg = Arc::clone(&cancels);
            eprintln!(
                "internal revoke: http://{}{} (token from WT_GATEWAY_INTERNAL_TOKEN)",
                cfg.bind,
                "/internal/v1/wt/revoke"
            );
            tokio::spawn(async move {
                if let Err(e) = serve_revoke_listener(gw, reg, cfg).await {
                    eprintln!("internal revoke listener stopped: {e}");
                }
            });
        }
        Ok(None) => {
            eprintln!("internal revoke: off (set WT_GATEWAY_INTERNAL_TOKEN to enable)");
        }
        Err(e) => {
            eprintln!("internal revoke config error: {e}");
            std::process::exit(2);
        }
    }

    let open_url =
        format!("{shell_origin}/?live=1&wt={wt_url}&ticket=demo.local.ticket&certhash={certhash}");

    eprintln!();
    eprintln!("listen:     {local}");
    eprintln!("protocols:  {WT_PROTOCOL_PIN}");
    eprintln!("origin ok:  {shell_origin} (and http://localhost:8080)");
    eprintln!("certhash:   {certhash}");
    eprintln!();
    eprintln!("1) Start the static shell (repo root):");
    eprintln!(
        "   caddy run --config client/web-guest/static/Caddyfile.live-demo.example --adapter caddyfile"
    );
    eprintln!("2) Open Chrome (Chromium) — URL also on stdout:");
    eprintln!("   {open_url}");
    println!("{open_url}");
    eprintln!();
    eprintln!("waiting for WebTransport sessions…");

    loop {
        let incoming = server.accept().await;
        let gw = Arc::clone(&gateway);
        let ids = Arc::clone(&ids);
        let cancels = Arc::clone(&cancels);
        tokio::spawn(async move {
            let session_request = match incoming.await {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("session handshake error: {e}");
                    return;
                }
            };
            let origin = session_request.origin().unwrap_or("<missing>");
            eprintln!(
                "session from {} origin={origin} path={} headers={:?}",
                session_request.remote_address(),
                session_request.path(),
                session_request.headers()
            );
            let conn_id = ids.next();
            let connection = {
                let mut g = gw.lock().await;
                match accept_if_allowed(&mut *g, conn_id, session_request).await {
                    Ok(c) => c,
                    Err(code) => {
                        eprintln!("accept denied: {}", code.as_str());
                        return;
                    }
                }
            };

            let bus_slot: Arc<Mutex<Option<InMemoryRoomBus>>> = Arc::new(Mutex::new(None));
            let bus_slot_seed = Arc::clone(&bus_slot);
            tokio::spawn(async move {
                for _ in 0..200 {
                    let bus = bus_slot_seed.lock().ok().and_then(|g| g.clone());
                    if let Some(bus) = bus {
                        seed_bus(&bus);
                        // Keep refreshing a frame so late datagram readers still see one.
                        for _ in 0..20 {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            let _ = bus.put(&frame_bus_key(bus.allowed_prefix()), b"demo-frame-1");
                        }
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });

            let result = drive_connection(
                Arc::clone(&gw),
                conn_id,
                connection,
                PathLimits::default(),
                cancels,
                move |ctx| {
                    let bus = InMemoryRoomBus::new(ctx.allowed_prefix);
                    seed_bus(&bus);
                    *bus_slot.lock().expect("bus slot") = Some(bus.clone());
                    Ok(bus)
                },
            )
            .await;
            eprintln!("session {conn_id:?} ended: {result:?}");
        });
    }
}
