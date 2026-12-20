use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::server::is_get_metrics_request;
use super::*;

#[test]
fn parse_rejects_non_loopback() {
    assert!(parse_metrics_addr("0.0.0.0:9101").is_err());
    assert!(parse_metrics_addr("192.168.1.1:9101").is_err());
    assert!(parse_metrics_addr("127.0.0.1:9101").is_ok());
    assert!(parse_metrics_addr("[::1]:9101").is_ok());
}

#[test]
fn late_total_uses_threshold() {
    let m = HostMetrics::default();
    m.set_tick_lateness_ms(TICK_LATE_THRESHOLD_MS);
    assert_eq!(m.tick_late_total(), 0);
    m.set_tick_lateness_ms(TICK_LATE_THRESHOLD_MS + 1);
    assert_eq!(m.tick_late_total(), 1);
}

#[test]
fn render_contains_required_names() {
    let m = HostMetrics::default();
    m.set_tick_lateness_ms(TICK_LATE_THRESHOLD_MS + 2);
    m.set_jwks_fetched_at(Instant::now() - Duration::from_secs(12));
    m.inc_jwks_hard_stale();
    m.observe_tick_duration_us(1_500);
    m.observe_tick_duration_us(40_000);
    m.observe_sheet_arena_sync(80, 3);
    m.observe_sheet_arena_sync(120, 5);
    m.observe_input_duration_us(80);
    let text = m.render_prometheus();
    assert!(text.contains(&format!(
        "alchemy_host_tick_lateness_ms {}",
        TICK_LATE_THRESHOLD_MS + 2
    )));
    assert!(text.contains(&format!(
        "# HELP alchemy_host_tick_late_total Physics ticks late by more than {TICK_LATE_THRESHOLD_MS}ms"
    )));
    assert!(text.contains("alchemy_host_tick_late_total 1"));
    // 1500 → le=2000 bucket; 40000 → +Inf only. Cumulative at le=2000 is 1.
    assert!(text.contains("alchemy_host_tick_duration_us_bucket{le=\"2000\"} 1\n"));
    assert!(text.contains("alchemy_host_tick_duration_us_bucket{le=\"+Inf\"} 2\n"));
    assert!(text.contains("alchemy_host_tick_duration_us_sum 41500\n"));
    assert!(text.contains("alchemy_host_tick_duration_us_count 2\n"));
    assert_eq!(m.tick_duration.bucket_count(3), 1); // le=2000 index
    assert_eq!(
        m.tick_duration
            .bucket_count(TICK_DURATION_BUCKET_LE_US.len()),
        1
    );
    assert_eq!(m.tick_duration.sum_us(), 41_500);
    assert_eq!(m.tick_duration.count(), 2);
    let p = m.tick_window_percentiles().expect("tick window");
    assert_eq!(p.count, 2);
    assert_eq!(p.p50, 1_500);
    assert_eq!(p.p99, 40_000);
    assert_eq!(p.max, 40_000);
    assert!(text.contains(&format!(
        "alchemy_host_tick_duration_window_p50_us {}\n",
        p.p50
    )));
    assert!(text.contains(&format!(
        "alchemy_host_tick_duration_window_p99_us {}\n",
        p.p99
    )));
    assert!(text.contains("alchemy_host_sheet_arena_sync_duration_us_bucket{le=\"100\"} 1\n"));
    assert!(text.contains("alchemy_host_sheet_arena_sync_duration_us_bucket{le=\"+Inf\"} 2\n"));
    assert!(text.contains("alchemy_host_sheet_arena_sync_duration_us_sum 200\n"));
    assert!(text.contains("alchemy_host_sheet_arena_sync_rows_total 8\n"));
    assert_eq!(m.sheet_arena_sync_rows_total(), 8);
    let sync_p = m
        .sheet_arena_sync_window_percentiles()
        .expect("sheet arena sync window");
    assert_eq!(sync_p.count, 2);
    assert_eq!(sync_p.p50, 80);
    assert_eq!(sync_p.max, 120);
    assert!(text.contains("alchemy_host_input_duration_us_bucket{le=\"100\"} 1\n"));
    assert!(text.contains("alchemy_host_input_duration_us_sum 80\n"));
    assert!(text.contains("alchemy_host_input_duration_us_count 1\n"));
    assert!(text.contains("alchemy_jwks_cache_age_secs{service=\"host\"}"));
    assert!(m.jwks_cache_age_secs() >= 12);
    assert!(text.contains("alchemy_jwks_hard_stale_total{service=\"host\"} 1"));
}

#[test]
fn duration_window_percentiles() {
    let mut w = DurationWindow::new(8);
    assert!(w.percentiles().is_none());
    for us in [10, 20, 30, 40, 50, 60, 70, 80, 90] {
        w.push(us);
    }
    // capacity 8 → last eight samples 20..=90
    let p = w.percentiles().expect("samples");
    assert_eq!(p.count, 8);
    assert_eq!(p.max, 90);
    assert_eq!(p.p50, 50);
    assert_eq!(p.p99, 90);
}

#[test]
fn tick_window_percentiles_after_observe() {
    let m = HostMetrics::default();
    for us in [100_u64, 200, 300] {
        m.observe_tick_duration_us(us);
    }
    let p = m.tick_window_percentiles().expect("samples");
    assert_eq!(p.count, 3);
    assert_eq!(p.p50, 200);
    assert_eq!(p.max, 300);
}

#[test]
fn input_window_help_mentions_early_drops() {
    let m = HostMetrics::default();
    let text = m.render_prometheus();
    assert!(text.contains(
        "# HELP alchemy_host_input_duration_window_p99_us Rolling-window p99 of zenoh-input sample duration (including early drops) (µs)\n"
    ));
}

#[test]
fn get_metrics_path_only() {
    assert!(is_get_metrics_request("GET /metrics HTTP/1.1\r\n"));
    assert!(is_get_metrics_request("GET /metrics?x=1 HTTP/1.1\r\n"));
    assert!(!is_get_metrics_request("GET /health HTTP/1.1\r\n"));
    assert!(!is_get_metrics_request("POST /metrics HTTP/1.1\r\n"));
}

#[test]
fn metrics_bind_failure_maps_to_timing_log_mode() {
    let held = TcpListener::bind("127.0.0.1:0").expect("hold port");
    let addr = held.local_addr().expect("local_addr");
    let m = Arc::new(HostMetrics::default());
    let started = spawn_metrics_server(addr, m);
    let err = started.as_ref().expect_err("bind must fail");
    assert!(err.contains("bind"), "expected bind error, got {err:?}");
    // Mode mapping only — do not call `enable_observability` (would spawn a forever logger).
    assert_eq!(
        ObservabilityMode::from_metrics_server_result(&started),
        ObservabilityMode::TimingLog
    );
    assert_eq!(
        ObservabilityMode::from_metrics_server_result(&Ok(())),
        ObservabilityMode::Scrape
    );
}

#[test]
fn input_gate_snapshot_delta_and_totals() {
    let m = HostMetrics::default();
    m.note_input_accepted();
    m.note_input_dropped_aead();
    m.note_input_dropped_aead();
    let snap = m.input_gate_snapshot();
    assert_eq!(snap.accepted, 1);
    assert_eq!(snap.dropped_aead, 2);
    let delta = snap.saturating_delta(InputGateSnapshot {
        accepted: 0,
        dropped_aead: 1,
        ..InputGateSnapshot::default()
    });
    assert_eq!(delta.accepted, 1);
    assert_eq!(delta.dropped_aead, 1);
    let text = m.render_prometheus();
    assert!(text.contains("alchemy_host_input_accepted_total 1\n"));
    assert!(text.contains("alchemy_host_input_dropped_aead_total 2\n"));
}
