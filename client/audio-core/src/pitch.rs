//! Chrome-meter pitch (F0) estimate from a short mono PCM frame.
//!
//! Guarantees: no heap allocation; no I/O / locks; returns [`None`] when energy or
//! correlation is too weak. Tuned for a **20 ms @ 48 kHz** chrome frame (see
//! [`PITCH_HZ_MIN`]).
//!
//! Non-guarantees: musical-instrument accuracy, polyphony, noise robustness; speech-band
//! F0 for a chrome UX meter only.

/// Lowest speech F0 searched / mapped (Hz).
///
/// A 960-sample (20 ms) frame can only resolve lags up to `N/2`, so the practical
/// floor at 48 kHz is ~100 Hz (`48000/480`). Mapping uses the same floor.
pub const PITCH_HZ_MIN: f32 = 100.0;
/// Highest speech F0 searched / mapped (Hz).
pub const PITCH_HZ_MAX: f32 = 400.0;

/// RMS floor (linear) below which the frame is treated as unvoiced.
const ENERGY_FLOOR: f32 = 1.0e-4;
/// Peak autocorrelation / lag-window energy ratio required to accept an F0.
const CLARITY_MIN: f32 = 0.35;
/// Decimate factor before ACF (chrome budget; keeps lag search cheap).
///
/// No anti-alias filter: HF fold-in can jitter the first local peak. Acceptable for a
/// cosmetic chrome meter (speech-band UX only; not a precision F0 tracker).
const DECIMATE: usize = 4;

/// Estimate fundamental frequency (Hz) via normalized autocorrelation peak in the
/// speech band. `sample_rate_hz` must be > 0.
pub fn estimate_pitch_hz(pcm: &[f32], sample_rate_hz: u32) -> Option<f32> {
    if pcm.len() < 64 || sample_rate_hz == 0 {
        return None;
    }

    // Cheap energy gate on the full-rate frame.
    let mut energy = 0.0f32;
    let mut n = 0usize;
    for &s in pcm {
        if s.is_finite() {
            energy += s * s;
            n += 1;
        }
    }
    if n < 64 {
        return None;
    }
    let rms = (energy / n as f32).sqrt();
    if rms < ENERGY_FLOOR {
        return None;
    }

    let sr_full = sample_rate_hz as f32;
    let sr = sr_full / DECIMATE as f32;
    let decimated_len = pcm.len() / DECIMATE;
    if decimated_len < 32 {
        return None;
    }

    let min_lag = (sr / PITCH_HZ_MAX).floor() as usize;
    let max_lag_wanted = (sr / PITCH_HZ_MIN).ceil() as usize;
    let max_lag = max_lag_wanted.min(decimated_len / 2).max(min_lag + 1);
    if min_lag < 2 || max_lag <= min_lag {
        return None;
    }

    let sample = |i: usize| -> f32 {
        let s = pcm[i * DECIMATE];
        if s.is_finite() {
            s
        } else {
            0.0
        }
    };

    // Normalized ACF; take the *first* local peak above clarity (avoids octave-down).
    let mut prev_c = f32::NEG_INFINITY;
    let mut rising = false;
    let mut peak_lag = 0usize;
    let mut peak_c = 0.0f32;
    for lag in min_lag..=max_lag {
        let end = decimated_len - lag;
        let mut r = 0.0f32;
        let mut e0 = 0.0f32;
        let mut e1 = 0.0f32;
        for i in 0..end {
            let a = sample(i);
            let b = sample(i + lag);
            r += a * b;
            e0 += a * a;
            e1 += b * b;
        }
        let denom = (e0 * e1).sqrt();
        let clarity = if denom <= 1.0e-12 { 0.0 } else { r / denom };

        if rising && clarity < prev_c {
            // Local maximum at `lag - 1`.
            if prev_c >= CLARITY_MIN {
                peak_lag = lag - 1;
                peak_c = prev_c;
                break;
            }
            rising = false;
        } else if clarity > prev_c {
            rising = true;
        }
        prev_c = clarity;
    }
    // Local peaks need a descending edge, so a pure tone whose period lands exactly on
    // `max_lag` (≈ PITCH_HZ_MIN) stays `None` rather than inventing a floor reading.

    if peak_lag == 0 || peak_c < CLARITY_MIN {
        return None;
    }
    Some(sr / peak_lag as f32)
}

/// Map Hz onto chrome meter percent (`PITCH_HZ_MIN`→0, `PITCH_HZ_MAX`→100).
///
/// Band-floor voiced speech and unvoiced both paint as `0` (chrome wave then drains).
/// Distinguishing them is out of scope for this meter contract.
pub fn pitch_hz_to_meter_pct(hz: f32) -> u8 {
    if !hz.is_finite() {
        return 0;
    }
    let t = ((hz - PITCH_HZ_MIN) / (PITCH_HZ_MAX - PITCH_HZ_MIN)).clamp(0.0, 1.0);
    (t * 100.0).round() as u8
}

/// Estimate pitch and map to `0..=100` (unvoiced → 0).
pub fn estimate_pitch_meter_pct(pcm: &[f32], sample_rate_hz: u32) -> u8 {
    estimate_pitch_hz(pcm, sample_rate_hz)
        .map(pitch_hz_to_meter_pct)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, sr: u32, n: usize, amp: f32) -> Vec<f32> {
        let w = std::f32::consts::TAU * hz / sr as f32;
        (0..n).map(|i| amp * (w * i as f32).sin()).collect()
    }

    #[test]
    fn silence_and_empty_are_unvoiced() {
        assert_eq!(estimate_pitch_hz(&[], 48_000), None);
        assert_eq!(estimate_pitch_hz(&[0.0; 960], 48_000), None);
        assert_eq!(estimate_pitch_meter_pct(&[0.0; 960], 48_000), 0);
    }

    #[test]
    fn a_220hz_tone_lands_near_a3() {
        let pcm = tone(220.0, 48_000, 960, 0.3);
        let hz = estimate_pitch_hz(&pcm, 48_000).expect("voiced");
        assert!((hz - 220.0).abs() < 12.0, "expected ~220 Hz, got {hz}");
        let pct = pitch_hz_to_meter_pct(hz);
        // 220 is (220-100)/(400-100) ≈ 40%
        assert!((pct as i16 - 40).abs() <= 6, "pct={pct}");
    }

    #[test]
    fn speech_band_tones_resolve_near_fundamentals() {
        for &hz in &[110.0f32, 330.0] {
            let pcm = tone(hz, 48_000, 960, 0.3);
            let got = estimate_pitch_hz(&pcm, 48_000).expect("voiced");
            assert!((got - hz).abs() < 18.0, "expected ~{hz} Hz, got {got}");
        }
    }

    #[test]
    fn sub_band_voiced_tone_is_unvoiced() {
        // Below PITCH_HZ_MIN: must not invent a floor reading via max_lag fallback.
        let pcm = tone(85.0, 48_000, 960, 0.3);
        assert_eq!(estimate_pitch_hz(&pcm, 48_000), None);
        assert_eq!(estimate_pitch_meter_pct(&pcm, 48_000), 0);
    }

    #[test]
    fn exact_band_floor_tone_stays_unvoiced() {
        // Period ≈ max_lag: first-local-peak needs a descent past the window → None.
        let pcm = tone(PITCH_HZ_MIN, 48_000, 960, 0.3);
        assert_eq!(estimate_pitch_hz(&pcm, 48_000), None);
    }

    #[test]
    fn meter_pct_clamps_band_edges() {
        assert_eq!(pitch_hz_to_meter_pct(100.0), 0);
        assert_eq!(pitch_hz_to_meter_pct(400.0), 100);
        assert_eq!(pitch_hz_to_meter_pct(40.0), 0);
        assert_eq!(pitch_hz_to_meter_pct(800.0), 100);
        assert_eq!(pitch_hz_to_meter_pct(f32::NAN), 0);
    }

    #[test]
    fn frame_lag_limit_matches_pitch_hz_min() {
        // Documented contract: 960 @ 48k → max lag N/2 → ≥100 Hz.
        let max_lag = 960 / 2;
        let floor_hz = 48_000.0 / max_lag as f32;
        assert!((floor_hz - 100.0).abs() < 0.01);
        assert!(PITCH_HZ_MIN >= floor_hz - 0.01);
    }
}
