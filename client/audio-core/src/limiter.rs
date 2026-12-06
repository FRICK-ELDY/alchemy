//! Peak hard limiter + non-finite sanitizer (final stage of the output chain).
//!
//! # Guarantees
//! - After [`PeakLimiter::process_stereo`] / [`PeakLimiter::process_mono`] every output sample
//!   is finite and `|x| <= ceiling` (default `-1.0 dBFS` ≈ `0.8913`).
//! - `NaN` / `±Inf` input samples are replaced by `0.0` before peak detection.
//! - No heap allocation, locks, or I/O.
//!
//! # Non-guarantees
//! - Real sound pressure / hearing safety (digital sample value only).
//! - Transparent audio quality: gain reduction is instant (attack = 0 samples) and the
//!   final clamp may introduce distortion for pathological input.

/// Default output ceiling in dBFS.
pub const DEFAULT_CEILING_DBFS: f32 = -1.0;
/// Lowest accepted ceiling (guards against `powf` underflow to `0.0`).
const MIN_CEILING_DBFS: f32 = -120.0;
const DEFAULT_RELEASE_MS: f32 = 50.0;
const DEFAULT_SAMPLE_RATE_HZ: u32 = 48_000;

/// Convert dBFS to a linear amplitude (`0 dBFS` → `1.0`).
#[inline]
pub fn dbfs_to_linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Limiter parameters. Invalid values fall back to defaults (fail-safe, never panics).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimiterConfig {
    /// Peak ceiling in dBFS; clamped to `[-120.0, 0.0]`. Non-finite → [`DEFAULT_CEILING_DBFS`].
    pub ceiling_dbfs: f32,
    /// Gain recovery time constant in milliseconds (non-finite / `<= 0` → default).
    pub release_ms: f32,
    /// Sample rate used to derive the per-sample release coefficient.
    pub sample_rate_hz: u32,
}

impl Default for LimiterConfig {
    fn default() -> Self {
        Self {
            ceiling_dbfs: DEFAULT_CEILING_DBFS,
            release_ms: DEFAULT_RELEASE_MS,
            sample_rate_hz: DEFAULT_SAMPLE_RATE_HZ,
        }
    }
}

/// What a limiter pass did (for meters / tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LimitReport {
    /// Number of non-finite input samples replaced with `0.0` (saturating).
    pub nonfinite_zeroed: u32,
    /// `true` when gain reduction or the final clamp was applied to any sample.
    pub engaged: bool,
}

/// Instant-attack, exponential-release peak limiter with a final hard clamp.
#[derive(Debug, Clone)]
pub struct PeakLimiter {
    ceiling: f32,
    release_coeff: f32,
    gain: f32,
}

impl PeakLimiter {
    pub fn new(cfg: LimiterConfig) -> Self {
        let db = if cfg.ceiling_dbfs.is_finite() {
            cfg.ceiling_dbfs.clamp(MIN_CEILING_DBFS, 0.0)
        } else {
            DEFAULT_CEILING_DBFS
        };
        let release_ms = if cfg.release_ms.is_finite() && cfg.release_ms > 0.0 {
            cfg.release_ms
        } else {
            DEFAULT_RELEASE_MS
        };
        let sr = if cfg.sample_rate_hz == 0 {
            DEFAULT_SAMPLE_RATE_HZ
        } else {
            cfg.sample_rate_hz
        };
        let tau_samples = (release_ms * 1.0e-3 * sr as f32).max(1.0);
        Self {
            ceiling: dbfs_to_linear(db),
            release_coeff: 1.0 - (-1.0 / tau_samples).exp(),
            gain: 1.0,
        }
    }

    /// Linear peak ceiling (e.g. `≈ 0.8913` for `-1.0 dBFS`).
    #[inline]
    pub fn ceiling_linear(&self) -> f32 {
        self.ceiling
    }

    /// Reset gain reduction state (e.g. after a long pause).
    pub fn reset(&mut self) {
        self.gain = 1.0;
    }

    #[inline]
    fn next_gain(&mut self, peak: f32) -> f32 {
        self.gain += (1.0 - self.gain) * self.release_coeff;
        if peak > self.ceiling {
            let need = self.ceiling / peak;
            if need < self.gain {
                self.gain = need;
            }
        }
        self.gain
    }

    /// Limit a mono buffer in place.
    pub fn process_mono(&mut self, buf: &mut [f32]) -> LimitReport {
        let mut report = LimitReport::default();
        for s in buf.iter_mut() {
            let x = if s.is_finite() {
                *s
            } else {
                report.nonfinite_zeroed = report.nonfinite_zeroed.saturating_add(1);
                0.0
            };
            let g = self.next_gain(x.abs());
            let y = (x * g).clamp(-self.ceiling, self.ceiling);
            if y != x {
                report.engaged = true;
            }
            *s = y;
        }
        report
    }

    /// Limit a stereo pair in place with linked gain (the image does not shift).
    ///
    /// Only the common prefix of `left` / `right` is processed; any excess samples of the
    /// longer slice are zeroed so that no unlimited sample can escape.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) -> LimitReport {
        let mut report = LimitReport::default();
        let n = left.len().min(right.len());
        for i in 0..n {
            let l = if left[i].is_finite() {
                left[i]
            } else {
                report.nonfinite_zeroed = report.nonfinite_zeroed.saturating_add(1);
                0.0
            };
            let r = if right[i].is_finite() {
                right[i]
            } else {
                report.nonfinite_zeroed = report.nonfinite_zeroed.saturating_add(1);
                0.0
            };
            let g = self.next_gain(l.abs().max(r.abs()));
            let yl = (l * g).clamp(-self.ceiling, self.ceiling);
            let yr = (r * g).clamp(-self.ceiling, self.ceiling);
            if yl != l || yr != r {
                report.engaged = true;
            }
            left[i] = yl;
            right[i] = yr;
        }
        left[n..].fill(0.0);
        right[n..].fill(0.0);
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CEIL: f32 = 0.891_250_9;

    #[test]
    fn ceiling_matches_minus_one_dbfs() {
        let l = PeakLimiter::new(LimiterConfig::default());
        assert!((l.ceiling_linear() - CEIL).abs() < 1e-5);
    }

    #[test]
    fn full_scale_square_wave_stays_under_ceiling() {
        let mut l = PeakLimiter::new(LimiterConfig::default());
        let mut buf: Vec<f32> = (0..960)
            .map(|i| if (i / 24) % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let rep = l.process_mono(&mut buf);
        assert!(rep.engaged);
        assert!(buf.iter().all(|s| s.is_finite() && s.abs() <= CEIL + 1e-6));
    }

    #[test]
    fn huge_and_nonfinite_input_is_bounded() {
        let mut l = PeakLimiter::new(LimiterConfig::default());
        let mut left = vec![
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1.0e30,
            -3.0e38,
            0.5,
        ];
        let mut right = vec![0.0, 0.1, f32::NAN, -1.0e30, 3.0e38, f32::INFINITY];
        let rep = l.process_stereo(&mut left, &mut right);
        // left: NaN, +Inf, -Inf; right: NaN, +Inf.
        assert_eq!(rep.nonfinite_zeroed, 5);
        for s in left.iter().chain(right.iter()) {
            assert!(s.is_finite() && s.abs() <= CEIL + 1e-6, "{s}");
        }
    }

    #[test]
    fn quiet_signal_is_untouched() {
        let mut l = PeakLimiter::new(LimiterConfig::default());
        let mut buf = vec![0.1, -0.2, 0.3, 0.0];
        let orig = buf.clone();
        let rep = l.process_mono(&mut buf);
        assert!(!rep.engaged);
        assert_eq!(buf, orig);
    }

    #[test]
    fn gain_recovers_after_burst() {
        let mut l = PeakLimiter::new(LimiterConfig::default());
        let mut burst = vec![4.0; 16];
        l.process_mono(&mut burst);
        let mut tail = vec![0.5; 48_000];
        l.process_mono(&mut tail);
        assert!((tail[47_999] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn invalid_config_falls_back() {
        let l = PeakLimiter::new(LimiterConfig {
            ceiling_dbfs: f32::NAN,
            release_ms: -1.0,
            sample_rate_hz: 0,
        });
        assert!((l.ceiling_linear() - CEIL).abs() < 1e-5);
        let l = PeakLimiter::new(LimiterConfig {
            ceiling_dbfs: 12.0,
            ..LimiterConfig::default()
        });
        assert!(l.ceiling_linear() <= 1.0);
    }

    #[test]
    fn stereo_length_mismatch_zeroes_excess() {
        let mut l = PeakLimiter::new(LimiterConfig::default());
        let mut left = vec![9.0; 4];
        let mut right = vec![9.0; 2];
        l.process_stereo(&mut left, &mut right);
        assert_eq!(&left[2..], &[0.0, 0.0]);
    }
}
