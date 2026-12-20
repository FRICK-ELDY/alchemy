//! Process-wide [`HostMetrics`] state and lock-free observation methods.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::overlay_resync::OverlayResyncTracker;
use super::window::{
    window_percentiles, DurationPercentiles, DurationWindow, UsHistogram,
    INPUT_DURATION_BUCKET_LE_US, INPUT_WINDOW_CAP, SHEET_ARENA_SYNC_DURATION_BUCKET_LE_US,
    SHEET_ARENA_SYNC_WINDOW_CAP, TICK_DURATION_BUCKET_LE_US, TICK_WINDOW_CAP,
};

/// Ticks late by more than this many ms count toward `alchemy_host_tick_late_total`.
/// 60Hz period ≈16.7ms; 5ms ignores sleep-wake jitter while flagging real schedule slip.
pub const TICK_LATE_THRESHOLD_MS: u64 = 5;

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

/// Process-wide host metrics (physics + JWKS + duration histograms).
#[derive(Debug)]
pub struct HostMetrics {
    pub(super) tick_lateness_ms: AtomicU64,
    pub(super) tick_late_total: AtomicU64,
    jwks_fetched_at: Mutex<Option<Instant>>,
    pub(super) jwks_hard_stale_total: AtomicU64,
    pub(super) tick_duration: UsHistogram,
    tick_window: Mutex<DurationWindow>,
    pub(super) sheet_arena_sync_duration: UsHistogram,
    sheet_arena_sync_window: Mutex<DurationWindow>,
    pub(super) sheet_arena_sync_rows_total: AtomicU64,
    pub(super) input_duration: UsHistogram,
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
    pub(super) overlay_resync: Arc<OverlayResyncTracker>,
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

    pub(super) fn set_duration_logger_active(&self, active: bool) {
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
}
