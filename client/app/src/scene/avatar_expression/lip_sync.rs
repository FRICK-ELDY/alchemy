//! Voice-driven client-local lip-sync evaluation (`AudioLevelSnapshot` -> 5 VRM visemes)
//! (s-1152).
//!
//! Guarantees:
//! - Zero heap allocations and zero extra wire bandwidth.
//! - Immediate fail-closed zeroing of all 5 visemes (`aa`, `ih`, `ou`, `ee`, `oh`) whenever
//!   speech is inactive, muted, blocked, hidden by Safe Mode, attenuated to `0.0` by personal
//!   space, or carrying non-finite values.
//! - All emitted weights are finite and clamped to `[0.0, 1.0]`.

use crate::voice::control::AudioLevelSnapshot;

use super::binding::{sanitize_weight, VisemeKind, VISEME_COUNT};

/// Minimum normalized RMS treated as audible speech for mouth movement.
const RMS_NOISE_FLOOR: f32 = 0.02;

/// Maximum per-frame `dt` accepted for smoothing (fail-closed guard against clock spikes).
const MAX_STEP_DT_S: f32 = 0.25;

/// Exponential smoothing rate (1/s) while opening the mouth during speech.
const ATTACK_RATE: f32 = 28.0;

/// Exponential smoothing rate (1/s) while transitioning between vowels during speech.
const TRANSITION_RATE: f32 = 16.0;

/// Stateful per-avatar lip-sync evaluator.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LipSyncState {
    weights: [f32; VISEME_COUNT],
}

impl LipSyncState {
    /// Create a zeroed lip-sync state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            weights: [0.0; VISEME_COUNT],
        }
    }

    /// Immediately clear all viseme weights to `0.0` (avatar swap, room Leave, or privacy gate).
    pub fn reset(&mut self) {
        self.weights = [0.0; VISEME_COUNT];
    }

    /// Current sanitized viseme weights `[aa, ih, ou, ee, oh]`.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub const fn weights(&self) -> [f32; VISEME_COUNT] {
        self.weights
    }

    /// Advance lip-sync by `dt` seconds using a normalized [`AudioLevelSnapshot`].
    ///
    /// When `level.speaking` is `false` or `level.rms_norm` is non-finite / at or below the
    /// noise floor, all viseme weights snap immediately to `0.0` so mute / block / Safe Mode /
    /// personal-space attenuation never leaves stale mouth movement.
    pub fn step(&mut self, level: AudioLevelSnapshot, dt: f32) -> [f32; VISEME_COUNT] {
        if !level.speaking || !level.rms_norm.is_finite() || level.rms_norm <= RMS_NOISE_FLOOR {
            self.reset();
            return self.weights;
        }

        if !dt.is_finite() || dt <= 0.0 {
            return self.weights;
        }
        let safe_dt = dt.min(MAX_STEP_DT_S);

        let target = compute_target_visemes(level.rms_norm, level.low_band_ratio);
        for (slot, &dst) in self.weights.iter_mut().zip(target.iter()) {
            let cur = sanitize_weight(*slot);
            let rate = if dst >= cur {
                ATTACK_RATE
            } else {
                TRANSITION_RATE
            };
            let alpha = 1.0 - (-rate * safe_dt).exp();
            *slot = sanitize_weight(cur + (dst - cur) * alpha);
        }
        self.weights
    }
}

/// Pure mapping from normalized RMS (`0..=1`) and spectral low-band ratio (`0..=1`) to
/// 5 VRM standard visemes `[aa, ih, ou, ee, oh]`.
#[must_use]
pub fn compute_target_visemes(rms_norm: f32, low_band_ratio: f32) -> [f32; VISEME_COUNT] {
    let amp = sanitize_weight((rms_norm - RMS_NOISE_FLOOR) / (1.0 - RMS_NOISE_FLOOR));
    if amp <= 0.0 {
        return [0.0; VISEME_COUNT];
    }
    let low = if low_band_ratio.is_finite() {
        low_band_ratio.clamp(0.0, 1.0)
    } else {
        0.5
    };

    // Soft triangular spectral bands across `low` in [0.0, 1.0]:
    // - Very low ZCR (low ~ 0.85..1.0): rounded `ou` / `oh`
    // - Mid-low (low ~ 0.55..0.80): open `aa` / `oh`
    // - Mid-high (low ~ 0.25..0.55): spread `ee` / `aa`
    // - High ZCR (low ~ 0.0..0.30): narrow `ih` / `ee`
    let w_ou = tent(low, 0.92, 0.28);
    let w_oh = tent(low, 0.72, 0.30);
    let w_aa = tent(low, 0.52, 0.35) + 0.25 * amp;
    let w_ee = tent(low, 0.32, 0.30);
    let w_ih = tent(low, 0.12, 0.28);

    let sum = w_ou + w_oh + w_aa + w_ee + w_ih;
    if !sum.is_finite() || sum <= 1e-6 {
        let mut out = [0.0; VISEME_COUNT];
        out[VisemeKind::Aa.index()] = amp;
        return out;
    }

    // Scale so total mouth energy tracks `amp` without saturating multiple vowels simultaneously.
    let scale = (amp * 1.15) / sum;
    let mut out = [0.0; VISEME_COUNT];
    out[VisemeKind::Aa.index()] = sanitize_weight(w_aa * scale);
    out[VisemeKind::Ih.index()] = sanitize_weight(w_ih * scale);
    out[VisemeKind::Ou.index()] = sanitize_weight(w_ou * scale);
    out[VisemeKind::Ee.index()] = sanitize_weight(w_ee * scale);
    out[VisemeKind::Oh.index()] = sanitize_weight(w_oh * scale);
    out
}

#[inline]
fn tent(x: f32, center: f32, half_width: f32) -> f32 {
    (1.0 - (x - center).abs() / half_width).max(0.0)
}
