//! Rolling duration percentile ring buffer and fixed-bucket µs histogram.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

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
pub(super) const TICK_WINDOW_CAP: usize = 256;

/// Sheet→Arena sync rolling window (samples only when sync ran; same depth as tick).
pub(super) const SHEET_ARENA_SYNC_WINDOW_CAP: usize = 256;

/// Input rolling window: same depth in *samples*, not wall time — at high input rates
/// this may cover only hundreds of ms; do not read it as a multi-second window.
pub(super) const INPUT_WINDOW_CAP: usize = 256;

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

pub(super) fn percentiles_from_unsorted(samples: &mut [u64]) -> Option<DurationPercentiles> {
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
pub(super) struct UsHistogram {
    le_us: &'static [u64],
    buckets: Vec<AtomicU64>,
    sum_us: AtomicU64,
    count: AtomicU64,
}

impl UsHistogram {
    pub(super) fn new(le_us: &'static [u64]) -> Self {
        Self {
            le_us,
            buckets: (0..=le_us.len()).map(|_| AtomicU64::new(0)).collect(),
            sum_us: AtomicU64::new(0),
            count: AtomicU64::new(0),
        }
    }

    pub(super) fn observe(&self, us: u64) {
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
    pub(super) fn bucket_count(&self, idx: usize) -> u64 {
        self.buckets[idx].load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn sum_us(&self) -> u64 {
        self.sum_us.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    pub(super) fn render(&self, name: &str, help: &str, out: &mut String) {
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

pub(super) fn window_percentiles(window: &Mutex<DurationWindow>) -> Option<DurationPercentiles> {
    // Copy under lock; sort + percentile math outside so scrape/log never stalls observe.
    let mut samples = {
        let w = window.lock().ok()?;
        w.snapshot_samples()
    };
    percentiles_from_unsorted(&mut samples)
}
