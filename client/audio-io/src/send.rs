//! Send path: one 20 ms mic frame → VAD / DTX decision → Opus payload.
//!
//! # Guarantees
//! - Frames are **suppressed before any analysis or encoding** when the mic is muted, the mic test
//!   (local loopback) is active, or the [`TransmitGate`](crate::gate::TransmitGate) is closed. The
//!   microphone samples of a suppressed frame are never copied, so they cannot reach the network
//!   sender or the report ring through this module.
//! - `capture_tick` advances once per call regardless of outcome (DTX / mute / suppression leave a
//!   tick gap); `seq` advances **only** for frames that were actually encoded (x0149).
//! - VAD non-speech frames (DTX) are not encoded.
//! - No per-frame heap allocation; encode time is recorded for the latency instrument.
//!
//! # Non-guarantees
//! - Wire sealing / signing and transport (x0151); `seq` / `capture_tick` are plain counters
//!   starting at 0 for a new stream (the caller creates a new sender for a new session key).
//! - Speaker-indicator semantics beyond the VAD flag.

use std::time::Instant;

use alchemy_audio_core::pitch::estimate_pitch_meter_pct;
use alchemy_audio_core::send::{SendConfig, SendPreprocessor};
use alchemy_audio_core::speaking::pcm_rms_dbfs;

use crate::codec::{EncoderConfig, OpusEncoder};
use crate::error::CodecError;
use crate::gate::BlockReason;
use crate::latency::DurationStat;
use crate::{FRAME_SAMPLES, SAMPLE_RATE};

/// Map mic RMS / VAD threshold (dBFS) onto a 0..=100 chrome meter mark.
///
/// `-60 dBFS` → 0, `0 dBFS` → 100. Values outside the range clamp.
pub fn dbfs_to_meter_pct(dbfs: f32) -> u8 {
    let db = if dbfs.is_finite() { dbfs } else { -120.0 };
    let t = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    (t * 100.0).round() as u8
}

/// Why a frame was not processed at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressReason {
    Muted,
    /// Mic test: the frame is looped back locally and must not be sent.
    MicTest,
    GateClosed(BlockReason),
}

/// Per-frame control, owned by the caller (UI state + [`crate::gate::TransmitGate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendControl {
    pub muted: bool,
    pub mic_test: bool,
    /// `None` when the gate is open, otherwise the reason it is closed.
    pub gate_closed: Option<BlockReason>,
}

impl SendControl {
    /// Not muted, no mic test, gate open.
    pub const OPEN: Self = Self {
        muted: false,
        mic_test: false,
        gate_closed: None,
    };

    fn suppression(&self) -> Option<SuppressReason> {
        if self.muted {
            Some(SuppressReason::Muted)
        } else if self.mic_test {
            Some(SuppressReason::MicTest)
        } else {
            self.gate_closed.map(SuppressReason::GateClosed)
        }
    }
}

/// Result of one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// `payload[..len]` is an Opus frame to seal and send.
    Encoded {
        seq: u64,
        capture_tick: u64,
        len: usize,
        speaking: bool,
    },
    /// No speech (DTX): nothing to send; `capture_tick` still advanced.
    Dtx { capture_tick: u64 },
    Suppressed {
        capture_tick: u64,
        reason: SuppressReason,
    },
}

/// Mic → Opus for one local stream.
pub struct VoiceSender {
    pre: SendPreprocessor,
    enc: OpusEncoder,
    frame: Vec<f32>,
    next_seq: u64,
    next_tick: u64,
    encode_timing: DurationStat,
    /// The previous call was suppressed (mute / mic test / closed gate).
    was_suppressed: bool,
    /// Last raw-mic level for the chrome meter (`0..=100`), updated outside the send suppress path.
    last_input_level_pct: u8,
    /// Last raw-mic pitch estimate for the chrome waveform (`0..=100`).
    last_input_pitch_pct: u8,
    /// Noise-gate mark (`0..=100`) from [`SendPreprocessor::vad_threshold_dbfs`].
    gate_mark_pct: u8,
}

impl std::fmt::Debug for VoiceSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceSender")
            .field("next_seq", &self.next_seq)
            .field("next_tick", &self.next_tick)
            .finish_non_exhaustive()
    }
}

impl VoiceSender {
    pub fn new(send: SendConfig, enc: EncoderConfig) -> Result<Self, CodecError> {
        let pre = SendPreprocessor::new(send);
        let gate_mark_pct = dbfs_to_meter_pct(pre.vad_threshold_dbfs());
        Ok(Self {
            pre,
            enc: OpusEncoder::new(enc)?,
            frame: vec![0.0; FRAME_SAMPLES],
            next_seq: 0,
            next_tick: 0,
            encode_timing: DurationStat::default(),
            was_suppressed: false,
            last_input_level_pct: 0,
            last_input_pitch_pct: 0,
            gate_mark_pct,
        })
    }

    /// Chrome input meter: `(level_pct, gate_mark_pct)`, each `0..=100`.
    ///
    /// Pitch is separate ([`Self::input_pitch_pct`]) to match `VoiceControl`.
    pub fn input_meter_pct(&self) -> (u8, u8) {
        (self.last_input_level_pct, self.gate_mark_pct)
    }

    /// Chrome pitch estimate (`0..=100`).
    pub fn input_pitch_pct(&self) -> u8 {
        self.last_input_pitch_pct
    }

    /// Update the chrome meter from a raw mic frame. Does not encode or affect suppression.
    ///
    /// Called by [`crate::engine::VoiceIo::process_capture`] so the level / pitch are visible
    /// even while muted (the send path still never copies suppressed samples into the
    /// preprocessor). Pitch ACF runs every 20 ms chrome frame; energy gate inside
    /// `estimate_pitch_meter_pct` short-circuits silence.
    pub fn update_input_meter(&mut self, mic: &[f32]) {
        if mic.len() == FRAME_SAMPLES {
            self.last_input_level_pct = dbfs_to_meter_pct(pcm_rms_dbfs(mic));
            self.last_input_pitch_pct = estimate_pitch_meter_pct(mic, SAMPLE_RATE);
        }
        self.gate_mark_pct = dbfs_to_meter_pct(self.pre.vad_threshold_dbfs());
    }

    /// Wall time spent in Opus encode, for the latency instrument.
    pub fn encode_timing(&self) -> DurationStat {
        self.encode_timing
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn next_capture_tick(&self) -> u64 {
        self.next_tick
    }

    /// The audio feeding this sender was cut or interrupted (same microphone): drop the VAD
    /// hangover and all encoder history. `seq` / `capture_tick` continue; noise floor and AGC are
    /// kept. Called automatically when the sender enters suppression and by
    /// [`crate::engine::VoiceIo::process_capture`] at every cut (approval, mic-test toggle,
    /// unmute, route change); call it yourself if you drive [`process`](Self::process) with
    /// frames that skipped audio.
    pub fn end_talk_spurt(&mut self) -> Result<(), CodecError> {
        self.pre.end_speech();
        self.enc.reset()
    }

    /// The audio now comes from a different source (other microphone, route change, new
    /// backend): additionally forget the learned noise floor and AGC gain.
    pub fn reset_source(&mut self) -> Result<(), CodecError> {
        self.pre.reset();
        self.enc.reset()
    }

    /// Process one mic frame. `payload` receives the Opus bytes on [`SendOutcome::Encoded`].
    ///
    /// On a codec error the tick is consumed and `seq` is not (nothing was sent).
    pub fn process(
        &mut self,
        mic: &[f32],
        ctl: SendControl,
        payload: &mut [u8],
    ) -> Result<SendOutcome, CodecError> {
        let capture_tick = self.next_tick;
        self.next_tick += 1;

        if let Some(reason) = ctl.suppression() {
            // Entering suppression ends the talk spurt: nothing captured before the cut (VAD
            // hangover, encoder look-ahead samples, LBRR redundancy) may leak into whatever is
            // sent after it ends.
            if !self.was_suppressed {
                self.end_talk_spurt()?;
                self.was_suppressed = true;
            }
            return Ok(SendOutcome::Suppressed {
                capture_tick,
                reason,
            });
        }
        self.was_suppressed = false;
        if mic.len() != FRAME_SAMPLES {
            return Err(CodecError::WrongFrameLen { got: mic.len() });
        }
        self.frame.copy_from_slice(mic);
        let vad = self.pre.process(&mut self.frame);
        if !vad.transmit {
            return Ok(SendOutcome::Dtx { capture_tick });
        }
        let t0 = Instant::now();
        let encoded = self.enc.encode(&self.frame, payload);
        self.encode_timing.record(t0.elapsed());
        let len = encoded?;
        let seq = self.next_seq;
        self.next_seq += 1;
        Ok(SendOutcome::Encoded {
            seq,
            capture_tick,
            len,
            speaking: vad.speaking,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::test_signal::voiced_frame;
    use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

    fn sender() -> VoiceSender {
        VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap()
    }

    fn loud(k: usize) -> Vec<f32> {
        voiced_frame(k).iter().map(|v| v * 1.5).collect()
    }

    #[test]
    fn dbfs_to_meter_pct_maps_the_chrome_scale() {
        assert_eq!(dbfs_to_meter_pct(-60.0), 0);
        assert_eq!(dbfs_to_meter_pct(0.0), 100);
        assert_eq!(dbfs_to_meter_pct(-120.0), 0);
        assert_eq!(dbfs_to_meter_pct(f32::NAN), 0);
        // Default SendConfig vad_threshold_dbfs = -50 → ≈17 on the -60..=0 scale.
        assert_eq!(dbfs_to_meter_pct(-50.0), 17);
    }

    #[test]
    fn update_input_meter_publishes_pitch_for_a_tone() {
        let mut s = sender();
        let sr = SAMPLE_RATE;
        let hz = 220.0f32;
        let w = std::f32::consts::TAU * hz / sr as f32;
        let pcm: Vec<f32> = (0..FRAME_SAMPLES)
            .map(|i| 0.3 * (w * i as f32).sin())
            .collect();
        s.update_input_meter(&pcm);
        let (level, _gate) = s.input_meter_pct();
        let pitch = s.input_pitch_pct();
        assert!(level > 0, "level={level}");
        assert!(
            (pitch as i16 - 40).abs() <= 8,
            "expected ~40% for 220 Hz, got {pitch}"
        );
    }

    #[test]
    fn speech_is_encoded_with_monotonic_seq_and_tick() {
        let mut s = sender();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        for k in 0..5u64 {
            match s
                .process(&loud(k as usize), SendControl::OPEN, &mut buf)
                .unwrap()
            {
                SendOutcome::Encoded {
                    seq,
                    capture_tick,
                    len,
                    speaking,
                } => {
                    assert_eq!((seq, capture_tick), (k, k));
                    assert!(len > 1 && speaking);
                }
                other => panic!("expected Encoded, got {other:?}"),
            }
        }
        assert_eq!(s.encode_timing().count(), 5);
    }

    #[test]
    fn silence_is_dtx_and_consumes_a_tick_but_not_a_seq() {
        let mut s = sender();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let silence = vec![0.0; FRAME_SAMPLES];
        for k in 0..3 {
            assert_eq!(
                s.process(&silence, SendControl::OPEN, &mut buf).unwrap(),
                SendOutcome::Dtx { capture_tick: k }
            );
        }
        let out = s.process(&loud(0), SendControl::OPEN, &mut buf).unwrap();
        assert!(matches!(
            out,
            SendOutcome::Encoded {
                seq: 0,
                capture_tick: 3,
                ..
            }
        ));
        assert_eq!(s.encode_timing().count(), 1, "DTX frames are never encoded");
    }

    #[test]
    fn mute_mic_test_and_closed_gate_never_reach_the_encoder() {
        let mut s = sender();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let speech = loud(0);
        let cases = [
            (
                SendControl {
                    muted: true,
                    ..SendControl::OPEN
                },
                SuppressReason::Muted,
            ),
            (
                SendControl {
                    mic_test: true,
                    ..SendControl::OPEN
                },
                SuppressReason::MicTest,
            ),
            (
                SendControl {
                    gate_closed: Some(BlockReason::InputDeviceLost),
                    ..SendControl::OPEN
                },
                SuppressReason::GateClosed(BlockReason::InputDeviceLost),
            ),
        ];
        for (ctl, want) in cases {
            for _ in 0..3 {
                let out = s.process(&speech, ctl, &mut buf).unwrap();
                assert!(matches!(out, SendOutcome::Suppressed { reason, .. } if reason == want));
            }
        }
        assert_eq!(s.encode_timing().count(), 0);
        assert_eq!(s.next_seq(), 0, "suppressed frames consume no seq");
        assert_eq!(s.next_capture_tick(), 9, "but every frame consumes a tick");
        assert!(buf.iter().all(|b| *b == 0), "payload buffer untouched");
    }

    #[test]
    fn suppression_ends_the_talk_spurt_so_no_hangover_follows_it() {
        let mut s = sender();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        for k in 0..5 {
            assert!(matches!(
                s.process(&loud(k), SendControl::OPEN, &mut buf).unwrap(),
                SendOutcome::Encoded { .. }
            ));
        }
        let muted = SendControl {
            muted: true,
            ..SendControl::OPEN
        };
        s.process(&loud(5), muted, &mut buf).unwrap();
        // Back from the mute into silence: the VAD hangover of the cut-off speech is gone.
        let silence = vec![0.0; FRAME_SAMPLES];
        for _ in 0..12 {
            assert!(matches!(
                s.process(&silence, SendControl::OPEN, &mut buf).unwrap(),
                SendOutcome::Dtx { .. }
            ));
        }
        assert_eq!(s.encode_timing().count(), 5);
        // Explicit resets keep the stream counters.
        let (seq, tick) = (s.next_seq(), s.next_capture_tick());
        s.end_talk_spurt().unwrap();
        s.reset_source().unwrap();
        assert_eq!((s.next_seq(), s.next_capture_tick()), (seq, tick));
    }

    #[test]
    fn mute_takes_priority_over_other_reasons() {
        let ctl = SendControl {
            muted: true,
            mic_test: true,
            gate_closed: Some(BlockReason::NotYetApproved),
        };
        assert_eq!(ctl.suppression(), Some(SuppressReason::Muted));
    }

    #[test]
    fn wrong_length_is_an_error_but_still_consumes_the_tick() {
        let mut s = sender();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        assert!(s.process(&[0.0; 10], SendControl::OPEN, &mut buf).is_err());
        assert_eq!(s.next_capture_tick(), 1);
        assert_eq!(s.next_seq(), 0);
    }

    #[test]
    fn non_finite_mic_samples_are_zeroed_not_fatal() {
        let mut s = sender();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let mut mic = loud(0);
        mic[3] = f32::NAN;
        mic[4] = f32::INFINITY;
        assert!(matches!(
            s.process(&mic, SendControl::OPEN, &mut buf).unwrap(),
            SendOutcome::Encoded { .. }
        ));
    }
}
