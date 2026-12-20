//! Loopback HTTP `/metrics` server and fallback timing logger threads.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::host::{HostMetrics, InputGateSnapshot};

/// How host duration observability was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservabilityMode {
    /// `GET /metrics` scrape is listening.
    Scrape,
    /// Side-thread tick/input timing info logs (scrape off or bind/parse failed).
    TimingLog,
}

impl ObservabilityMode {
    /// Map `spawn_metrics_server` outcome to a mode (no threads spawned).
    pub fn from_metrics_server_result(result: &Result<(), String>) -> Self {
        match result {
            Ok(()) => Self::Scrape,
            Err(_) => Self::TimingLog,
        }
    }
}

/// Parse `ALCHEMY_METRICS_ADDR`; reject non-loopback. `None` = metrics off.
pub fn parse_metrics_addr(raw: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = raw
        .parse()
        .map_err(|e| format!("invalid ALCHEMY_METRICS_ADDR={raw:?}: {e}"))?;
    if !is_loopback_ip(addr.ip()) {
        return Err(format!(
            "ALCHEMY_METRICS_ADDR must be loopback (got {})",
            addr.ip()
        ));
    }
    Ok(addr)
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

pub(super) fn is_get_metrics_request(head: &str) -> bool {
    let line = head.lines().next().unwrap_or("").trim();
    let mut parts = line.split_whitespace();
    match (parts.next(), parts.next()) {
        (Some("GET"), Some(path)) => path == "/metrics" || path.starts_with("/metrics?"),
        _ => false,
    }
}

fn write_http(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn serve_one(stream: &mut TcpStream, metrics: &HostMetrics) {
    let Ok(peer) = stream.peer_addr() else {
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    };
    if !is_loopback_ip(peer.ip()) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = [0u8; 1024];
    let n = stream.read(&mut buf).unwrap_or(0);
    let head = std::str::from_utf8(&buf[..n]).unwrap_or("");
    if !is_get_metrics_request(head) {
        write_http(stream, "404 Not Found", "not found\n");
        return;
    }
    write_http(stream, "200 OK", &metrics.render_prometheus());
}

/// Bind then spawn a daemon thread serving `GET /metrics` (must be loopback).
///
/// Bind runs on the caller so failure can fall back to the timing logger.
pub fn spawn_metrics_server(addr: SocketAddr, metrics: Arc<HostMetrics>) -> Result<(), String> {
    let listener =
        TcpListener::bind(addr).map_err(|err| format!("host metrics bind {addr} failed: {err}"))?;
    thread::Builder::new()
        .name("host-metrics".into())
        .spawn(move || {
            log::info!("host metrics listening on http://{addr}/metrics (x0049)");
            for stream in listener.incoming() {
                match stream {
                    Ok(mut stream) => serve_one(&mut stream, &metrics),
                    Err(err) => log::warn!("host metrics accept: {err}"),
                }
            }
        })
        .map_err(|err| format!("spawn host-metrics failed: {err}"))?;
    Ok(())
}

/// Duration info logs on a side thread (metrics scrape unavailable).
///
/// Tick every 1s, input every 5s. Fixed schedule so a slow snapshot does not stretch
/// the next interval. Keeps percentile sort / `log::info!` off physics and zenoh-input.
/// Each `input_timing` line includes gate counter deltas + totals + `interval=` so early-drop
/// bias can be read without joining a separate `input gate:` line.
fn spawn_duration_timing_logger(metrics: Arc<HostMetrics>) {
    metrics.set_duration_logger_active(true);
    thread::Builder::new()
        .name("host-duration-timing-log".into())
        .spawn(move || {
            let tick_period = Duration::from_secs(1);
            let input_period = Duration::from_secs(5);
            let mut next_tick = Instant::now() + tick_period;
            let mut next_input = Instant::now() + input_period;
            let mut last_gate = InputGateSnapshot::default();
            let mut input_interval: u64 = 0;
            loop {
                let now = Instant::now();
                let wake = next_tick.min(next_input);
                if now < wake {
                    thread::sleep(wake - now);
                }
                if Instant::now() >= next_tick {
                    if let Some(p) = metrics.tick_window_percentiles() {
                        let sync = metrics
                            .sheet_arena_sync_window_percentiles()
                            .map(|s| {
                                format!(
                                    " sheet_arena_sync_samples={} sheet_arena_sync_p50_us={} sheet_arena_sync_p99_us={} sheet_arena_sync_max_us={}",
                                    s.count, s.p50, s.p99, s.max
                                )
                            })
                            .unwrap_or_default();
                        let sync_rows = metrics
                            .sheet_arena_sync_rows_total
                            .load(Ordering::Relaxed);
                        log::info!(
                            "tick_timing: samples={} p50_us={} p99_us={} max_us={} sheet_arena_sync_rows_total={}{sync}",
                            p.count,
                            p.p50,
                            p.p99,
                            p.max,
                            sync_rows,
                        );
                    }
                    next_tick += tick_period;
                    if Instant::now().saturating_duration_since(next_tick) >= tick_period {
                        next_tick = Instant::now() + tick_period;
                    }
                }
                if Instant::now() >= next_input {
                    let gate = metrics.input_gate_snapshot();
                    let delta = gate.saturating_delta(last_gate);
                    last_gate = gate;
                    input_interval = input_interval.saturating_add(1);
                    let timing = metrics
                        .input_window_percentiles()
                        .map(|p| {
                            format!(
                                " samples={} p50_us={} p99_us={} max_us={}",
                                p.count, p.p50, p.p99, p.max
                            )
                        })
                        .unwrap_or_default();
                    log::info!(
                        "input_timing: interval={input_interval} accepted={} leaves={} dropped_auth={} dropped_non_finite={} dropped_limits={} dropped_aead={} dropped_rate={} dropped_full={} accepted_total={} dropped_aead_total={} dropped_auth_total={} dropped_full_total={}{timing} (incl. early drops, last ~5s)",
                        delta.accepted,
                        delta.leaves,
                        delta.dropped_auth,
                        delta.dropped_finite,
                        delta.dropped_limits,
                        delta.dropped_aead,
                        delta.dropped_rate,
                        delta.dropped_full,
                        gate.accepted,
                        gate.dropped_aead,
                        gate.dropped_auth,
                        gate.dropped_full,
                    );
                    next_input += input_period;
                    if Instant::now().saturating_duration_since(next_input) >= input_period {
                        next_input = Instant::now() + input_period;
                    }
                }
            }
        })
        .expect("spawn host-duration-timing-log");
}

/// Start scrape and/or timing logs. `None` addr → timing logs only.
pub fn enable_observability(
    metrics: Arc<HostMetrics>,
    addr: Option<SocketAddr>,
) -> ObservabilityMode {
    match addr {
        Some(addr) => {
            let started = spawn_metrics_server(addr, Arc::clone(&metrics));
            let mode = ObservabilityMode::from_metrics_server_result(&started);
            if let Err(err) = started {
                log::error!("host metrics disabled: {err}");
                spawn_duration_timing_logger(metrics);
            }
            mode
        }
        None => {
            spawn_duration_timing_logger(metrics);
            ObservabilityMode::TimingLog
        }
    }
}

/// Start metrics if `ALCHEMY_METRICS_ADDR` is set; on parse/bind failure or unset, duration info logs.
///
/// Call before spawning zenoh-input (`spawn_input_gate`): TimingLog sets
/// `duration_logger_active` so the input thread skips its 5s `input gate:` line.
pub fn maybe_spawn_from_env(metrics: Arc<HostMetrics>) {
    match std::env::var("ALCHEMY_METRICS_ADDR") {
        Ok(raw) if !raw.is_empty() => match parse_metrics_addr(&raw) {
            Ok(addr) => {
                let _ = enable_observability(metrics, Some(addr));
            }
            Err(err) => {
                log::error!("host metrics disabled: {err}");
                let _ = enable_observability(metrics, None);
            }
        },
        _ => {
            log::info!("host metrics off (set ALCHEMY_METRICS_ADDR=127.0.0.1:9101 to enable)");
            let _ = enable_observability(metrics, None);
        }
    }
}
