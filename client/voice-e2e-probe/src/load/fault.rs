//! Deterministic synthetic packet loss and jitter injection for voice load measurement (s-1114).
//!
//! Guarantees:
//! - Pure Rust SplitMix64 PRNG (zero extra crates, identical sequences on Windows and Linux for
//!   the same `(seed, stream_index, loss_pct, jitter_ms)` tuple).
//! - When `loss_pct == 0.0` and `jitter_ms == 0`, [`FaultInjector::next_action`] always returns
//!   [`TxAction::SendNow`] without dropping or delaying any envelope.
//! - Invalid loss percentages (`< 0`, `> 100`, non-finite) or excessive jitter (`> 5000 ms`) are
//!   rejected at construction time.
//!
//! Non-guarantees: correlated burst loss (Gilbert-Elliott) or kernel-level TCP retransmits.

use std::time::Duration;

use alchemy_voice_bus::audio::TxAction;
use anyhow::{ensure, Result};

/// Default deterministic seed when `VOICE_LOAD_SEED` is omitted.
pub(super) const DEFAULT_FAULT_SEED: u64 = 1114;
/// Upper bound on synthetic per-packet jitter width (ms) to keep probe runs bounded.
const MAX_JITTER_MS: u32 = 5_000;

/// Validated synthetic fault parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FaultConfig {
    pub(super) seed: u64,
    pub(super) loss_pct: f64,
    pub(super) jitter_ms: u32,
}

impl FaultConfig {
    pub(super) fn new(seed: u64, loss_pct: f64, jitter_ms: u32) -> Result<Self> {
        ensure!(
            loss_pct.is_finite() && (0.0..=100.0).contains(&loss_pct),
            "VOICE_LOAD_LOSS_PCT must be within 0.0..=100.0 (got {loss_pct})"
        );
        ensure!(
            jitter_ms <= MAX_JITTER_MS,
            "VOICE_LOAD_JITTER_MS must be <= {MAX_JITTER_MS} (got {jitter_ms})"
        );
        Ok(Self {
            seed,
            loss_pct,
            jitter_ms,
        })
    }

    /// True when neither loss nor jitter is configured (bypass hook completely).
    pub(super) fn is_noop(&self) -> bool {
        self.loss_pct == 0.0 && self.jitter_ms == 0
    }
}

/// Deterministic per-stream SplitMix64 generator.
#[derive(Debug, Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[0.0, 1.0)` using the top 53 bits.
    fn next_unit_f64(&mut self) -> f64 {
        const SCALE: f64 = 1.0 / ((1u64 << 53) as f64);
        ((self.next_u64() >> 11) as f64) * SCALE
    }
}

/// Per-speaker deterministic loss/jitter injector.
#[derive(Debug, Clone)]
pub(super) struct FaultInjector {
    cfg: FaultConfig,
    rng: SplitMix64,
}

impl FaultInjector {
    /// Build an independent deterministic injector for `stream_index`.
    pub(super) fn for_stream(cfg: FaultConfig, stream_index: u64) -> Self {
        // Mix stream_index via one SplitMix64 step so adjacent speakers are decorrelated.
        let mut mixer =
            SplitMix64::new(cfg.seed ^ stream_index.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let stream_seed = mixer.next_u64();
        Self {
            cfg,
            rng: SplitMix64::new(stream_seed),
        }
    }

    /// Decide whether to drop, send immediately, or delay the next envelope.
    pub(super) fn next_action(&mut self) -> TxAction {
        if self.cfg.is_noop() {
            return TxAction::SendNow;
        }
        if self.cfg.loss_pct > 0.0 {
            let p = self.cfg.loss_pct / 100.0;
            if self.cfg.loss_pct >= 100.0 || self.rng.next_unit_f64() < p {
                return TxAction::Drop;
            }
        }
        if self.cfg.jitter_ms > 0 {
            let span = u64::from(self.cfg.jitter_ms) + 1;
            let delay_ms = self.rng.next_u64() % span;
            if delay_ms > 0 {
                return TxAction::Delay(Duration::from_millis(delay_ms));
            }
        }
        TxAction::SendNow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_injection_passes_all_frames_without_loss_or_delay() -> Result<()> {
        let cfg = FaultConfig::new(1114, 0.0, 0)?;
        assert!(cfg.is_noop());
        let mut inj = FaultInjector::for_stream(cfg, 0);
        for i in 0..10_000 {
            assert_eq!(
                inj.next_action(),
                TxAction::SendNow,
                "frame {i} should pass untouched at 0% loss / 0ms jitter"
            );
        }
        Ok(())
    }

    #[test]
    fn seed_reproduces_identical_sequence() -> Result<()> {
        let cfg = FaultConfig::new(42_1114, 5.0, 20)?;
        let mut a = FaultInjector::for_stream(cfg, 2);
        let mut b = FaultInjector::for_stream(cfg, 2);
        let seq_a: Vec<TxAction> = (0..500).map(|_| a.next_action()).collect();
        let seq_b: Vec<TxAction> = (0..500).map(|_| b.next_action()).collect();
        assert_eq!(seq_a, seq_b);

        let mut other_stream = FaultInjector::for_stream(cfg, 3);
        let seq_c: Vec<TxAction> = (0..500).map(|_| other_stream.next_action()).collect();
        assert_ne!(seq_a, seq_c);

        let other_cfg = FaultConfig::new(42_1115, 5.0, 20)?;
        let mut other_seed = FaultInjector::for_stream(other_cfg, 2);
        let seq_d: Vec<TxAction> = (0..500).map(|_| other_seed.next_action()).collect();
        assert_ne!(seq_a, seq_d);
        Ok(())
    }

    #[test]
    fn loss_rate_and_jitter_bounds_match_config() -> Result<()> {
        let cfg = FaultConfig::new(1114, 5.0, 20)?;
        let mut inj = FaultInjector::for_stream(cfg, 0);
        let total = 20_000usize;
        let mut drops = 0usize;
        let mut max_delay_ms = 0u64;
        for _ in 0..total {
            match inj.next_action() {
                TxAction::Drop => drops += 1,
                TxAction::SendNow => {}
                TxAction::Delay(d) => {
                    let ms = d.as_millis() as u64;
                    assert!(ms <= 20, "delay {ms} ms exceeded configured 20 ms");
                    max_delay_ms = max_delay_ms.max(ms);
                }
            }
        }
        let ratio = drops as f64 / total as f64;
        assert!(
            (0.04..=0.06).contains(&ratio),
            "expected ~5% drop ratio, got {:.4}",
            ratio
        );
        assert_eq!(max_delay_ms, 20, "jitter should reach upper bound");
        Ok(())
    }

    #[test]
    fn full_loss_drops_every_frame() -> Result<()> {
        let cfg = FaultConfig::new(7, 100.0, 10)?;
        let mut inj = FaultInjector::for_stream(cfg, 0);
        for _ in 0..100 {
            assert_eq!(inj.next_action(), TxAction::Drop);
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_config() {
        assert!(FaultConfig::new(1, -0.1, 0).is_err());
        assert!(FaultConfig::new(1, 100.1, 0).is_err());
        assert!(FaultConfig::new(1, f64::NAN, 0).is_err());
        assert!(FaultConfig::new(1, 0.0, MAX_JITTER_MS + 1).is_err());
    }
}
