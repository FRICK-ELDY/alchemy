//! Platform-independent monotonic / wall clock abstraction (S21).
//!
//! Avoids direct `std::time::Instant::now()` calls inside `alchemy-client-core` so
//! `wasm32-unknown-unknown` targets and deterministic tests share one contract.

/// Platform-provided clock source.
pub trait Clock {
    /// Current wall-clock time in milliseconds since Unix epoch (or monotonic origin).
    fn now_ms(&self) -> u64;

    /// Monotonic elapsed seconds suitable for animation / debounce / lease timers.
    fn monotonic_secs(&self) -> f64;
}

/// Deterministic manual clock for unit tests and headless replay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ManualClock {
    now_ms: u64,
    monotonic_ms: u64,
}

impl ManualClock {
    #[inline]
    pub const fn new(now_ms: u64, monotonic_ms: u64) -> Self {
        Self {
            now_ms,
            monotonic_ms,
        }
    }

    #[inline]
    pub fn advance_ms(&mut self, delta_ms: u64) {
        self.now_ms = self.now_ms.saturating_add(delta_ms);
        self.monotonic_ms = self.monotonic_ms.saturating_add(delta_ms);
    }
}

impl Clock for ManualClock {
    #[inline]
    fn now_ms(&self) -> u64 {
        self.now_ms
    }

    #[inline]
    fn monotonic_secs(&self) -> f64 {
        (self.monotonic_ms as f64) * 1e-3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_advances_deterministically() {
        let mut clk = ManualClock::new(1_000, 0);
        assert_eq!(clk.now_ms(), 1_000);
        assert_eq!(clk.monotonic_secs(), 0.0);
        clk.advance_ms(250);
        assert_eq!(clk.now_ms(), 1_250);
        assert!((clk.monotonic_secs() - 0.25).abs() < 1e-12);
    }
}
