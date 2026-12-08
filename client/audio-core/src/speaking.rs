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
    }
}
