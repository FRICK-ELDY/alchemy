//! Receiver-side speaking detection for the speaker indicator (x0152).
//!
//! Guarantees: allocation-free, lock-free, no I/O. A frame with finite samples whose RMS is
//! above [`REMOTE_SPEAKING_THRESHOLD_DBFS`] counts as speech; empty / all-zero / non-finite
//! frames do not.
//!
//! Non-guarantees: perceptual loudness, sender-side VAD agreement, hangover (callers hold the
//! indicator up for a few frames).

/// RMS floor (dBFS) above which a decoded peer frame counts as speech for the indicator.
pub const REMOTE_SPEAKING_THRESHOLD_DBFS: f32 = -45.0;

const SILENCE_DBFS: f32 = -120.0;
/// Lower bound of the normalized RMS meter range (dBFS).
const LEVEL_MIN_DBFS: f32 = -60.0;
/// Zero-crossing rate mapped to `low_band_ratio == 0.0` (high-frequency ceiling).
const ZCR_HIGH_CEILING: f32 = 0.25;

/// Normalized, allocation-free voice energy snapshot for a single PCM frame (s-1152).
///
/// Contains only generic audio metrics (no avatar/VRM concepts) so higher layers can drive
/// indicators or lip-sync without coupling the DSP crate to rendering types.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioLevelSnapshot {
    /// Normalized RMS level in `[0.0, 1.0]` (`-60 dBFS -> 0.0`, `0 dBFS -> 1.0`).
    pub rms_norm: f32,
    /// Lightweight spectral balance proxy in `[0.0, 1.0]` (`1.0` = low-frequency dominant,
    /// `0.0` = high-frequency dominant, derived from zero-crossing rate).
    pub low_band_ratio: f32,
    /// Whether the frame exceeds [`REMOTE_SPEAKING_THRESHOLD_DBFS`].
    pub speaking: bool,
}

/// RMS of `pcm` in dBFS (`SILENCE_DBFS` for empty / near-zero / non-finite energy).
pub fn pcm_rms_dbfs(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return SILENCE_DBFS;
    }
    let mut sum = 0.0f64;
    let mut n = 0usize;
    for &s in pcm {
        if s.is_finite() {
            let v = f64::from(s);
            sum += v * v;
            n += 1;
        }
    }
    if n == 0 {
        return SILENCE_DBFS;
    }
    let mean = sum / n as f64;
    if mean <= 1.0e-24 {
        SILENCE_DBFS
    } else {
        (10.0 * mean.log10()) as f32
    }
}

/// Whether `pcm` looks like speech for the remote speaker indicator.
pub fn pcm_indicates_speech(pcm: &[f32]) -> bool {
    pcm_rms_dbfs(pcm) > REMOTE_SPEAKING_THRESHOLD_DBFS
}

/// Compute a normalized RMS + zero-crossing spectral-balance snapshot in one pass with zero
/// allocations. Empty, silent, or non-finite frames return [`AudioLevelSnapshot::default`].
#[must_use]
pub fn analyze_pcm_level(pcm: &[f32]) -> AudioLevelSnapshot {
    if pcm.is_empty() {
        return AudioLevelSnapshot::default();
    }
    let mut sum = 0.0f64;
    let mut n = 0usize;
    let mut crossings = 0usize;
    let mut prev_pos = false;
    let mut has_prev = false;

    for &s in pcm {
        if !s.is_finite() {
            continue;
        }
        let v = f64::from(s);
        sum += v * v;
        let is_pos = s >= 0.0;
        if has_prev && is_pos != prev_pos {
            crossings += 1;
        }
        prev_pos = is_pos;
        has_prev = true;
        n += 1;
    }

    if n == 0 {
        return AudioLevelSnapshot::default();
    }
    let mean = sum / n as f64;
    if mean <= 1.0e-24 {
        return AudioLevelSnapshot::default();
    }
    let dbfs = (10.0 * mean.log10()) as f32;
    let speaking = dbfs > REMOTE_SPEAKING_THRESHOLD_DBFS;
    if !speaking {
        return AudioLevelSnapshot::default();
    }
    let rms_norm = ((dbfs - LEVEL_MIN_DBFS) / -LEVEL_MIN_DBFS).clamp(0.0, 1.0);
    let zcr = if n > 1 {
        crossings as f32 / (n - 1) as f32
    } else {
        0.0
    };
    let low_band_ratio = (1.0 - (zcr / ZCR_HIGH_CEILING).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    AudioLevelSnapshot {
        rms_norm,
        low_band_ratio,
        speaking: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_empty_are_not_speech() {
        assert!(!pcm_indicates_speech(&[]));
        assert!(!pcm_indicates_speech(&[0.0; 64]));
        assert!(!pcm_indicates_speech(&[1e-8; 64]));
    }

    #[test]
    fn a_loud_tone_is_speech() {
        let mut pcm = [0.0f32; 64];
        for (i, s) in pcm.iter_mut().enumerate() {
            *s = 0.25 * (i as f32 * 0.4).sin();
        }
        assert!(pcm_indicates_speech(&pcm));
        assert!(pcm_rms_dbfs(&pcm) > REMOTE_SPEAKING_THRESHOLD_DBFS);
    }

    #[test]
    fn non_finite_samples_are_ignored() {
        assert!(!pcm_indicates_speech(&[f32::NAN, f32::INFINITY, 0.0]));
        assert_eq!(
            analyze_pcm_level(&[f32::NAN, f32::INFINITY, 0.0]),
            AudioLevelSnapshot::default()
        );
    }

    #[test]
    fn analyze_pcm_level_separates_low_and_high_frequency_tones() {
        let mut low = [0.0f32; 960];
        let mut high = [0.0f32; 960];
        for i in 0..960 {
            let t = i as f32 / 48_000.0;
            low[i] = 0.25 * (std::f32::consts::TAU * 220.0 * t).sin();
            high[i] = 0.25 * (std::f32::consts::TAU * 3500.0 * t).sin();
        }
        let low_snap = analyze_pcm_level(&low);
        let high_snap = analyze_pcm_level(&high);
        assert!(low_snap.speaking && high_snap.speaking);
        assert!(low_snap.rms_norm > 0.4 && low_snap.rms_norm <= 1.0);
        assert!(
            low_snap.low_band_ratio > high_snap.low_band_ratio + 0.3,
            "low={} high={}",
            low_snap.low_band_ratio,
            high_snap.low_band_ratio
        );
    }
}
