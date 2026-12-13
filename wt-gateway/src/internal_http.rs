//! x0162: world → Gateway loopback HTTP revoke listener (`live-wt`).
//!
//! # Guarantees
//! - Bind is **loopback only** (default `127.0.0.1:7451`).
//! - `POST /internal/v1/wt/revoke` with matching `x-alchemy-internal-token` runs
//!   [`apply_revoke`](crate::apply_revoke) then signals [`ConnCancelRegistry`].
//! - Missing / wrong token → **401** (no SessionTable mutation).
//! - Zero matches still **200** (idempotent; world best-effort).
//!
//! # Non-guarantees
//! - TLS on the control plane (cleartext on loopback, same as relay-agent S2S).
//! - Durable retry when this process is down (world kick stays 200).
//! - CDN / non-loopback exposure.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use crate::auth::AuthGateway;
use crate::live::ConnCancelRegistry;
use crate::revoke::{apply_revoke, RevokeRequest};
use crate::AllocateClient;
use crate::TicketVerifier;

const REVOKE_PATH: &str = "/internal/v1/wt/revoke";
const TOKEN_HEADER: &str = "x-alchemy-internal-token";
const DEFAULT_LISTEN: &str = "127.0.0.1:7451";
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_BODY_BYTES: usize = 4 * 1024;

/// Loopback revoke listen config (token required when enabling).
#[derive(Debug, Clone)]
pub struct RevokeListenConfig {
    pub bind: SocketAddr,
    pub token: String,
}

/// Parse env for optional revoke listener.
///
/// - Neither `WT_GATEWAY_INTERNAL_TOKEN` nor `WT_GATEWAY_INTERNAL_LISTEN` → `Ok(None)`
/// - Listen set without token → **Err** (fail-closed)
/// - Token set → bind defaults to `127.0.0.1:7451`; non-loopback → **Err**
pub fn revoke_listen_config_from_env() -> Result<Option<RevokeListenConfig>, String> {
    let token = std::env::var("WT_GATEWAY_INTERNAL_TOKEN")
        .ok()
        .filter(|s| !s.is_empty());
    let listen = std::env::var("WT_GATEWAY_INTERNAL_LISTEN")
        .ok()
        .filter(|s| !s.is_empty());
    revoke_listen_config_from_parts(token, listen)
}

/// Pure parse of revoke listen config (testable without mutating process env).
pub fn revoke_listen_config_from_parts(
    token: Option<String>,
    listen: Option<String>,
) -> Result<Option<RevokeListenConfig>, String> {
    match (token, listen) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(
            "WT_GATEWAY_INTERNAL_LISTEN is set but WT_GATEWAY_INTERNAL_TOKEN is missing/empty \
             (fail-closed: unauthenticated revoke would mass-cut WT)"
                .into(),
        ),
        (Some(token), listen) => {
            let addr_s = listen.unwrap_or_else(|| DEFAULT_LISTEN.into());
            let bind: SocketAddr = addr_s
                .parse()
                .map_err(|e| format!("bad WT_GATEWAY_INTERNAL_LISTEN={addr_s}: {e}"))?;
            ensure_loopback_addr(bind)?;
            Ok(Some(RevokeListenConfig { bind, token }))
        }
    }
}

/// Refuse non-loopback bind addresses.
pub fn ensure_loopback_addr(addr: SocketAddr) -> Result<(), String> {
    match addr.ip() {
        IpAddr::V4(v4) if v4.is_loopback() => Ok(()),
        IpAddr::V6(v6) if v6.is_loopback() => Ok(()),
        other => Err(format!(
            "refuse non-loopback revoke bind {other} (use 127.0.0.1 / ::1)"
        )),
    }
}

/// Constant-time-ish equality for equal-length secrets (length mismatch fails fast).
fn token_eq(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Bind a loopback revoke listener (caller may read [`TcpListener::local_addr`]).
pub async fn bind_revoke_listener(bind: SocketAddr) -> Result<TcpListener, std::io::Error> {
    ensure_loopback_addr(bind)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let listener = TcpListener::bind(bind).await?;
    let bound = listener.local_addr()?;
    ensure_loopback_addr(bound)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    Ok(listener)
}

/// Bind from [`RevokeListenConfig`] and serve until the task is dropped.
pub async fn serve_revoke_listener<V, A>(
    gateway: Arc<Mutex<AuthGateway<V, A>>>,
    cancels: Arc<ConnCancelRegistry>,
    config: RevokeListenConfig,
) -> Result<(), std::io::Error>
where
    V: TicketVerifier + Send + 'static,
    A: AllocateClient + Send + 'static,
{
    let listener = bind_revoke_listener(config.bind).await?;
    serve_revoke_listener_from(listener, gateway, cancels, config.token).await
}

/// Serve revoke on an already-bound loopback [`TcpListener`].
pub async fn serve_revoke_listener_from<V, A>(
    listener: TcpListener,
    gateway: Arc<Mutex<AuthGateway<V, A>>>,
    cancels: Arc<ConnCancelRegistry>,
    token: String,
) -> Result<(), std::io::Error>
where
    V: TicketVerifier + Send + 'static,
    A: AllocateClient + Send + 'static,
{
    let bound = listener.local_addr()?;
    ensure_loopback_addr(bound)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;

    loop {
        let (stream, _) = listener.accept().await?;
        let gateway = Arc::clone(&gateway);
        let cancels = Arc::clone(&cancels);
        let token = token.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_conn(stream, gateway, cancels, &token).await {
                eprintln!("wt-gateway internal revoke: {e}");
            }
        });
    }
}

async fn handle_conn<V, A>(
    mut stream: TcpStream,
    gateway: Arc<Mutex<AuthGateway<V, A>>>,
    cancels: Arc<ConnCancelRegistry>,
    expected_token: &str,
) -> Result<(), String>
where
    V: TicketVerifier + Send + 'static,
    A: AllocateClient + Send + 'static,
{
    let (method, path, headers, body) = read_http_request(&mut stream).await?;

    if method != "POST" || path != REVOKE_PATH {
        write_http(&mut stream, 404, "{\"error\":\"not_found\"}").await?;
        return Ok(());
    }

    let provided = header_value(&headers, TOKEN_HEADER).unwrap_or("");
    if !token_eq(provided, expected_token) {
        write_http(&mut stream, 401, "{\"error\":\"unauthorized\"}").await?;
        return Ok(());
    }

    let req = match RevokeRequest::parse_json(&body) {
        Ok(r) => r,
        Err(e) => {
            write_http(
                &mut stream,
                400,
                &format!("{{\"error\":\"invalid_json\",\"detail\":{}}}", json_str(&e)),
            )
            .await?;
            return Ok(());
        }
    };

    // Signal sticky cancel **while holding** the gateway lock so drive_connection
    // cannot observe a revoked SessionTable entry before the latch is set
    // (otherwise lease/control handle may close as auth_failed instead of
    // session_revoked).
    {
        let mut g = gateway.lock().await;
        let closed = apply_revoke(&mut *g, &req);
        cancels.signal_many(closed.into_iter().map(|(id, _)| id));
    }

    write_http(&mut stream, 200, "{\"ok\":true}").await?;
    Ok(())
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

async fn read_http_request(
    stream: &mut TcpStream,
) -> Result<(String, String, Vec<(String, String)>, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end;
    loop {
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            return Err("eof before headers".into());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_HEADER_BYTES + MAX_BODY_BYTES {
            return Err("request too large".into());
        }
        if let Some(pos) = find_header_end(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err("headers too large".into());
        }
    }

    let header_bytes = &buf[..header_end];
    let header_str = std::str::from_utf8(header_bytes).map_err(|_| "headers not utf-8")?;
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().ok_or("empty request")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("missing method")?.to_string();
    let path = parts.next().ok_or("missing path")?.to_string();

    let mut headers = Vec::new();
    let mut content_length: Option<usize> = None;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_string();
        let val = v.trim().to_string();
        if key.eq_ignore_ascii_case("content-length") {
            content_length = val.parse().ok();
        }
        headers.push((key, val));
    }

    let body_start = header_end + 4;
    let mut body = if body_start <= buf.len() {
        buf[body_start..].to_vec()
    } else {
        Vec::new()
    };

    let need = content_length.unwrap_or(0);
    if need > MAX_BODY_BYTES {
        return Err("body too large".into());
    }
    while body.len() < need {
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| format!("read body: {e}"))?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
        if body.len() > MAX_BODY_BYTES {
            return Err("body too large".into());
        }
    }
    if content_length.is_some() {
        body.truncate(need);
    }

    Ok((method, path, headers, body))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_http(stream: &mut TcpStream, status: u16, body: &str) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(resp.as_bytes())
        .await
        .map_err(|e| format!("write: {e}"))?;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_eq_rejects_mismatch() {
        assert!(token_eq("secret", "secret"));
        assert!(!token_eq("secret", "Secret"));
        assert!(!token_eq("short", "longer"));
    }

    #[test]
    fn ensure_loopback_rejects_all_interfaces() {
        assert!(ensure_loopback_addr("127.0.0.1:7451".parse().unwrap()).is_ok());
        assert!(ensure_loopback_addr("[::1]:7451".parse().unwrap()).is_ok());
        assert!(ensure_loopback_addr("0.0.0.0:7451".parse().unwrap()).is_err());
        assert!(ensure_loopback_addr("192.168.1.1:7451".parse().unwrap()).is_err());
    }

    #[test]
    fn revoke_listen_config_fail_closed_without_token() {
        let err = revoke_listen_config_from_parts(None, Some("127.0.0.1:7451".into())).unwrap_err();
        assert!(err.contains("fail-closed"), "{err}");
    }

    #[test]
    fn revoke_listen_config_defaults_port_and_rejects_non_loopback() {
        assert!(revoke_listen_config_from_parts(None, None)
            .unwrap()
            .is_none());
        let cfg = revoke_listen_config_from_parts(Some("tok".into()), None)
            .unwrap()
            .expect("enabled");
        assert_eq!(cfg.bind, "127.0.0.1:7451".parse().unwrap());
        assert_eq!(cfg.token, "tok");
        assert!(
            revoke_listen_config_from_parts(Some("tok".into()), Some("0.0.0.0:9".into())).is_err()
        );
    }
}
