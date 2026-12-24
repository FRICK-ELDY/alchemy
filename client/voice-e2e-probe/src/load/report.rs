//! Structured JSON/CSV reporting for voice load measurement (s-1114; performance-measurement-plan §2).
//!
//! Guarantees:
//! - Emits only aggregate counters, latency percentiles (nearest-rank ceiling per §1.2), and
//!   non-sensitive environment metadata (`build_profile`, `os`, `arch`, `cpu_count`).
//! - Never includes user IDs (`sub`), room IDs, `wire_cap`, JWTs, passwords, room keys, or PEMs.
//!
//! Non-guarantees: cross-host clock synchronization or mouth-to-ear hardware latency.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

/// §6.2 mouth-to-ear p95 target threshold (ms); tracked as an exceedance counter.
pub(super) const LATENCY_TARGET_MS: u32 = 200;

/// Sanitize a free-form label (`run_id` / `condition`) so JSON/CSV output stays clean and
/// injection-free.
pub(super) fn sanitize_label(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

/// Nearest-rank percentile (`ceil(p * n)`th element, 1-indexed) matching
/// `performance-measurement-plan.md` §1.2.
pub(super) fn percentile_nearest_rank(sorted: &[u32], p: f64) -> u32 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((sorted.len() as f64) * p).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

/// Compile-time build profile label (`"debug"` vs `"release"`).
pub(super) const fn build_profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

/// Available logical CPU count (0 if undetermined).
pub(super) fn cpu_count() -> usize {
    std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(0)
}

/// Structured single-run measurement record (no user/room/secret fields by construction).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct LoadReport {
    pub(super) run_id: String,
    pub(super) condition: String,
    pub(super) build_profile: &'static str,
    pub(super) os: &'static str,
    pub(super) arch: &'static str,
    pub(super) cpu_count: usize,
    pub(super) participants: usize,
    pub(super) speakers: usize,
    pub(super) warmup_secs: u64,
    pub(super) measure_secs: f64,
    pub(super) fault_seed: u64,
    pub(super) injected_loss_pct: f64,
    pub(super) injected_jitter_ms: u32,
    pub(super) frame_hz: u32,
    pub(super) frame_bytes: usize,
    pub(super) sent_frames: u64,
    /// Envelopes dropped at the TX sink boundary by synthetic loss injection (includes both
    /// `AudioFrame` and periodic ~1 s `AudioCheckpoint` envelopes passing through `AudioSink::put`).
    pub(super) injected_tx_drops: u64,
    pub(super) expected_rx_frames: u64,
    pub(super) received_frames: u64,
    pub(super) played: u64,
    pub(super) jitter_drops: u64,
    pub(super) undelivered_frames: u64,
    pub(super) samples: usize,
    pub(super) p50_ms: u32,
    pub(super) p95_ms: u32,
    pub(super) p99_ms: u32,
    pub(super) max_ms: u32,
    pub(super) over_200ms_count: usize,
    pub(super) bytes_opened_sum: u64,
    pub(super) recv_kib_s_per_rx: f64,
    pub(super) verify_ns_sum: u64,
    pub(super) verify_cpu_pct_per_rx: f64,
    pub(super) verify_count_sum: u64,
    pub(super) frame_tx_count: u64,
    pub(super) frame_rx_count: u64,
    pub(super) status: &'static str,
}

impl LoadReport {
    pub(super) fn to_json_line(&self) -> Result<String> {
        serde_json::to_string(self).context("serialize LoadReport JSON")
    }

    pub(super) const fn csv_header() -> &'static str {
        "run_id,scenario,variant,repeat,metric,unit,n,missing,p50,p95,p99,max,over_200ms_count,\
         sent_frames,injected_tx_drops,expected_rx_frames,received_frames,played,jitter_drops,\
         build_profile,os,arch,cpu_count,participants,speakers,loss_pct,jitter_ms,frame_hz,\
         frame_tx_count,frame_rx_count,seed,status"
    }

    pub(super) fn to_csv_row(&self) -> String {
        let variant = format!(
            "{}-loss{:.1}-jit{}ms-frame{}hz",
            self.build_profile, self.injected_loss_pct, self.injected_jitter_ms, self.frame_hz
        );
        format!(
            "{},voice-load-{},{},1,send_to_mixer_latency,ms,{},{},{},{},{},{},{},\
             {},{},{},{},{},{},\
             {},{},{},{},{},{},{:.2},{},{},{},{},{},{}",
            self.run_id,
            self.condition,
            variant,
            self.samples,
            self.undelivered_frames,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.max_ms,
            self.over_200ms_count,
            self.sent_frames,
            self.injected_tx_drops,
            self.expected_rx_frames,
            self.received_frames,
            self.played,
            self.jitter_drops,
            self.build_profile,
            self.os,
            self.arch,
            self.cpu_count,
            self.participants,
            self.speakers,
            self.injected_loss_pct,
            self.injected_jitter_ms,
            self.frame_hz,
            self.frame_tx_count,
            self.frame_rx_count,
            self.fault_seed,
            self.status,
        )
    }

    pub(super) fn write_json_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create dir for {}", path.display()))?;
            }
        }
        let body = serde_json::to_string_pretty(self).context("serialize pretty JSON")?;
        fs::write(path, format!("{body}\n"))
            .with_context(|| format!("write JSON report to {}", path.display()))
    }

    pub(super) fn append_csv_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create dir for {}", path.display()))?;
            }
        }
        let needs_header = match fs::metadata(path) {
            Ok(m) => m.len() == 0,
            Err(_) => true,
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("open CSV report {}", path.display()))?;
        if needs_header {
            writeln!(file, "{}", Self::csv_header())
                .with_context(|| format!("write CSV header to {}", path.display()))?;
        }
        writeln!(file, "{}", self.to_csv_row())
            .with_context(|| format!("write CSV row to {}", path.display()))
    }

    pub(super) fn print_summary(&self) {
        let verify_ms = self.verify_ns_sum as f64 / 1_000_000.0;
        println!(
            "voice-load[{} profile={}]: samples={} p50_ms={} p95_ms={} p99_ms={} max_ms={} \
             over_200ms={} sent={} tx_inj_drops={} expected_rx={} received={} played={} \
             jitter_drops={} undelivered={} recv_KiB_s_per_rx={:.1} \
             verify_ms_sum={verify_ms:.1} verify_cpu_pct_per_rx≈{:.1} \
             frame_hz={} frame_tx={} frame_rx={} measure_s={:.1}",
            self.condition,
            self.build_profile,
            self.samples,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.max_ms,
            self.over_200ms_count,
            self.sent_frames,
            self.injected_tx_drops,
            self.expected_rx_frames,
            self.received_frames,
            self.played,
            self.jitter_drops,
            self.undelivered_frames,
            self.recv_kib_s_per_rx,
            self.verify_cpu_pct_per_rx,
            self.frame_hz,
            self.frame_tx_count,
            self.frame_rx_count,
            self.measure_secs,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> LoadReport {
        LoadReport {
            run_id: sanitize_label("run-20261225-01", "run"),
            condition: sanitize_label("synthetic", "baseline"),
            build_profile: build_profile(),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            cpu_count: 8,
            participants: 30,
            speakers: 5,
            warmup_secs: 3,
            measure_secs: 20.0,
            fault_seed: 1114,
            injected_loss_pct: 2.0,
            injected_jitter_ms: 20,
            frame_hz: 30,
            frame_bytes: 4096,
            sent_frames: 5000,
            injected_tx_drops: 100,
            expected_rx_frames: 5000 * 29,
            received_frames: 141_500,
            played: 140_000,
            jitter_drops: 1_500,
            undelivered_frames: 3_500,
            samples: 140_000,
            p50_ms: 18,
            p95_ms: 42,
            p99_ms: 68,
            max_ms: 245,
            over_200ms_count: 3,
            bytes_opened_sum: 9_000_000,
            recv_kib_s_per_rx: 14.648,
            verify_ns_sum: 120_000_000,
            verify_cpu_pct_per_rx: 0.02,
            verify_count_sum: 141_500,
            frame_tx_count: 600,
            frame_rx_count: 18_000,
            status: "ok",
        }
    }

    #[test]
    fn nearest_rank_percentiles_match_plan_definition() {
        let sorted: Vec<u32> = (1..=100).collect();
        assert_eq!(percentile_nearest_rank(&sorted, 0.50), 50);
        assert_eq!(percentile_nearest_rank(&sorted, 0.95), 95);
        assert_eq!(percentile_nearest_rank(&sorted, 0.99), 99);
        assert_eq!(percentile_nearest_rank(&[], 0.95), 0);
        assert_eq!(percentile_nearest_rank(&[7], 0.95), 7);
    }

    #[test]
    fn csv_header_and_row_have_equal_column_counts() {
        let report = sample_report();
        let header_cols = LoadReport::csv_header().split(',').count();
        let row_cols = report.to_csv_row().split(',').count();
        assert_eq!(header_cols, row_cols);
    }

    #[test]
    fn structured_output_contains_no_secrets_or_identifiers() -> Result<()> {
        let report = sample_report();
        let json = report.to_json_line()?;
        let csv = format!("{}\n{}", LoadReport::csv_header(), report.to_csv_row());

        for forbidden in [
            "room_id",
            "wire_cap",
            "access_token",
            "room_key",
            "Bearer",
            "BEGIN PRIVATE KEY",
            "BEGIN CERTIFICATE",
            "Password1",
            "eyJ",
            "voice01",
            "wanload",
        ] {
            assert!(
                !json.contains(forbidden),
                "JSON report must not contain {forbidden:?}"
            );
            assert!(
                !csv.contains(forbidden),
                "CSV report must not contain {forbidden:?}"
            );
        }
        // Parse JSON back to verify valid structure and required §2 keys.
        let parsed: serde_json::Value = serde_json::from_str(&json)?;
        assert_eq!(parsed["sent_frames"], 5000);
        assert_eq!(parsed["received_frames"], 141_500);
        assert_eq!(parsed["played"], 140_000);
        assert_eq!(parsed["jitter_drops"], 1_500);
        assert_eq!(parsed["undelivered_frames"], 3_500);
        assert_eq!(parsed["p99_ms"], 68);
        assert_eq!(parsed["max_ms"], 245);
        Ok(())
    }

    #[test]
    fn sanitize_label_strips_separators_and_quotes() {
        assert_eq!(sanitize_label("run,1\"bad\n", "fallback"), "run1bad");
        assert_eq!(sanitize_label("///", "fallback"), "fallback");
    }
}
