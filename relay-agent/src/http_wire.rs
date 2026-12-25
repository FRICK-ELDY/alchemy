//! Minimal HTTP/1.1 framing, loopback bind guard, and `/health` handler helpers for `relay-agent`.
//!
//! Guarantees:
//! - Refuses non-loopback `RELAY_AGENT_LISTEN` strings and OS-resolved bind addresses (P0-4).
//! - Parses `Content-Length` and header boundaries without allocating owned header maps.
//! - Serializes JSON HTTP/1.1 responses with optional `Retry-After` headers.
//!
//! Non-guarantees: chunked transfer encoding, keep-alive pipelining, or TLS termination.

use anyhow::{Context, Result};
use std::io::Write;
use std::net::{TcpListener, TcpStream};

use crate::agent_state::AgentState;
use crate::capacity::CapacityError;
use crate::metrics::RelayMetrics;

/// Extract `Content-Length` value from raw HTTP/1.1 request headers.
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

/// Locate the byte offset immediately following `\r\n\r\n`.
pub fn find_body_start(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Reject when `Content-Length` exceeds `limit` (call as soon as headers are complete).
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

/// Serve `GET /health` with current active allocation capacity state (200 OK or 429 overloaded).
///
/// Note: `/health` reflects relay capacity readiness for `world-server` failover (returning 429
/// when hard capacity is saturated). Do not wire this endpoint directly to an orchestrator
/// liveness probe that restarts the process on non-200.
pub(crate) fn handle_health(
    stream: &mut TcpStream,
    state: &AgentState,
    metrics: &RelayMetrics,
) -> Result<()> {
    match state.capacity_snapshot() {
        Ok(snap) => {
            metrics.set_active_allocations(snap.active as u64);
            if snap.is_overloaded() {
                let body = format!(
                    "{{\"ok\":false,\"overloaded\":true,\"active_allocations\":{},\"soft_limit\":{},\"hard_limit\":{}}}",
                    snap.active, snap.soft_limit, snap.hard_limit
                );
                write_http_retry_after(stream, 429, &body, snap.retry_after_secs)
            } else {
                let body = format!(
                    "{{\"ok\":true,\"active_allocations\":{},\"soft_limit\":{},\"hard_limit\":{},\"soft_exceeded\":{}}}",
                    snap.active,
                    snap.soft_limit,
                    snap.hard_limit,
                    snap.is_soft_exceeded()
                );
                write_http(stream, 200, &body)
            }
        }
        Err(CapacityError::LockPoisoned) | Err(CapacityError::HardLimitReached { .. }) => {
            write_http(stream, 503, "{\"ok\":false,\"error\":\"internal_error\"}")
        }
    }
}

/// Write a JSON HTTP/1.1 response without `Retry-After`.
pub fn write_http(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    write_http_retry_after(stream, status, body, 0)
}

/// Write a JSON HTTP/1.1 response with an optional `Retry-After` header when `retry_after_secs > 0`.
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
