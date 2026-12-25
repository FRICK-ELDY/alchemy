//! Minimal localhost Prometheus text metrics (x007a / x0088 / P2-12 / P1-5).
//!
//! Guarantees: optional `RELAY_AGENT_METRICS_ADDR` or `RELAY_AGENT_METRICS=1`
//! (default `127.0.0.1:9106`) serves `GET /metrics` on loopback only.
//! Throttle axis labels are only `sub`|`ip` (x0088).
//! Non-guarantees: OTLP; public scrape; `jti`/`sub`/`room_id` as label values.

use std::fmt;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

use crate::throughput::ThroughputAxis;

const DEFAULT_ADDR: &str = "127.0.0.1:9106";

type ActiveProvider = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Process-wide allocate counters and gauges.
#[derive(Default)]
pub struct RelayMetrics {
    allocate_total: AtomicU64,
    allocate_errors_total: AtomicU64,
    allocate_throttled_sub: AtomicU64,
    allocate_throttled_ip: AtomicU64,
    wt_allocate_total: AtomicU64,
    wt_allocate_errors_total: AtomicU64,
    active_allocations: AtomicU64,
    rejected_capacity_total: AtomicU64,
    active_provider: RwLock<Option<ActiveProvider>>,
}

impl fmt::Debug for RelayMetrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayMetrics")
            .field(
                "allocate_total",
                &self.allocate_total.load(Ordering::Relaxed),
            )
            .field(
                "allocate_errors_total",
                &self.allocate_errors_total.load(Ordering::Relaxed),
            )
            .field(
                "active_allocations",
                &self.active_allocations.load(Ordering::Relaxed),
            )
            .field(
                "rejected_capacity_total",
                &self.rejected_capacity_total.load(Ordering::Relaxed),
            )
            .finish()
    }
}

impl RelayMetrics {
    pub fn inc_allocate_ok(&self) {
        self.allocate_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_allocate_err(&self) {
        self.allocate_errors_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_wt_allocate_ok(&self) {
        self.wt_allocate_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_wt_allocate_err(&self) {
        self.wt_allocate_errors_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_active_allocations(&self, count: u64) {
        self.active_allocations.store(count, Ordering::Relaxed);
    }

    /// Register a live provider evaluated on every `/metrics` scrape so expired leases are
    /// purged and concurrent updates never race on a stale gauge value.
    pub fn set_active_provider(&self, provider: ActiveProvider) {
        if let Ok(mut slot) = self.active_provider.write() {
            *slot = Some(provider);
        }
    }

    fn current_active_allocations(&self) -> u64 {
        if let Ok(slot) = self.active_provider.read() {
            if let Some(ref provider) = *slot {
                let live = provider();
                self.active_allocations.store(live, Ordering::Relaxed);
                return live;
            }
        }
        self.active_allocations.load(Ordering::Relaxed)
    }

    pub fn inc_rejected_capacity(&self) {
        self.rejected_capacity_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_allocate_throttled(&self, axis: ThroughputAxis) {
        match axis {
            ThroughputAxis::Sub => {
                self.allocate_throttled_sub.fetch_add(1, Ordering::Relaxed);
            }
            ThroughputAxis::Ip => {
                self.allocate_throttled_ip.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn render_prometheus(&self) -> String {
        let mut out = String::with_capacity(768);
        out.push_str("# HELP alchemy_relay_allocate_total Allocate successes\n");
        out.push_str("# TYPE alchemy_relay_allocate_total counter\n");
        out.push_str(&format!(
            "alchemy_relay_allocate_total {}\n",
            self.allocate_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_relay_allocate_errors_total Allocate semantic failures (excludes transport size 413; includes throttled)\n",
        );
        out.push_str("# TYPE alchemy_relay_allocate_errors_total counter\n");
        out.push_str(&format!(
            "alchemy_relay_allocate_errors_total {}\n",
            self.allocate_errors_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_relay_allocate_throttled_total Allocate rejected by subject/IP throughput (x0088; also counted in errors_total)\n",
        );
        out.push_str("# TYPE alchemy_relay_allocate_throttled_total counter\n");
        out.push_str(&format!(
            "alchemy_relay_allocate_throttled_total{{axis=\"sub\"}} {}\n",
            self.allocate_throttled_sub.load(Ordering::Relaxed)
        ));
        out.push_str(&format!(
            "alchemy_relay_allocate_throttled_total{{axis=\"ip\"}} {}\n",
            self.allocate_throttled_ip.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_relay_wt_allocate_total WT ticket allocate successes (x0157; ticket_jti only in logs)\n",
        );
        out.push_str("# TYPE alchemy_relay_wt_allocate_total counter\n");
        out.push_str(&format!(
            "alchemy_relay_wt_allocate_total {}\n",
            self.wt_allocate_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_relay_wt_allocate_errors_total WT ticket allocate semantic failures (x0157)\n",
        );
        out.push_str("# TYPE alchemy_relay_wt_allocate_errors_total counter\n");
        out.push_str(&format!(
            "alchemy_relay_wt_allocate_errors_total {}\n",
            self.wt_allocate_errors_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_relay_active_allocations Current active allocations held on this relay-agent (s-1118)\n",
        );
        out.push_str("# TYPE alchemy_relay_active_allocations gauge\n");
        out.push_str(&format!(
            "alchemy_relay_active_allocations {}\n",
            self.current_active_allocations()
        ));
        out.push_str(
            "# HELP alchemy_relay_rejected_capacity_total Allocations rejected due to site hard capacity limit (s-1118; also counted in allocate_errors_total / wt_allocate_errors_total)\n",
        );
        out.push_str("# TYPE alchemy_relay_rejected_capacity_total counter\n");
        out.push_str(&format!(
            "alchemy_relay_rejected_capacity_total {}\n",
            self.rejected_capacity_total.load(Ordering::Relaxed)
        ));
        out
    }
}

/// Parse metrics bind addr; reject non-loopback.
pub fn parse_metrics_addr(raw: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = raw
        .parse()
        .map_err(|e| format!("invalid RELAY_AGENT_METRICS_ADDR={raw:?}: {e}"))?;
    if !is_loopback_ip(addr.ip()) {
        return Err(format!(
            "RELAY_AGENT_METRICS_ADDR must be loopback (got {})",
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

fn is_get_metrics_request(head: &str) -> bool {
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

fn serve_one(stream: &mut TcpStream, metrics: &RelayMetrics) {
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

pub fn spawn_metrics_server(addr: SocketAddr, metrics: Arc<RelayMetrics>) {
    thread::Builder::new()
        .name("relay-metrics".into())
        .spawn(move || {
            let listener = match TcpListener::bind(addr) {
                Ok(l) => l,
                Err(err) => {
                    log::error!("relay metrics bind {addr} failed: {err}");
                    return;
                }
            };
            log::info!("relay metrics listening on http://{addr}/metrics (x007a)");
            for stream in listener.incoming() {
                match stream {
                    Ok(mut stream) => serve_one(&mut stream, &metrics),
                    Err(err) => log::warn!("relay metrics accept: {err}"),
                }
            }
        })
        .expect("spawn relay-metrics");
}

/// Start metrics if `RELAY_AGENT_METRICS_ADDR` or `RELAY_AGENT_METRICS=1`.
pub fn maybe_spawn_from_env(metrics: Arc<RelayMetrics>) {
    let raw = match std::env::var("RELAY_AGENT_METRICS_ADDR") {
        Ok(v) if !v.is_empty() => Some(v),
        _ => match std::env::var("RELAY_AGENT_METRICS") {
            Ok(v) if v == "1" || v.eq_ignore_ascii_case("true") => Some(DEFAULT_ADDR.to_string()),
            _ => None,
        },
    };
    match raw {
        Some(addr_raw) => match parse_metrics_addr(&addr_raw) {
            Ok(addr) => spawn_metrics_server(addr, metrics),
            Err(err) => log::error!("relay metrics disabled: {err}"),
        },
        None => log::info!(
            "relay metrics off (set RELAY_AGENT_METRICS_ADDR=127.0.0.1:9106 or RELAY_AGENT_METRICS=1)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rejects_non_loopback() {
        assert!(parse_metrics_addr("0.0.0.0:9106").is_err());
        assert!(parse_metrics_addr("192.168.1.1:9106").is_err());
        assert!(parse_metrics_addr("127.0.0.1:9106").is_ok());
        assert!(parse_metrics_addr("[::1]:9106").is_ok());
    }

    #[test]
    fn render_contains_required_names() {
        let m = RelayMetrics::default();
        m.inc_allocate_ok();
        m.inc_allocate_err();
        m.inc_allocate_throttled(ThroughputAxis::Sub);
        m.inc_allocate_throttled(ThroughputAxis::Ip);
        m.inc_wt_allocate_ok();
        m.inc_wt_allocate_err();
        m.set_active_allocations(42);
        m.inc_rejected_capacity();
        let text = m.render_prometheus();
        assert!(text.contains("alchemy_relay_allocate_total 1"));
        assert!(text.contains("alchemy_relay_allocate_errors_total 1"));
        assert!(text.contains("alchemy_relay_allocate_throttled_total{axis=\"sub\"} 1"));
        assert!(text.contains("alchemy_relay_allocate_throttled_total{axis=\"ip\"} 1"));
        assert!(text.contains("alchemy_relay_wt_allocate_total 1"));
        assert!(text.contains("alchemy_relay_wt_allocate_errors_total 1"));
        assert!(text.contains("alchemy_relay_active_allocations 42"));
        assert!(text.contains("alchemy_relay_rejected_capacity_total 1"));
    }

    #[test]
    fn get_metrics_path_only() {
        assert!(is_get_metrics_request("GET /metrics HTTP/1.1\r\n"));
        assert!(is_get_metrics_request("GET /metrics?x=1 HTTP/1.1\r\n"));
        assert!(!is_get_metrics_request("GET /health HTTP/1.1\r\n"));
        assert!(!is_get_metrics_request("POST /metrics HTTP/1.1\r\n"));
    }
}
