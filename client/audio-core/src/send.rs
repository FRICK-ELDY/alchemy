//! Send-side preprocessing: energy VAD + noise gate + simple AGC, with a DTX decision.
//!
//! # Guarantees
//! - Deterministic per-frame processing; no heap allocation, locks, or I/O.
//! - Non-finite input samples are zeroed before analysis.
//! - When [`VadDecision::transmit`] is `false` the frame has been zeroed and the caller
//!   must **not** encode / send it (DTX). `speaking` drives the speaker indicator.
//! - AGC output is clamped to `[-1.0, 1.0]`; gain is bounded by `agc_max_gain_db`.
//!
//! # Non-guarantees
//! - Robust speech detection in adversarial or highly non-stationary noise (energy only;
//!   no ML noise suppression, no AEC).
//! - DTX under stationary noise louder than `max(vad_threshold_dbfs, -40 + noise_margin_db)`
//!   (≈ `-31 dBFS` RMS by default; the tracked floor is capped at `-40 dBFS`), and immediate DTX
//!   for stationary noise between `vad_threshold_dbfs` and that level: the floor needs on the
//!   order of tens of seconds to learn it, until then the noise is transmitted.
//!
//! Guaranteed (tested): continuous speech-level input (> that level) stays `speaking`
//! indefinitely; the creeping floor cannot mask it.
//! - Output safety: the receiver-side limiter (not this module) bounds playback peaks.

const FLOOR_DB: f32 = -120.0;
/// Ceiling for reported RMS (huge finite samples can exceed full scale by many orders).
const MAX_RMS_DB: f32 = 400.0;
const NOISE_FLOOR_MIN_DB: f32 = -90.0;
const MAX_MARGIN_DB: f32 = 60.0;
const NOISE_RISE: f32 = 0.05;
/// ≈ 40 s time constant at 20 ms frames.
const NOISE_RISE_DURING_VOICE: f32 = 0.0005;
/// The tracked floor never exceeds this. Consequence: input whose RMS stays above
/// `max(vad_threshold_dbfs, NOISE_FLOOR_MAX_DB + noise_margin_db)` (≈ `-31 dBFS` by default) is
/// always classified as speech, however long it lasts (loud speech cannot mask itself).
const NOISE_FLOOR_MAX_DB: f32 = -40.0;

/// VAD / gate / AGC parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SendConfig {
    /// Absolute RMS threshold (dBFS) below which a frame is never speech.
    pub vad_threshold_dbfs: f32,
    /// Speech must also exceed the tracked noise floor by this many dB.
    pub noise_margin_db: f32,
    /// Initial noise floor estimate (dBFS).
    pub noise_floor_init_dbfs: f32,
    /// Frames to keep transmitting after speech ends (avoids clipped word endings).
    pub hangover_frames: u32,
    /// `true`: skip frames without speech (DTX). `false`: always transmit (gated frames are zero).
    pub dtx_enabled: bool,
    pub agc_enabled: bool,
    /// AGC target RMS (dBFS).
    pub agc_target_rms_dbfs: f32,
    /// Maximum AGC boost (dB).
    pub agc_max_gain_db: f32,
    /// Per-frame smoothing toward a lower gain (fast).
    pub agc_attack: f32,
    /// Per-frame smoothing toward a higher gain (slow).
    pub agc_release: f32,
}

impl Default for SendConfig {
    fn default() -> Self {
        Self {
            vad_threshold_dbfs: -50.0,
            noise_margin_db: 9.0,
            noise_floor_init_dbfs: -60.0,
            hangover_frames: 10,
            dtx_enabled: true,
            agc_enabled: true,
            agc_target_rms_dbfs: -20.0,
            agc_max_gain_db: 18.0,
            agc_attack: 0.5,
            agc_release: 0.05,
        }
    }
}

/// Per-frame result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadDecision {
    /// Voice detected now or within the hangover window (speaker indicator).
    pub speaking: bool,
    /// Whether the frame should be encoded and sent.
    pub transmit: bool,
    /// Input RMS (dBFS, before AGC), floored at `-120.0`.
    pub rms_dbfs: f32,
}

/// Stateful send-path preprocessor (one per local microphone stream).
#[derive(Debug, Clone)]
pub struct SendPreprocessor {
    cfg: SendConfig,
    noise_floor_db: f32,
    hang: u32,
    agc_gain: f32,
}

#[inline]
fn finite_or(v: f32, default: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        default
    }
}

impl SendPreprocessor {
    pub fn new(mut cfg: SendConfig) -> Self {
        let d = SendConfig::default();
        cfg.vad_threshold_dbfs =
            finite_or(cfg.vad_threshold_dbfs, d.vad_threshold_dbfs).clamp(FLOOR_DB, 0.0);
        cfg.noise_margin_db =
            finite_or(cfg.noise_margin_db, d.noise_margin_db).clamp(0.0, MAX_MARGIN_DB);
        cfg.noise_floor_init_dbfs = finite_or(cfg.noise_floor_init_dbfs, d.noise_floor_init_dbfs)
            .clamp(NOISE_FLOOR_MIN_DB, NOISE_FLOOR_MAX_DB);
        cfg.agc_target_rms_dbfs =
            finite_or(cfg.agc_target_rms_dbfs, d.agc_target_rms_dbfs).min(-1.0);
        cfg.agc_max_gain_db = finite_or(cfg.agc_max_gain_db, d.agc_max_gain_db).clamp(0.0, 36.0);
        cfg.agc_attack = finite_or(cfg.agc_attack, d.agc_attack).clamp(0.0, 1.0);
        cfg.agc_release = finite_or(cfg.agc_release, d.agc_release).clamp(0.0, 1.0);
        Self {
            noise_floor_db: cfg.noise_floor_init_dbfs,
            cfg,
            hang: 0,
            agc_gain: 1.0,
        }
    }

    /// Current tracked noise floor (dBFS).
    pub fn noise_floor_dbfs(&self) -> f32 {
        self.noise_floor_db
    }

    /// Absolute VAD floor used for the chrome noise-gate mark (UI only).
    pub fn vad_threshold_dbfs(&self) -> f32 {
        self.cfg.vad_threshold_dbfs
    }

    /// Forget the voice-activity hangover: the talk spurt ended abruptly because the audio was
    /// cut (mute, mic test, closed gate), so the next frames must be judged on their own.
    /// Noise-floor and AGC state are kept (same microphone).
    pub fn end_speech(&mut self) {
        self.hang = 0;
    }

    /// Back to the state of [`SendPreprocessor::new`]: the audio now comes from a different
    /// source (another microphone or route), so its noise floor and gain are unknown.
    pub fn reset(&mut self) {
        self.noise_floor_db = self.cfg.noise_floor_init_dbfs;
        self.hang = 0;
        self.agc_gain = 1.0;
    }

    /// Process one mic frame in place. Frames without speech (outside hangover) are zeroed.
    pub fn process(&mut self, frame: &mut [f32]) -> VadDecision {
        // f64 accumulation: squares of huge-but-finite f32 samples cannot overflow to `Inf`.
        let mut sum_sq = 0.0f64;
        for s in frame.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
            sum_sq += f64::from(*s) * f64::from(*s);
        }
        let mean_sq = if frame.is_empty() {
            0.0
        } else {
            sum_sq / frame.len() as f64
        };
        let rms_db = if mean_sq > 0.0 {
            ((10.0 * mean_sq.log10()) as f32).clamp(FLOOR_DB, MAX_RMS_DB)
        } else {
            FLOOR_DB
        };

        let threshold = self
            .cfg
            .vad_threshold_dbfs
            .max(self.noise_floor_db + self.cfg.noise_margin_db);
        let voice_now = rms_db > threshold;
        if rms_db < self.noise_floor_db {
            self.noise_floor_db = rms_db.max(NOISE_FLOOR_MIN_DB);
        } else {
            // Idle frames follow the noise quickly; frames above threshold still creep the floor
            // up so stationary noise louder than `vad_threshold_dbfs` is eventually learned
            // (otherwise DTX would never engage). Capped so loud speech cannot mask itself.
            let rate = if voice_now {
                NOISE_RISE_DURING_VOICE
            } else {
                NOISE_RISE
            };
            self.noise_floor_db = (self.noise_floor_db + (rms_db - self.noise_floor_db) * rate)
                .min(NOISE_FLOOR_MAX_DB);
        }

        if voice_now {
            self.hang = self.cfg.hangover_frames;
        }
        let speaking = voice_now || self.hang > 0;
        if !voice_now && self.hang > 0 {
            self.hang -= 1;
        }

        if !speaking {
            frame.fill(0.0);
            return VadDecision {
                speaking: false,
                transmit: !self.cfg.dtx_enabled,
                rms_dbfs: rms_db,
            };
        }

        if self.cfg.agc_enabled {
            let prev = self.agc_gain;
            if voice_now {
                let max_gain = 10f32.powf(self.cfg.agc_max_gain_db / 20.0);
                let target = 10f32.powf(self.cfg.agc_target_rms_dbfs / 20.0);
                let rms = (mean_sq.sqrt() as f32).clamp(1.0e-9, 1.0e9);
                let desired = (target / rms).clamp(0.05, max_gain);
                let k = if desired < prev {
                    self.cfg.agc_attack
                } else {
                    self.cfg.agc_release
                };
                self.agc_gain = prev + (desired - prev) * k;
            }
            let n = frame.len().max(1) as f32;
            let step = (self.agc_gain - prev) / n;
            let mut g = prev;
            for s in frame.iter_mut() {
                g += step;
                *s = (*s * g).clamp(-1.0, 1.0);
            }
        }

        VadDecision {
            speaking: true,
            transmit: true,
            rms_dbfs: rms_db,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 960;

    /// Deterministic noise in `[-amp, amp]` (LCG).
    fn noise(seed: &mut u32, amp: f32) -> Vec<f32> {
        (0..N)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * amp
            })
            .collect()
    }

    fn tone(amp: f32) -> Vec<f32> {
        (0..N)
            .map(|i| amp * (i as f32 * 0.13).sin() + amp * 0.3 * (i as f32 * 0.41).sin())
            .collect()
    }

    #[test]
    fn background_noise_is_not_transmitted() {
        let mut p = SendPreprocessor::new(SendConfig::default());
        let mut seed = 1;
        for _ in 0..200 {
            let mut f = noise(&mut seed, 0.002); // ≈ -58 dBFS peak
            let d = p.process(&mut f);
            assert!(!d.speaking && !d.transmit);
            assert!(f.iter().all(|s| *s == 0.0));
        }
    }

    #[test]
    fn stationary_noise_above_absolute_threshold_is_learned_then_not_transmitted() {
        let mut p = SendPreprocessor::new(SendConfig::default());
        let mut seed = 11;
        let mut early_sent = 0;
        let mut late_sent = 0;
        for i in 0..6000 {
            // Uniform amplitude 0.0097 → ≈ -45 dBFS RMS: above the -50 dBFS absolute gate.
            let mut f = noise(&mut seed, 0.0097);
            let d = p.process(&mut f);
            if i < 50 && d.transmit {
                early_sent += 1;
            }
            if i >= 5000 && d.transmit {
                late_sent += 1;
            }
        }
        assert!(
            early_sent > 0,
            "noise above the gate is initially treated as voice"
        );
        assert_eq!(late_sent, 0, "floor must have learned the stationary noise");
        // Speech on top of that learned noise is still detected.
        let mut f = tone(0.1);
        assert!(p.process(&mut f).speaking);
    }

    #[test]
    fn continuous_speech_never_masks_itself() {
        // ≈ -20 dBFS RMS, uninterrupted for 4 min (12 000 frames): the floor creeps up but is
        // capped, so every frame must stay speech.
        let mut p = SendPreprocessor::new(SendConfig::default());
        for i in 0..12_000 {
            let mut f = tone(0.1);
            let d = p.process(&mut f);
            assert!(d.speaking && d.transmit, "speech lost at frame {i}");
        }
        assert!(p.noise_floor_dbfs() <= -40.0);
    }

    #[test]
    fn digital_silence_is_not_transmitted() {
        let mut p = SendPreprocessor::new(SendConfig::default());
        let mut f = vec![0.0; N];
        let d = p.process(&mut f);
        assert!(!d.transmit);
        assert_eq!(d.rms_dbfs, -120.0);
    }

    #[test]
    fn speech_sets_speaking_and_transmits() {
        let mut p = SendPreprocessor::new(SendConfig::default());
        let mut seed = 7;
        for _ in 0..20 {
            let mut f = noise(&mut seed, 0.002);
            p.process(&mut f);
        }
        let mut f = tone(0.1);
        let d = p.process(&mut f);
        assert!(d.speaking && d.transmit);
        assert!(f.iter().any(|s| s.abs() > 0.01));
    }

    #[test]
    fn hangover_then_dtx() {
        let cfg = SendConfig {
            hangover_frames: 3,
            ..SendConfig::default()
        };
        let mut p = SendPreprocessor::new(cfg);
        let mut f = tone(0.1);
        assert!(p.process(&mut f).transmit);
        let mut seed = 3;
        let mut sent = 0;
        for _ in 0..10 {
            let mut f = noise(&mut seed, 0.001);
            if p.process(&mut f).transmit {
                sent += 1;
            }
        }
        assert_eq!(sent, 3);
    }

    #[test]
    fn end_speech_and_reset_drop_the_hangover() {
        let cfg = SendConfig {
            hangover_frames: 5,
            ..SendConfig::default()
        };
        for full_reset in [false, true] {
            let mut p = SendPreprocessor::new(cfg);
            let mut f = tone(0.1);
            assert!(p.process(&mut f).transmit);
            if full_reset {
                p.reset();
            } else {
                p.end_speech();
            }
            let mut seed = 5;
            let mut f = noise(&mut seed, 0.001);
            let d = p.process(&mut f);
            assert!(
                !d.transmit && !d.speaking,
                "no hangover after the audio was cut"
            );
        }
        let mut p = SendPreprocessor::new(cfg);
        let init = p.noise_floor_dbfs();
        let mut seed = 9;
        for _ in 0..200 {
            let mut f = noise(&mut seed, 0.01);
            p.process(&mut f);
        }
        p.reset();
        assert_eq!(p.noise_floor_dbfs(), init);
    }

    #[test]
    fn dtx_disabled_always_transmits_zeroed_frames() {
        let cfg = SendConfig {
            dtx_enabled: false,
            ..SendConfig::default()
        };
        let mut p = SendPreprocessor::new(cfg);
        let mut f = vec![0.0; N];
        let d = p.process(&mut f);
        assert!(d.transmit && !d.speaking);
    }

    #[test]
    fn agc_moves_loud_input_toward_target_and_clamps() {
        let mut p = SendPreprocessor::new(SendConfig::default());
        let mut last = 0.0;
        for _ in 0..30 {
            let mut f = tone(0.9);
            p.process(&mut f);
            assert!(f.iter().all(|s| s.abs() <= 1.0));
            last = f.iter().map(|s| s * s).sum::<f32>() / N as f32;
        }
        let rms_db = 10.0 * last.log10();
        assert!(
            rms_db < -10.0,
            "AGC should pull loud speech down, got {rms_db}"
        );
    }

    #[test]
    fn huge_finite_input_keeps_state_finite() {
        let mut p = SendPreprocessor::new(SendConfig {
            vad_threshold_dbfs: f32::INFINITY,
            noise_margin_db: 1.0e30,
            ..SendConfig::default()
        });
        for _ in 0..10 {
            let mut f = vec![1.0e20; N];
            let d = p.process(&mut f);
            assert!(d.rms_dbfs.is_finite());
            assert!(f.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            assert!(p.noise_floor_dbfs().is_finite());
        }
        // Recovers: normal speech is still detected afterwards.
        let mut speech = SendPreprocessor::new(SendConfig::default());
        let mut f = vec![1.0e20; N];
        speech.process(&mut f);
        let mut f = tone(0.1);
        assert!(speech.process(&mut f).transmit);
    }

    #[test]
    fn nonfinite_input_is_zeroed() {
        let mut p = SendPreprocessor::new(SendConfig::default());
        let mut f = vec![f32::NAN; N];
        f[0] = f32::INFINITY;
        let d = p.process(&mut f);
        assert!(!d.transmit);
        assert!(f.iter().all(|s| s.is_finite()));
    }
}
