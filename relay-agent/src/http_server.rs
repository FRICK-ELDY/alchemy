use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::agent_state::{
    AgentState, AllocateResponse, CounterGuard, JtiDedupe, KeyCache, CERT_TTL_SECS, CN_GUEST,
    CN_HOST, MAX_BODY_BYTES, MAX_CONNECTIONS, MAX_HEADER_BYTES, MAX_IN_FLIGHT,
};
use crate::metrics::{self, RelayMetrics};
use crate::openssl_version;
use crate::throughput::{SubjectThroughput, ThroughputError};
use crate::wt_allocate;

pub(crate) fn relay_metrics() -> &'static Arc<RelayMetrics> {
    static M: OnceLock<Arc<RelayMetrics>> = OnceLock::new();
    M.get_or_init(|| Arc::new(RelayMetrics::default()))
}

#[derive(Debug, Deserialize)]
struct AllocateRequest {
    allocation_token: String,
    /// Client-held keypair CSR (P0-4). Agent signs only; never returns a private key.
    /// Missing / `null` / blank → `csr_pem_required` (`Option` so JSON null is not `invalid_json`).
    #[serde(default)]
    csr_pem: Option<String>,
}

pub fn content_length(buf: &[u8]) -> Option<usize> {
    let s = std::str::from_utf8(buf).ok()?;
    for line in s.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            return v.trim().parse().ok();
        }
        if line.is_empty() {
            break;
        }
    }
    None
}

pub fn find_body_start(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Reject when Content-Length exceeds cap (call as soon as headers are complete).
pub fn content_length_over_limit(buf: &[u8], limit: usize) -> bool {
    content_length(buf).is_some_and(|cl| cl > limit)
}

/// True when `RELAY_AGENT_LISTEN` is loopback-only (P0-4: refuse non-loopback cleartext).
pub fn is_loopback_listen(listen: &str) -> bool {
    let listen = listen.trim();
    if let Ok(addr) = listen.parse::<std::net::SocketAddr>() {
        return addr.ip().is_loopback();
    }
    // `localhost:7450` is not a SocketAddr literal.
    let Some((host, port)) = listen.rsplit_once(':') else {
        return false;
    };
    if port.parse::<u16>().is_err() {
        return false;
    }
    let host = host.trim().trim_matches(|c| c == '[' || c == ']');
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

/// Refuse serve when the OS-resolved bind address is not loopback (hosts remap of `localhost`).
pub fn ensure_bound_loopback(listener: &TcpListener) -> Result<()> {
    let addr = listener.local_addr().context("local_addr")?;
    if !addr.ip().is_loopback() {
        anyhow::bail!(
            "bound address {addr} is not loopback — refuse cleartext serve (P0-4); check RELAY_AGENT_LISTEN / hosts"
        );
    }
    Ok(())
}

pub fn run() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let listen = std::env::var("RELAY_AGENT_LISTEN").unwrap_or_else(|_| "127.0.0.1:7450".into());
    if !is_loopback_listen(&listen) {
        anyhow::bail!(
            "RELAY_AGENT_LISTEN={listen} is not loopback — refuse cleartext bind (P0-4). Use 127.0.0.1 / localhost / ::1, or terminate TLS in front and keep Agent on loopback"
        );
    }
    let jwks_url = std::env::var("WORLD_JWKS_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:4003/.well-known/jwks.json".into());
    let relay_id = std::env::var("RELAY_ID").unwrap_or_else(|_| "alchemy-official".into());
    let wt_endpoint = std::env::var("RELAY_AGENT_WT_ENDPOINT")
        .or_else(|_| std::env::var("WT_ENDPOINT"))
        .unwrap_or_else(|_| "https://gateway.example/wt".into());
    let tls_dir =
        PathBuf::from(std::env::var("RELAY_TLS_DIR").unwrap_or_else(|_| "/etc/alchemy/tls".into()));
    let work_dir = PathBuf::from(
        std::env::var("RELAY_AGENT_WORK_DIR").unwrap_or_else(|_| "/tmp/alchemy-relay-agent".into()),
    );
    fs::create_dir_all(&work_dir).context("create work dir")?;

    let state = Arc::new(AgentState {
        jwks_url,
        relay_id,
        wt_endpoint,
        client_ca_cert: tls_dir.join("client-ca-cert.pem"),
        client_ca_key: tls_dir.join("client-ca-key.pem"),
        work_dir,
        cache: RwLock::new(KeyCache {
            keys: HashMap::new(),
            fetched_at: Instant::now() - Duration::from_secs(3600),
        }),
        openssl: PathBuf::from(std::env::var("OPENSSL_BIN").unwrap_or_else(|_| "openssl".into())),
        cert_issue_lock: Mutex::new(()),
        in_flight: Arc::new(Mutex::new(0)),
        connections: Arc::new(Mutex::new(0)),
        jti_seen: Mutex::new(JtiDedupe::new()),
        unknown_kid_until: Mutex::new(HashMap::new()),
        throughput: Mutex::new(SubjectThroughput::from_env()),
    });

    // P1-5: fail before serving, not on the first Allocation (older OpenSSL rejects the flags).
    let openssl_version =
        openssl_version::ensure_supported(&state.openssl).context("OpenSSL requirement not met")?;
    log::info!("openssl {openssl_version} ({})", state.openssl.display());

    if !state.client_ca_cert.is_file() || !state.client_ca_key.is_file() {
        anyhow::bail!(
            "missing client CA at {:?} / {:?} (run gen-wan-dev-certs.sh)",
            state.client_ca_cert,
            state.client_ca_key
        );
    }

    state.refresh_jwks().context("initial JWKS fetch")?;
    metrics::maybe_spawn_from_env(Arc::clone(relay_metrics()));
    let listener = TcpListener::bind(&listen).with_context(|| format!("bind {listen}"))?;
    // String allow-list can be fooled by hosts remap of `localhost`; verify the bound IP.
    ensure_bound_loopback(&listener)?;
    let bound = listener.local_addr().context("local_addr after bind")?;
    log::info!(
        "relay-agent x0083/x0088/x0157 (CSR-only + WT ticket allocate + subject throughput) listening on http://{bound} (listen={listen}) relay_id={} jwks={} wt_endpoint={} cert_ttl_secs={CERT_TTL_SECS} max_body={MAX_BODY_BYTES} max_in_flight={MAX_IN_FLIGHT} max_connections={MAX_CONNECTIONS}",
        state.relay_id,
        state.jwks_url,
        state.wt_endpoint
    );

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                log::warn!("accept: {e}");
                continue;
            }
        };
        let state = Arc::clone(&state);
        let Some(conn_guard) = CounterGuard::try_acquire(&state.connections, MAX_CONNECTIONS)
        else {
            let mut s = stream;
            let _ = write_http(&mut s, 503, "{\"error\":\"too_many_connections\"}");
            continue;
        };
        thread::spawn(move || {
            let _conn = conn_guard;
            if let Err(e) = handle_client(stream, &state) {
                log::warn!("request failed: {e:#}");
            }
        });
    }
    Ok(())
}

pub fn handle_client(mut stream: TcpStream, state: &AgentState) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_HEADER_BYTES + MAX_BODY_BYTES {
            return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
        }
        if let Some(body_start) = find_body_start(&buf) {
            if body_start > MAX_HEADER_BYTES {
                return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
            }
            if content_length_over_limit(&buf, MAX_BODY_BYTES) {
                return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
            }
            if let Some(cl) = content_length(&buf) {
                while buf.len() < body_start + cl {
                    let n = stream.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > body_start + MAX_BODY_BYTES {
                        return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
                    }
                }
            } else {
                // No Content-Length: reject POST bodies larger than cap once headers done.
                if buf.len().saturating_sub(body_start) > MAX_BODY_BYTES {
                    return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
                }
            }
            break;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
        }
    }

    let req = String::from_utf8_lossy(&buf);
    let first = req.lines().next().unwrap_or("");
    if first.starts_with("GET /health") {
        return write_http(&mut stream, 200, "{\"ok\":true}");
    }
    let is_wt_allocate = first.starts_with("POST /v1/wt/allocate");
    let is_allocate = first.starts_with("POST /v1/allocate");
    if !is_wt_allocate && !is_allocate {
        return write_http(&mut stream, 404, "{\"error\":\"not_found\"}");
    }

    let _inflight = match CounterGuard::try_acquire(&state.in_flight, MAX_IN_FLIGHT) {
        Some(g) => g,
        None => {
            if is_wt_allocate {
                relay_metrics().inc_wt_allocate_err();
                return write_http(&mut stream, 503, "{\"error\":\"too_many_requests\"}");
            }
            return allocate_deny(&mut stream, 503, "{\"error\":\"too_many_requests\"}");
        }
    };

    let body = match find_body_start(&buf) {
        Some(i) => &buf[i..],
        None => {
            if is_wt_allocate {
                relay_metrics().inc_wt_allocate_err();
                return write_http(&mut stream, 400, "{\"error\":\"bad_request\"}");
            }
            return allocate_deny(&mut stream, 400, "{\"error\":\"bad_request\"}");
        }
    };
    // Size rejects stay on write_http (same as pre-path 413) — not allocate_errors_total.
    if body.len() > MAX_BODY_BYTES {
        return write_http(&mut stream, 413, "{\"error\":\"too_large\"}");
    }

    if is_wt_allocate {
        return wt_allocate::handle_wt_allocate(&mut stream, state, body, relay_metrics());
    }

    let req_json: AllocateRequest = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return allocate_deny(&mut stream, 400, "{\"error\":\"invalid_json\"}"),
    };
    let csr_pem = req_json.csr_pem.as_deref().unwrap_or("").trim();
    if csr_pem.is_empty() {
        return allocate_deny(&mut stream, 400, "{\"error\":\"csr_pem_required\"}");
    }
    if !csr_pem.contains("BEGIN CERTIFICATE REQUEST") {
        return allocate_deny(&mut stream, 400, "{\"error\":\"invalid_csr_pem\"}");
    }

    let claims = match state.verify_allocation(&req_json.allocation_token) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("allocate deny: {e:#}");
            return allocate_deny(&mut stream, 401, "{\"error\":\"invalid_allocation_token\"}");
        }
    };

    // x0088: verified sub + peer IP short/long windows — before openssl / jti burn.
    // No X-Forwarded-For: under loopback/SSH tunnel peer is usually 127.0.0.1 (IP ≈ process-wide).
    let peer_ip = match stream.peer_addr() {
        Ok(a) => a.ip(),
        Err(e) => {
            log::warn!("allocate deny: peer_addr unavailable: {e}");
            return allocate_deny(&mut stream, 503, "{\"error\":\"peer_unavailable\"}");
        }
    };
    match state.hit_throughput(&claims.sub, peer_ip) {
        Ok(()) => {}
        Err(ThroughputError::Limited {
            axis,
            retry_after_secs,
        }) => {
            // throttled_total is the specific series; errors_total also increments (same as other denies).
            relay_metrics().inc_allocate_throttled(axis);
            log::warn!(
                "allocate throttle axis={} sub_len={} retry_after={retry_after_secs}",
                axis.as_str(),
                claims.sub.len()
            );
            return allocate_deny_retry_after(
                &mut stream,
                429,
                "{\"error\":\"rate_limited\"}",
                retry_after_secs,
            );
        }
        Err(ThroughputError::LockPoisoned) => {
            log::error!("allocate deny: throughput lock poisoned");
            return allocate_deny(&mut stream, 503, "{\"error\":\"internal_error\"}");
        }
    }

    // Reserve jti before openssl so parallel same-jti cannot both issue; release on fail.
    if let Err(e) = state.try_reserve_jti(&claims.jti) {
        log::warn!("allocate deny: {e:#}");
        return allocate_deny(&mut stream, 401, "{\"error\":\"jti_reused\"}");
    }

    let (cert_pem, ca_pem) = match state.sign_csr(csr_pem, &claims.role) {
        Ok(v) => v,
        Err(e) => {
            state.release_jti(&claims.jti);
            log::error!("cert issue: {e:#}");
            return allocate_deny(&mut stream, 500, "{\"error\":\"cert_issue_failed\"}");
        }
    };

    let cn = if claims.role == "host" {
        CN_HOST
    } else {
        CN_GUEST
    };
    let room_jti = claims.room_jti.clone();
    let alloc_jti = claims.jti.clone();
    let resp = AllocateResponse {
        role: claims.role,
        room_id: claims.room_id,
        wire_cap: claims.wire_cap,
        cert_pem,
        ca_pem,
        expires_in: CERT_TTL_SECS,
        cn: cn.to_string(),
    };
    // Client never saw the body → release so the same jti can retry.
    let body = match serde_json::to_string(&resp) {
        Ok(b) => b,
        Err(e) => {
            state.release_jti(&claims.jti);
            relay_metrics().inc_allocate_err();
            return Err(e.into());
        }
    };
    match write_http(&mut stream, 200, &body) {
        Ok(()) => {
            relay_metrics().inc_allocate_ok();
            log::info!(
                "allocate ok room_jti={room_jti} alloc_jti={alloc_jti} room_id={} role={}",
                resp.room_id,
                resp.role
            );
            Ok(())
        }
        Err(e) => {
            state.release_jti(&claims.jti);
            relay_metrics().inc_allocate_err();
            Err(e)
        }
    }
}

fn allocate_deny(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    relay_metrics().inc_allocate_err();
    write_http(stream, status, body)
}

fn allocate_deny_retry_after(
    stream: &mut TcpStream,
    status: u16,
    body: &str,
    retry_after_secs: u64,
) -> Result<()> {
    relay_metrics().inc_allocate_err();
    write_http_retry_after(stream, status, body, retry_after_secs)
}

pub fn write_http(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    write_http_retry_after(stream, status, body, 0)
}

pub fn write_http_retry_after(
    stream: &mut TcpStream,
    status: u16,
    body: &str,
    retry_after_secs: u64,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let retry = if retry_after_secs > 0 {
        format!("Retry-After: {retry_after_secs}\r\n")
    } else {
        String::new()
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{retry}Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    Ok(())
}
