//! Minimal localhost Prometheus text metrics (x0049 / P3-4; tick/input duration #321;
//! Sheet→Arena sync x0116; overlay despawn resync abandon / reconcile P2-4).
//!
//! Guarantees: optional `ALCHEMY_METRICS_ADDR` (loopback only) serves `GET /metrics`;
//! tick lateness + JWKS gauges/counters; fixed-bucket tick / zenoh-input duration
//! histograms and rolling-window p50/p99 gauges; Sheet→Arena sync duration histogram +
//! rows counter (separate from full-tick #321); zenoh-input gate counters
//! (`alchemy_host_input_{accepted,leaves,dropped_*}_total`) with fixed low-cardinality
//! names; overlay-despawn resync abandon / reconcile counters + outstanding gauge
//! ([`OverlayResyncTracker`]). When scrape is off (or bind/parse fails), a side thread emits
//! `tick_timing` / self-contained `input_timing` info logs (gate deltas + duration
//! percentiles; `tick_timing` includes sheet→arena sync window when samples exist).
//! Non-guarantees: OTLP; public scrape; PromQL histogram_quantile accuracy beyond
//! fixed buckets; `sub`/`room_id` labels; window samples skipped under scrape contention
//! (`try_lock`). When scrape is enabled (bind ok), no `tick_timing` / `input_timing`
//! info logs — p50/p99 and gate counters come from `/metrics` only.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Ticks late by more than this many ms count toward `alchemy_host_tick_late_total`.
/// 60Hz period ≈16.7ms; 5ms ignores sleep-wake jitter while flagging real schedule slip.
pub const TICK_LATE_THRESHOLD_MS: u64 = 5;

/// Per-host tracker for overlay-despawn resync abandon → later-install reconcile (P2-4).
///
/// Guarantees: abandon records `(entity_id, shared_revision_at_abandon)` and increments a
/// process counter; reconcile runs only after the shared view moves past that revision, then
/// removes the entry and increments another; outstanding gauge is this host's map size.
/// HostLoop and the HTTP resync worker share one [`Arc`].
/// Non-guarantees: per-entity labels; persistence across host restart.
#[derive(Debug, Default)]
pub struct OverlayResyncTracker {
    abandoned_total: AtomicU64,
    reconciled_total: AtomicU64,
    /// entity_id → shared `revision` observed at abandon (reconcile waits for a newer rev).
    outstanding: Mutex<HashMap<u32, u64>>,
}

impl OverlayResyncTracker {
    pub fn new_shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Record a bounded-resync abandon. Idempotent for the same id (counter bumps once;
    /// keeps the earliest shared revision so a later re-abandon cannot hide progress).
    pub fn note_abandon(&self, entity_id: u32, shared_revision: u64) {
        let inserted = self
            .outstanding
            .lock()
            .map(|mut g| match g.entry(entity_id) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(shared_revision);
                    true
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    let prev = *o.get();
                    if shared_revision < prev {
                        o.insert(shared_revision);
                    }
                    false
                }
            })
            .unwrap_or(false);
        if inserted {
            self.abandoned_total.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Clear one abandoned id after a later install / shared-view settle. Returns whether
    /// it was outstanding.
    pub fn note_reconcile(&self, entity_id: u32) -> bool {
        let removed = self
            .outstanding
            .lock()
            .map(|mut g| g.remove(&entity_id).is_some())
            .unwrap_or(false);
        if removed {
            self.reconciled_total.fetch_add(1, Ordering::Relaxed);
        }
        removed
    }

    /// Snapshot of `(entity_id, shared_revision_at_abandon)` still waiting.
    pub fn outstanding_entries(&self) -> Vec<(u32, u64)> {
        self.outstanding
            .lock()
            .map(|g| g.iter().map(|(&id, &rev)| (id, rev)).collect())
            .unwrap_or_default()
    }

    /// Snapshot of ids still waiting for a later install to converge.
    pub fn outstanding_ids(&self) -> Vec<u32> {
        self.outstanding_entries()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    pub fn outstanding_len(&self) -> u64 {
        self.outstanding.lock().map(|g| g.len() as u64).unwrap_or(0)
    }

    pub fn abandoned_total(&self) -> u64 {
        self.abandoned_total.load(Ordering::Relaxed)
    }

    pub fn reconciled_total(&self) -> u64 {
        self.reconciled_total.load(Ordering::Relaxed)
    }
}

/// Inclusive upper bounds (µs) for physics-tick duration buckets; last slot is +Inf.
pub const TICK_DURATION_BUCKET_LE_US: &[u64] = &[
    250, 500, 1_000, 2_000, 4_000, 8_000, 12_000, 16_000, 20_000, 33_000,
];

/// Inclusive upper bounds (µs) for zenoh-input per-sample duration; last slot is +Inf.
pub const INPUT_DURATION_BUCKET_LE_US: &[u64] =
    &[50, 100, 250, 500, 1_000, 2_000, 5_000, 10_000, 20_000];

/// Inclusive upper bounds (µs) for Sheet→Arena sync; finer than full-tick buckets (x0116).
pub const SHEET_ARENA_SYNC_DURATION_BUCKET_LE_US: &[u64] =
    &[10, 25, 50, 100, 250, 500, 1_000, 2_000, 4_000, 8_000];

/// Tick rolling window: 256 samples ≈ 4.3s wall at 60Hz (when every observe lands).
const TICK_WINDOW_CAP: usize = 256;

/// Sheet→Arena sync rolling window (samples only when sync ran; same depth as tick).
const SHEET_ARENA_SYNC_WINDOW_CAP: usize = 256;

/// Input rolling window: same depth in *samples*, not wall time — at high input rates
/// this may cover only hundreds of ms; do not read it as a multi-second window.
const INPUT_WINDOW_CAP: usize = 256;

/// Exact percentiles over a fixed ring of duration samples (µs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DurationPercentiles {
    pub count: usize,
    pub p50: u64,
    pub p99: u64,
    pub max: u64,
}

/// Fixed-capacity ring used for windowed p50/p99 without heap growth on the hot path.
#[derive(Debug)]
pub struct DurationWindow {
    buf: Vec<u64>,
    next: usize,
    len: usize,
}

impl DurationWindow {
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            buf: vec![0; cap],
            next: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, us: u64) {
        let i = self.next;
        self.buf[i] = us;
        self.next = (i + 1) % self.buf.len();
        if self.len < self.buf.len() {
            self.len += 1;
        }
    }

    /// Copy current samples (order undefined). Caller sorts outside the lock.
    pub fn snapshot_samples(&self) -> Vec<u64> {
        if self.len == 0 {
            Vec::new()
        } else {
            // When full, every slot is a live sample (ring order irrelevant for percentiles).
            self.buf[..self.len].to_vec()
        }
    }

    pub fn percentiles(&self) -> Option<DurationPercentiles> {
        let mut samples = self.snapshot_samples();
        percentiles_from_unsorted(&mut samples)
    }
}

fn percentiles_from_unsorted(samples: &mut [u64]) -> Option<DurationPercentiles> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    Some(DurationPercentiles {
        count: samples.len(),
        p50: percentile_nearest_rank(samples, 50),
        p99: percentile_nearest_rank(samples, 99),
        max: *samples.last().expect("len > 0"),
    })
}

/// Nearest-rank percentile on a non-empty ascending slice (`p` in 1..=100).
fn percentile_nearest_rank(sorted: &[u64], p: u8) -> u64 {
    debug_assert!(!sorted.is_empty());
    let p = p.clamp(1, 100) as usize;
    let n = sorted.len();
    let rank = (p * n).div_ceil(100).saturating_sub(1).min(n - 1);
    sorted[rank]
}

/// Cumulative fixed-bucket histogram (µs). Bucket `i` covers `(prev_le, le_us[i]]`;
/// the final counter is `(last_finite_le, +Inf]`.
#[derive(Debug)]
struct UsHistogram {
    le_us: &'static [u64],
    buckets: Vec<AtomicU64>,
    sum_us: AtomicU64,
    count: AtomicU64,
}

impl UsHistogram {
    fn new(le_us: &'static [u64]) -> Self {
        Self {
            le_us,
            buckets: (0..=le_us.len()).map(|_| AtomicU64::new(0)).collect(),
            sum_us: AtomicU64::new(0),
            count: AtomicU64::new(0),
        }
    }

    fn observe(&self, us: u64) {
        let mut idx = self.le_us.len();
        for (i, &le) in self.le_us.iter().enumerate() {
            if us <= le {
                idx = i;
                break;
            }
        }
        self.buckets[idx].fetch_add(1, Ordering::Relaxed);
        self.sum_us.fetch_add(us, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn bucket_count(&self, idx: usize) -> u64 {
        self.buckets[idx].load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn sum_us(&self) -> u64 {
        self.sum_us.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    fn render(&self, name: &str, help: &str, out: &mut String) {
        out.push_str(&format!("# HELP {name} {help}\n"));
        out.push_str(&format!("# TYPE {name} histogram\n"));
        let mut cumulative = 0u64;
        for (i, &le) in self.le_us.iter().enumerate() {
            cumulative = cumulative.saturating_add(self.buckets[i].load(Ordering::Relaxed));
            out.push_str(&format!("{name}_bucket{{le=\"{le}\"}} {cumulative}\n"));
        }
        cumulative =
            cumulative.saturating_add(self.buckets[self.le_us.len()].load(Ordering::Relaxed));
        out.push_str(&format!("{name}_bucket{{le=\"+Inf\"}} {cumulative}\n"));
        out.push_str(&format!(
            "{name}_sum {}\n",
            self.sum_us.load(Ordering::Relaxed)
        ));
        out.push_str(&format!(
            "{name}_count {}\n",
            self.count.load(Ordering::Relaxed)
        ));
    }
}

/// Cumulative zenoh-input gate counters (pair with input duration for early-drop bias).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputGateSnapshot {
    pub accepted: u64,
    pub leaves: u64,
    pub dropped_auth: u64,
    pub dropped_finite: u64,
    pub dropped_limits: u64,
    pub dropped_aead: u64,
    pub dropped_rate: u64,
    pub dropped_full: u64,
}

impl InputGateSnapshot {
    pub fn saturating_delta(self, prev: Self) -> Self {
        Self {
            accepted: self.accepted.saturating_sub(prev.accepted),
            leaves: self.leaves.saturating_sub(prev.leaves),
            dropped_auth: self.dropped_auth.saturating_sub(prev.dropped_auth),
            dropped_finite: self.dropped_finite.saturating_sub(prev.dropped_finite),
            dropped_limits: self.dropped_limits.saturating_sub(prev.dropped_limits),
            dropped_aead: self.dropped_aead.saturating_sub(prev.dropped_aead),
            dropped_rate: self.dropped_rate.saturating_sub(prev.dropped_rate),
            dropped_full: self.dropped_full.saturating_sub(prev.dropped_full),
        }
    }
}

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

/// Process-wide host metrics (physics + JWKS + duration histograms).
#[derive(Debug)]
pub struct HostMetrics {
    tick_lateness_ms: AtomicU64,
    tick_late_total: AtomicU64,
    jwks_fetched_at: Mutex<Option<Instant>>,
    jwks_hard_stale_total: AtomicU64,
    tick_duration: UsHistogram,
    tick_window: Mutex<DurationWindow>,
    sheet_arena_sync_duration: UsHistogram,
    sheet_arena_sync_window: Mutex<DurationWindow>,
    sheet_arena_sync_rows_total: AtomicU64,
    input_duration: UsHistogram,
    input_window: Mutex<DurationWindow>,
    input_accepted: AtomicU64,
    input_leaves: AtomicU64,
    input_dropped_auth: AtomicU64,
    input_dropped_finite: AtomicU64,
    input_dropped_limits: AtomicU64,
    input_dropped_aead: AtomicU64,
    input_dropped_rate: AtomicU64,
    input_dropped_full: AtomicU64,
    /// True while the duration timing logger owns 5s input aggregates (`input_timing`).
    duration_logger_active: AtomicBool,
    /// Overlay despawn resync abandon / reconcile (shared with HostLoop; P2-4).
    overlay_resync: Arc<OverlayResyncTracker>,
}

impl Default for HostMetrics {
    fn default() -> Self {
        Self {
            tick_lateness_ms: AtomicU64::new(0),
            tick_late_total: AtomicU64::new(0),
            jwks_fetched_at: Mutex::new(None),
            jwks_hard_stale_total: AtomicU64::new(0),
            tick_duration: UsHistogram::new(TICK_DURATION_BUCKET_LE_US),
            tick_window: Mutex::new(DurationWindow::new(TICK_WINDOW_CAP)),
            sheet_arena_sync_duration: UsHistogram::new(SHEET_ARENA_SYNC_DURATION_BUCKET_LE_US),
            sheet_arena_sync_window: Mutex::new(DurationWindow::new(SHEET_ARENA_SYNC_WINDOW_CAP)),
            sheet_arena_sync_rows_total: AtomicU64::new(0),
            input_duration: UsHistogram::new(INPUT_DURATION_BUCKET_LE_US),
            input_window: Mutex::new(DurationWindow::new(INPUT_WINDOW_CAP)),
            input_accepted: AtomicU64::new(0),
            input_leaves: AtomicU64::new(0),
            input_dropped_auth: AtomicU64::new(0),
            input_dropped_finite: AtomicU64::new(0),
            input_dropped_limits: AtomicU64::new(0),
            input_dropped_aead: AtomicU64::new(0),
            input_dropped_rate: AtomicU64::new(0),
            input_dropped_full: AtomicU64::new(0),
            duration_logger_active: AtomicBool::new(false),
            overlay_resync: OverlayResyncTracker::new_shared(),
        }
    }
}

fn window_percentiles(window: &Mutex<DurationWindow>) -> Option<DurationPercentiles> {
    // Copy under lock; sort + percentile math outside so scrape/log never stalls observe.
    let mut samples = {
        let w = window.lock().ok()?;
        w.snapshot_samples()
    };
    percentiles_from_unsorted(&mut samples)
}

impl HostMetrics {
    /// Shared with HostLoop / overlay-despawn resync worker (P2-4).
    pub fn overlay_resync(&self) -> Arc<OverlayResyncTracker> {
        Arc::clone(&self.overlay_resync)
    }

    pub fn set_tick_lateness_ms(&self, ms: u64) {
        self.tick_lateness_ms.store(ms, Ordering::Relaxed);
        if ms > TICK_LATE_THRESHOLD_MS {
            self.tick_late_total.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Record one physics-tick wall time (µs).
    ///
    /// Histogram update is lock-free. The rolling window uses `try_lock` so a concurrent
    /// scrape/log copy never blocks the physics thread (that sample may be skipped).
    pub fn observe_tick_duration_us(&self, us: u64) {
        self.tick_duration.observe(us);
        if let Ok(mut w) = self.tick_window.try_lock() {
            w.push(us);
        }
    }

    /// Record one Sheet→Arena sync wall time (µs) and dirty rows copied (x0116).
    ///
    /// Call only when sync ran on the publish path (idle skip must not observe). Separate
    /// from [`Self::observe_tick_duration_us`]. Histogram + rows counter are lock-free;
    /// window uses `try_lock` (may skip).
    pub fn observe_sheet_arena_sync(&self, duration_us: u64, rows: u32) {
        self.sheet_arena_sync_duration.observe(duration_us);
        self.sheet_arena_sync_rows_total
            .fetch_add(u64::from(rows), Ordering::Relaxed);
        if let Ok(mut w) = self.sheet_arena_sync_window.try_lock() {
            w.push(duration_us);
        }
    }

    pub fn sheet_arena_sync_window_percentiles(&self) -> Option<DurationPercentiles> {
        window_percentiles(&self.sheet_arena_sync_window)
    }

    #[cfg(test)]
    pub fn sheet_arena_sync_rows_total(&self) -> u64 {
        self.sheet_arena_sync_rows_total.load(Ordering::Relaxed)
    }

    /// Record one zenoh-input sample wall time (µs), including early drops.
    ///
    /// Auth-flood early drops are short and bias window p99 downward; pair with accept /
    /// drop counters. Histogram is lock-free; window uses `try_lock` (may skip).
    pub fn observe_input_duration_us(&self, us: u64) {
        self.input_duration.observe(us);
        if let Ok(mut w) = self.input_window.try_lock() {
            w.push(us);
        }
    }

    pub fn tick_window_percentiles(&self) -> Option<DurationPercentiles> {
        window_percentiles(&self.tick_window)
    }

    pub fn input_window_percentiles(&self) -> Option<DurationPercentiles> {
        window_percentiles(&self.input_window)
    }

    pub fn note_input_accepted(&self) {
        self.input_accepted.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_leave(&self) {
        self.input_leaves.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_dropped_auth(&self) {
        self.input_dropped_auth.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_dropped_finite(&self) {
        self.input_dropped_finite.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_dropped_limits(&self) {
        self.input_dropped_limits.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_dropped_aead(&self) {
        self.input_dropped_aead.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_dropped_rate(&self) {
        self.input_dropped_rate.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_input_dropped_full(&self) {
        self.input_dropped_full.fetch_add(1, Ordering::Relaxed);
    }

    pub fn input_gate_snapshot(&self) -> InputGateSnapshot {
        InputGateSnapshot {
            accepted: self.input_accepted.load(Ordering::Relaxed),
            leaves: self.input_leaves.load(Ordering::Relaxed),
            dropped_auth: self.input_dropped_auth.load(Ordering::Relaxed),
            dropped_finite: self.input_dropped_finite.load(Ordering::Relaxed),
            dropped_limits: self.input_dropped_limits.load(Ordering::Relaxed),
            dropped_aead: self.input_dropped_aead.load(Ordering::Relaxed),
            dropped_rate: self.input_dropped_rate.load(Ordering::Relaxed),
            dropped_full: self.input_dropped_full.load(Ordering::Relaxed),
        }
    }

    /// When true, zenoh-input skips its 5s `input gate:` aggregate (`input_timing` owns it).
    pub fn duration_logger_active(&self) -> bool {
        self.duration_logger_active.load(Ordering::Relaxed)
    }

    fn set_duration_logger_active(&self, active: bool) {
        self.duration_logger_active.store(active, Ordering::Relaxed);
    }

    /// Last successful JWKS refresh instant (age computed live on scrape).
    pub fn set_jwks_fetched_at(&self, at: Instant) {
        if let Ok(mut slot) = self.jwks_fetched_at.lock() {
            *slot = Some(at);
        }
    }

    pub fn jwks_cache_age_secs(&self) -> u64 {
        self.jwks_fetched_at
            .lock()
            .ok()
            .and_then(|g| g.map(|t| t.elapsed().as_secs()))
            .unwrap_or(0)
    }

    pub fn inc_jwks_hard_stale(&self) {
        self.jwks_hard_stale_total.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub fn jwks_hard_stale_total(&self) -> u64 {
        self.jwks_hard_stale_total.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn tick_late_total(&self) -> u64 {
        self.tick_late_total.load(Ordering::Relaxed)
    }

    fn render_window_gauges(
        out: &mut String,
        prefix: &str,
        help_subject: &str,
        p: Option<DurationPercentiles>,
    ) {
        let (samples, p50, p99, max) = match p {
            Some(p) => (p.count as u64, p.p50, p.p99, p.max),
            None => (0, 0, 0, 0),
        };
        out.push_str(&format!(
            "# HELP {prefix}_window_samples Rolling samples for {help_subject} p50/p99\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_samples gauge\n"));
        out.push_str(&format!("{prefix}_window_samples {samples}\n"));
        out.push_str(&format!(
            "# HELP {prefix}_window_p50_us Rolling-window p50 of {help_subject} (µs)\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_p50_us gauge\n"));
        out.push_str(&format!("{prefix}_window_p50_us {p50}\n"));
        out.push_str(&format!(
            "# HELP {prefix}_window_p99_us Rolling-window p99 of {help_subject} (µs)\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_p99_us gauge\n"));
        out.push_str(&format!("{prefix}_window_p99_us {p99}\n"));
        out.push_str(&format!(
            "# HELP {prefix}_window_max_us Rolling-window max of {help_subject} (µs)\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_max_us gauge\n"));
        out.push_str(&format!("{prefix}_window_max_us {max}\n"));
    }

    pub fn render_prometheus(&self) -> String {
        let mut out = String::with_capacity(2048);
        out.push_str(
            "# HELP alchemy_host_tick_lateness_ms Physics tick lateness vs schedule (ms)\n",
        );
        out.push_str("# TYPE alchemy_host_tick_lateness_ms gauge\n");
        out.push_str(&format!(
            "alchemy_host_tick_lateness_ms {}\n",
            self.tick_lateness_ms.load(Ordering::Relaxed)
        ));
        out.push_str(&format!(
            "# HELP alchemy_host_tick_late_total Physics ticks late by more than {TICK_LATE_THRESHOLD_MS}ms\n"
        ));
        out.push_str("# TYPE alchemy_host_tick_late_total counter\n");
        out.push_str(&format!(
            "alchemy_host_tick_late_total {}\n",
            self.tick_late_total.load(Ordering::Relaxed)
        ));
        self.tick_duration.render(
            "alchemy_host_tick_duration_us",
            "Physics tick wall time (microseconds)",
            &mut out,
        );
        Self::render_window_gauges(
            &mut out,
            "alchemy_host_tick_duration",
            "physics tick duration",
            self.tick_window_percentiles(),
        );
        self.sheet_arena_sync_duration.render(
            "alchemy_host_sheet_arena_sync_duration_us",
            "Sheet→Arena sync wall time (microseconds); separate from full tick (x0116)",
            &mut out,
        );
        Self::render_window_gauges(
            &mut out,
            "alchemy_host_sheet_arena_sync_duration",
            "Sheet→Arena sync duration",
            self.sheet_arena_sync_window_percentiles(),
        );
        out.push_str(
            "# HELP alchemy_host_sheet_arena_sync_rows_total Dirty rows copied Sheet→Arena (x0116)\n",
        );
        out.push_str("# TYPE alchemy_host_sheet_arena_sync_rows_total counter\n");
        out.push_str(&format!(
            "alchemy_host_sheet_arena_sync_rows_total {}\n",
            self.sheet_arena_sync_rows_total.load(Ordering::Relaxed)
        ));
        self.input_duration.render(
            "alchemy_host_input_duration_us",
            "zenoh-input per-sample wall time (microseconds), including early drops",
            &mut out,
        );
        Self::render_window_gauges(
            &mut out,
            "alchemy_host_input_duration",
            "zenoh-input sample duration (including early drops)",
            self.input_window_percentiles(),
        );
        let gate = self.input_gate_snapshot();
        out.push_str(
            "# HELP alchemy_host_input_accepted_total zenoh-input samples accepted into presence\n",
        );
        out.push_str("# TYPE alchemy_host_input_accepted_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_accepted_total {}\n",
            gate.accepted
        ));
        out.push_str("# HELP alchemy_host_input_leaves_total zenoh-input leave reclaim ok\n");
        out.push_str("# TYPE alchemy_host_input_leaves_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_leaves_total {}\n",
            gate.leaves
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_auth_total zenoh-input drops (auth/decode)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_auth_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_auth_total {}\n",
            gate.dropped_auth
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_non_finite_total zenoh-input drops (non-finite)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_non_finite_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_non_finite_total {}\n",
            gate.dropped_finite
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_limits_total zenoh-input drops (size/limits)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_limits_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_limits_total {}\n",
            gate.dropped_limits
        ));
        out.push_str("# HELP alchemy_host_input_dropped_aead_total zenoh-input drops (AEAD)\n");
        out.push_str("# TYPE alchemy_host_input_dropped_aead_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_aead_total {}\n",
            gate.dropped_aead
        ));
        out.push_str("# HELP alchemy_host_input_dropped_rate_total zenoh-input drops (rate)\n");
        out.push_str("# TYPE alchemy_host_input_dropped_rate_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_rate_total {}\n",
            gate.dropped_rate
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_full_total zenoh-input drops (presence full)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_full_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_full_total {}\n",
            gate.dropped_full
        ));
        out.push_str(
            "# HELP alchemy_jwks_cache_age_secs Seconds since last successful JWKS refresh\n",
        );
        out.push_str("# TYPE alchemy_jwks_cache_age_secs gauge\n");
        out.push_str(&format!(
            "alchemy_jwks_cache_age_secs{{service=\"host\"}} {}\n",
            self.jwks_cache_age_secs()
        ));
        out.push_str("# HELP alchemy_jwks_hard_stale_total JWKS hard-stale verify rejections\n");
        out.push_str("# TYPE alchemy_jwks_hard_stale_total counter\n");
        out.push_str(&format!(
            "alchemy_jwks_hard_stale_total{{service=\"host\"}} {}\n",
            self.jwks_hard_stale_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_host_overlay_resync_abandoned_total Overlay despawn resync abandons (bounded re-fetch exhausted)\n",
        );
        out.push_str("# TYPE alchemy_host_overlay_resync_abandoned_total counter\n");
        out.push_str(&format!(
            "alchemy_host_overlay_resync_abandoned_total {}\n",
            self.overlay_resync.abandoned_total()
        ));
        out.push_str(
            "# HELP alchemy_host_overlay_resync_reconciled_total Abandoned overlay resyncs cleared by a later install / shared settle\n",
        );
        out.push_str("# TYPE alchemy_host_overlay_resync_reconciled_total counter\n");
        out.push_str(&format!(
            "alchemy_host_overlay_resync_reconciled_total {}\n",
            self.overlay_resync.reconciled_total()
        ));
        out.push_str(
            "# HELP alchemy_host_overlay_resync_outstanding Entity ids still awaiting overlay despawn resync converge\n",
        );
        out.push_str("# TYPE alchemy_host_overlay_resync_outstanding gauge\n");
        out.push_str(&format!(
            "alchemy_host_overlay_resync_outstanding {}\n",
            self.overlay_resync.outstanding_len()
        ));
        out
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

#[cfg(test)]
mod tests {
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
}
