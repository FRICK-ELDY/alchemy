//! Voice send path: mic frame → Opus (VAD / DTX) → Ed25519 → Room-key AEAD → sink (x0151).
//!
//! Guarantees:
//! - Nothing is encoded, signed or published while the microphone is muted, the mic test is
//!   active, the transmit gate is closed, or the voice path is not armed (all enforced by
//!   `audio-io` suppression before any analysis; this module passes `muted = true` when
//!   unarmed).
//! - DTX: non-speech frames are never published (`seq` only advances for sent frames).
//! - Frames are sealed with the **live** Room key / epoch of the [`VoiceSession`] they were
//!   signed under (`AeadKind::Audio`); a generation change between sign and publish drops the
//!   frame instead of sending it under a stale key.
//! - [`TxPath::reset`] (generation change, key rotation, reconnect) discards the open checkpoint
//!   span and starts a fresh `VoiceSender` (`seq` / `capture_tick` from 0 under the new stream
//!   identity); unsent audio is never carried over.
//! - Sent frames / checkpoints are mirrored into the report ring (`Origin::Sent`) only after the
//!   sink accepted them.
//! - Steady-state send reuses its buffers (the sink itself may allocate, e.g. Zenoh).
//!
//! Non-guarantees: delivery (`CongestionControl::Drop`, no retransmit), that a peer's Presence
//! already carries the current `session_pub` (until it does, peers drop our frames), and
//! checkpoint delivery.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alchemy_audio_core::send::SendConfig;
use alchemy_audio_io::codec::EncoderConfig;
use alchemy_audio_io::engine::VoiceIo;
use alchemy_audio_io::error::CodecError;
use alchemy_audio_io::send::{SendOutcome, VoiceSender};
use alchemy_protocol::audio_wire::{AudioSpanDigest, AudioStreamCtx};
use alchemy_protocol::decode_limits::{
    MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_FRAME_BYTES, MAX_AUDIO_PAYLOAD_BYTES,
};
use alchemy_protocol::wire_aead::{self, AeadKind, AEAD_OVERHEAD};
use alchemy_protocol::wire_crypto::SIGNATURE_LENGTH;
use alchemy_protocol::{AudioCheckpoint, AudioCodec, AudioFrame, Message};
use alchemy_voice_clip::Origin;

use crate::audio_env::{with_current_ring, RingStamp, VoiceEnv, VoiceFingerprint, VoiceSession};

/// Wall-clock milliseconds for `AudioFrame.timestamp_ms` (informational; receivers order by seq).
fn client_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A checkpoint closes after this long (or at the frame ceiling), whichever comes first.
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(1);
/// Soft frame ceiling per checkpoint span (hard ceiling: `MAX_AUDIO_CHECKPOINT_FRAMES`).
const CHECKPOINT_MAX_FRAMES: u32 = 100;
const _: () = assert!(CHECKPOINT_MAX_FRAMES <= MAX_AUDIO_CHECKPOINT_FRAMES);

/// Why a `put` failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SinkError {
    /// The transport is gone for good (session closed): stop the voice thread.
    Closed,
    /// Transient failure; the frame is lost (no retransmit).
    Failed,
}

/// Where sealed envelopes go (Zenoh publisher in production).
pub(crate) trait AudioSink {
    fn put(&mut self, envelope: &[u8]) -> Result<(), SinkError>;
}

/// Counters since the last [`TxPath::take_stats`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TxStats {
    pub(crate) frames_sent: u64,
    pub(crate) checkpoints_sent: u64,
    pub(crate) dtx_frames: u64,
    pub(crate) suppressed_frames: u64,
    pub(crate) sign_failed: u64,
    pub(crate) seal_failed: u64,
    pub(crate) stale_dropped: u64,
    pub(crate) sink_failed: u64,
    pub(crate) codec_errors: u64,
}

/// Result of one [`TxPath::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TxStep {
    Continue,
    /// The sink reported [`SinkError::Closed`].
    Closed,
    /// A live put failed: mic was reset; the voice tick must also close the transmit gate.
    RelayLost,
}

pub(crate) struct TxPath {
    sender: VoiceSender,
    span: AudioSpanDigest,
    span_started: Option<Instant>,
    frame: AudioFrame,
    plain: Vec<u8>,
    sealed: Vec<u8>,
    payload: [u8; MAX_AUDIO_PAYLOAD_BYTES],
    session: Option<std::sync::Arc<VoiceSession>>,
    fp: Option<VoiceFingerprint>,
    /// Lifecycle seen at the start of the current step (stamps report-ring writes).
    lifecycle: u64,
    stats: TxStats,
}

fn new_sender() -> Result<VoiceSender, CodecError> {
    VoiceSender::new(SendConfig::default(), EncoderConfig::default())
}

impl TxPath {
    pub(crate) fn new() -> Result<Self, CodecError> {
        Ok(Self {
            sender: new_sender()?,
            span: AudioSpanDigest::new(),
            span_started: None,
            frame: AudioFrame {
                payload: Vec::with_capacity(MAX_AUDIO_PAYLOAD_BYTES),
                sig: Vec::with_capacity(SIGNATURE_LENGTH),
                ..AudioFrame::default()
            },
            plain: Vec::with_capacity(MAX_AUDIO_FRAME_BYTES),
            sealed: Vec::with_capacity(MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD),
            payload: [0; MAX_AUDIO_PAYLOAD_BYTES],
            session: None,
            fp: None,
            lifecycle: 0,
            stats: TxStats::default(),
        })
    }

    pub(crate) fn take_stats(&mut self) -> TxStats {
        std::mem::take(&mut self.stats)
    }

    /// Discard everything tied to the previous stream identity.
    fn reset(&mut self) -> Result<(), CodecError> {
        self.sender = new_sender()?;
        self.span.reset();
        self.span_started = None;
        Ok(())
    }

    /// Follow the fingerprint: any change drops the open span and the encoder state.
    fn sync(&mut self, io: &mut VoiceIo, env: &dyn VoiceEnv) {
        let fp = env.fingerprint();
        if self.fp == Some(fp) {
            return;
        }
        self.session = None;
        self.fp = None;
        // Microphone audio captured under the previous stream identity must not be sent under the
        // new one (the unmute boundary alone does not cover an armed → armed switch).
        io.reset_capture();
        if self.reset().is_err() {
            // Keep `fp` unset so the next tick retries; nothing is sent meanwhile.
            self.stats.codec_errors += 1;
            return;
        }
        if fp.armed {
            if let Some(s) = env.session().filter(|s| s.fp == fp) {
                self.session = Some(s);
                self.fp = Some(fp);
            }
        } else {
            self.fp = Some(fp);
        }
    }

    /// One 20 ms tick: capture → (maybe) send, plus the 1 s checkpoint timer.
    pub(crate) fn step(
        &mut self,
        io: &mut VoiceIo,
        env: &dyn VoiceEnv,
        sink: &mut dyn AudioSink,
        now: Instant,
    ) -> TxStep {
        self.lifecycle = env.control().lifecycle();
        self.sync(io, env);
        let session = self.session.clone();
        let muted = session.is_none() || env.control().mic_muted();

        let mut local_speaking = false;
        match io.process_capture(&mut self.sender, muted, &mut self.payload) {
            Ok(Some(SendOutcome::Encoded {
                seq,
                capture_tick,
                len,
                speaking,
            })) => {
                local_speaking = speaking;
                if let Some(s) = session.as_deref() {
                    match self.send_frame(env, sink, s, seq, capture_tick, len, now) {
                        TxStep::Continue => {}
                        other => {
                            let (lvl, gate) = self.sender.input_meter_pct();
                            env.control().publish_input_meter(
                                lvl,
                                gate,
                                self.sender.input_pitch_pct(),
                            );
                            env.control().set_local_speaking(local_speaking);
                            return other;
                        }
                    }
                }
            }
            Ok(Some(SendOutcome::Dtx { .. })) => self.stats.dtx_frames += 1,
            Ok(Some(SendOutcome::Suppressed { .. })) => self.stats.suppressed_frames += 1,
            Ok(None) => {}
            Err(_) => self.stats.codec_errors += 1,
        }
        // Meter follows raw capture even while muted (gate mark is visual-only).
        let (lvl, gate) = self.sender.input_meter_pct();
        env.control()
            .publish_input_meter(lvl, gate, self.sender.input_pitch_pct());
        // Even when muted / DTX, clear the indicator so chrome does not stick on "送信中".
        if muted {
            local_speaking = false;
        }
        env.control().set_local_speaking(local_speaking);

        if let (Some(s), Some(started)) = (session.as_deref(), self.span_started) {
            if now.saturating_duration_since(started) >= CHECKPOINT_INTERVAL {
                match self.flush_checkpoint(env, sink, s, now) {
                    TxStep::Continue => {}
                    other => return other,
                }
            }
        }
        TxStep::Continue
    }

    #[allow(clippy::too_many_arguments)]
    fn send_frame(
        &mut self,
        env: &dyn VoiceEnv,
        sink: &mut dyn AudioSink,
        s: &VoiceSession,
        seq: u64,
        capture_tick: u64,
        len: usize,
        now: Instant,
    ) -> TxStep {
        self.frame.seq = seq;
        self.frame.capture_tick = capture_tick;
        self.frame.timestamp_ms = client_time_ms();
        self.frame.codec = AudioCodec::Opus as i32;
        self.frame.payload.clear();
        self.frame.payload.extend_from_slice(&self.payload[..len]);
        if env.sign_frame(s, &mut self.frame).is_err() {
            self.stats.sign_failed += 1;
            return TxStep::Continue;
        }
        self.plain.clear();
        if self.frame.encode(&mut self.plain).is_err()
            || wire_aead::seal_into(
                &s.room_key[..],
                &s.room_id,
                s.epoch,
                AeadKind::Audio,
                &self.plain,
                &mut self.sealed,
            )
            .is_err()
        {
            self.stats.seal_failed += 1;
            return TxStep::Continue;
        }
        // The key may have rotated while we signed / sealed: never publish a stale stream.
        if Some(env.fingerprint()) != self.fp {
            self.stats.stale_dropped += 1;
            return TxStep::Continue;
        }
        match sink.put(&self.sealed) {
            Ok(()) => {}
            Err(SinkError::Closed) => return TxStep::Closed,
            Err(SinkError::Failed) => {
                self.stats.sink_failed += 1;
                // x0154 2b: never let an automatic reconnect resume a live mic.
                if !env.control().mic_muted() {
                    env.control().on_relay_lost();
                    return TxStep::RelayLost;
                }
                return TxStep::Continue;
            }
        }
        self.stats.frames_sent += 1;

        let ctx = AudioStreamCtx {
            room_id: &s.room_id,
            sender_sub: &s.local_sub,
            session_pub: &s.session_pub,
            epoch: s.epoch,
        };
        let stamp = RingStamp {
            lifecycle: self.lifecycle,
            fp: s.fp,
        };
        let _ = with_current_ring(env, &stamp, |ring| {
            ring.push_frame(Origin::Sent, &ctx, &self.frame.view(), now)
        });

        // A checkpoint covers a contiguous span of frames that were actually published.
        if let Some((_, last)) = self.span.span() {
            if seq != last.wrapping_add(1) {
                match self.flush_checkpoint(env, sink, s, now) {
                    TxStep::Continue => {}
                    other => return other,
                }
            }
        }
        let view = self.frame.view();
        if self.span.push_frame_view(&ctx, &view).is_err() {
            // Context or ordering mismatch: restart the span with this frame.
            self.span.reset();
            self.span_started = None;
            if self.span.push_frame_view(&ctx, &view).is_err() {
                return TxStep::Continue;
            }
        }
        self.span_started.get_or_insert(now);
        if self.span.count() >= CHECKPOINT_MAX_FRAMES {
            return self.flush_checkpoint(env, sink, s, now);
        }
        TxStep::Continue
    }

    fn flush_checkpoint(
        &mut self,
        env: &dyn VoiceEnv,
        sink: &mut dyn AudioSink,
        s: &VoiceSession,
        now: Instant,
    ) -> TxStep {
        let ckpt = self.span.to_checkpoint();
        self.span.reset();
        self.span_started = None;
        let Ok(mut ckpt) = ckpt else {
            return TxStep::Continue;
        };
        if env.sign_checkpoint(s, &mut ckpt).is_err() {
            self.stats.sign_failed += 1;
            return TxStep::Continue;
        }
        self.plain.clear();
        if ckpt.encode(&mut self.plain).is_err()
            || wire_aead::seal_into(
                &s.room_key[..],
                &s.room_id,
                s.epoch,
                AeadKind::AudioCheckpoint,
                &self.plain,
                &mut self.sealed,
            )
            .is_err()
        {
            self.stats.seal_failed += 1;
            return TxStep::Continue;
        }
        if Some(env.fingerprint()) != self.fp {
            self.stats.stale_dropped += 1;
            return TxStep::Continue;
        }
        match sink.put(&self.sealed) {
            Ok(()) => {}
            Err(SinkError::Closed) => return TxStep::Closed,
            Err(SinkError::Failed) => {
                self.stats.sink_failed += 1;
                if !env.control().mic_muted() {
                    env.control().on_relay_lost();
                    return TxStep::RelayLost;
                }
                return TxStep::Continue;
            }
        }
        self.stats.checkpoints_sent += 1;
        let ctx = AudioStreamCtx {
            room_id: &s.room_id,
            sender_sub: &s.local_sub,
            session_pub: &s.session_pub,
            epoch: s.epoch,
        };
        let stored: &AudioCheckpoint = &ckpt;
        let stamp = RingStamp {
            lifecycle: self.lifecycle,
            fp: s.fp,
        };
        let _ = with_current_ring(env, &stamp, |ring| {
            ring.push_checkpoint(Origin::Sent, &ctx, stored, now)
        });
        TxStep::Continue
    }
}

#[cfg(test)]
mod tests;
