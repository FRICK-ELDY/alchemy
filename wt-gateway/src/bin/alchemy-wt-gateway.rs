//! x0163: **production** WebTransport Gateway (JWKS + HTTP allocate + Zenoh bus).
//!
//! # Guarantees
//! - `JwtTicketVerifier` from `WORLD_JWKS_URL` (fail-closed if unset/empty).
//! - `HttpWtAllocate::from_env` (`RELAY_WT_ALLOCATE_URL`).
//! - Live accept (`live-wt`) + [`zenoh_bus_factory`] after allocate identity.
//! - Optional loopback revoke listener (`WT_GATEWAY_INTERNAL_*`).
//!
//! # Non-guarantees
//! - Demo Fixed-JWT path (use `alchemy-wt-gateway-demo`).
//! - Browser shell login / ticket mint; Chrome CI.
//!
//! ```text
//! cargo run --features live-wt --bin alchemy-wt-gateway
//! ```

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

fn is_loopback(addr: SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
use alchemy_wt_gateway::{
    accept_if_allowed, base64url_nopad, drive_connection, revoke_listen_config_from_env,
    serve_revoke_listener, zenoh_bus_factory, AuthGateway, ConnCancelRegistry, ConnIdGen,
    GatewayConfig, HttpWtAllocate, JwtTicketVerifier,
};
use wtransport::{Endpoint, Identity, ServerConfig};

const DEFAULT_BIND: &str = "127.0.0.1:4433";

fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("alchemy-wt-gateway: {}", msg.as_ref());
    std::process::exit(2);
}

fn parse_origins(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[tokio::main]
async fn main() {
    eprintln!("=== alchemy-wt-gateway (x0163 production) ===");

    let verifier = JwtTicketVerifier::from_env().unwrap_or_else(|e| fail(e));
    let allocate = HttpWtAllocate::from_env().unwrap_or_else(|e| fail(e.to_string()));
    let zenoh_connect = std::env::var("ZENOH_CONNECT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fail("ZENOH_CONNECT unset/empty (co-located zenohd required)"));

    let bind: SocketAddr = std::env::var("WT_GATEWAY_BIND")
        .unwrap_or_else(|_| DEFAULT_BIND.into())
        .parse()
        .unwrap_or_else(|e| fail(format!("bad WT_GATEWAY_BIND: {e}")));
    if !is_loopback(bind) {
        eprintln!(
            "warning: WT_GATEWAY_BIND={bind} is not loopback; D3d expects co-located / private bind"
        );
    }

    let origins_raw = std::env::var("WT_GATEWAY_ORIGINS").unwrap_or_else(|_| {
        fail("WT_GATEWAY_ORIGINS unset (comma-separated Origin allowlist required)")
    });
    let origins = parse_origins(&origins_raw);
    if origins.is_empty() {
        fail("WT_GATEWAY_ORIGINS empty");
    }

    let identity = Identity::self_signed(["localhost", "127.0.0.1", "::1"])
        .unwrap_or_else(|e| fail(format!("self-signed identity: {e}")));
    let cert = &identity.certificate_chain().as_slice()[0];
    let digest = cert.hash();
    let certhash = base64url_nopad(digest.as_ref());
    let health_cert = std::env::var_os("ALCHEMY_WT_CERT_FILE").map(|path| (path, cert.to_pem()));

    let server_config = ServerConfig::builder()
        .with_bind_address(bind)
        .with_identity(identity)
        .max_idle_timeout(Some(Duration::from_secs(30)))
        .unwrap_or_else(|e| fail(format!("idle timeout: {e}")));
    let server_config = server_config.build();
    let server = Endpoint::server(server_config).unwrap_or_else(|e| fail(format!("server: {e}")));
    let local = server
        .local_addr()
        .unwrap_or_else(|e| fail(format!("local addr: {e}")));
    let host = match local.ip() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(_) => "127.0.0.1".to_string(),
    };
    let default_endpoint = format!("https://{host}:{}/wt", local.port());
    let wt_endpoint = std::env::var("WT_GATEWAY_ENDPOINT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_endpoint);

    let gateway = AuthGateway::new(
        GatewayConfig::new(wt_endpoint.clone(), origins.iter().map(String::as_str)),
        verifier,
        allocate,
    );
    let gateway = Arc::new(tokio::sync::Mutex::new(gateway));
    let ids = Arc::new(ConnIdGen::default());
    let cancels = Arc::new(ConnCancelRegistry::default());

    match revoke_listen_config_from_env() {
        Ok(Some(cfg)) => {
            let gw = Arc::clone(&gateway);
            let reg = Arc::clone(&cancels);
            eprintln!("internal revoke: http://{}/internal/v1/wt/revoke", cfg.bind);
            tokio::spawn(async move {
                if let Err(e) = serve_revoke_listener(gw, reg, cfg).await {
                    eprintln!("internal revoke listener stopped: {e}");
                }
            });
        }
        Ok(None) => eprintln!("internal revoke: off"),
        Err(e) => fail(e),
    }

    eprintln!("listen:        {local}");
    eprintln!("wt_endpoint:   {wt_endpoint}");
    eprintln!(
        "jwks:          {}",
        std::env::var("WORLD_JWKS_URL").unwrap_or_default()
    );
    eprintln!(
        "allocate:      {}",
        std::env::var("RELAY_WT_ALLOCATE_URL").unwrap_or_default()
    );
    eprintln!("zenoh:         {zenoh_connect}");
    eprintln!("origins:       {origins_raw}");
    eprintln!("protocols:     {WT_PROTOCOL_PIN}");
    eprintln!("certhash:      {certhash}");
    if let Some((path, pem)) = health_cert {
        std::fs::write(path, pem)
            .unwrap_or_else(|e| fail(format!("write ALCHEMY_WT_CERT_FILE: {e}")));
    }
    if let Ok(path) = std::env::var("ALCHEMY_WT_CERTHASH_FILE") {
        if let Err(e) = std::fs::write(&path, &certhash) {
            fail(format!("write ALCHEMY_WT_CERTHASH_FILE: {e}"));
        }
    }
    eprintln!("(self-signed; replace Identity for production TLS)");
    eprintln!("waiting for WebTransport sessions…");

    loop {
        let incoming = server.accept().await;
        let gw = Arc::clone(&gateway);
        let ids = Arc::clone(&ids);
        let cancels = Arc::clone(&cancels);
        let zenoh = zenoh_connect.clone();
        tokio::spawn(async move {
            let session_request = match incoming.await {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("session handshake error: {e}");
                    return;
                }
            };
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
            let on_bus = zenoh_bus_factory(zenoh);
            let result =
                drive_connection(Arc::clone(&gw), conn_id, connection, cancels, on_bus).await;
            eprintln!("session {conn_id:?} ended: {result:?}");
        });
    }
}
