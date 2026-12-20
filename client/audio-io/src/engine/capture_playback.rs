//! Transmit gate controls, capture pop / loopback / send processing, playback queue push, and
//! latency reporting for [`VoiceIo`].

use crate::backend::BackendKind;
use crate::error::CodecError;
use crate::gate::{BlockReason, GateState};
use crate::latency::IoLatency;
use crate::ring::RingProducer;
use crate::send::{SendControl, SendOutcome, VoiceSender};
use crate::{FRAME_SAMPLES, STEREO_FRAME_SAMPLES};

use super::lifecycle::{ApproveError, VoiceIo};

impl VoiceIo {
    /// Discard all microphone audio queued for the voice thread.
    ///
    /// Called automatically whenever the *meaning* of queued audio changes (transmit approval,
    /// mic test on / off, unmute after a pumped mute, route change). Call it yourself when you
    /// unmute after having stopped calling [`process_capture`](Self::process_capture) while
    /// muted: audio captured during the mute must never be sent.
    ///
    /// The next [`process_capture`](Self::process_capture) also ends the sender's talk spurt
    /// (VAD hangover, encoder history), so nothing from before the cut is encoded afterwards.
    pub fn reset_capture(&mut self) {
        if let Some(ring) = self.input.as_mut() {
            ring.discard_all();
        }
        self.spurt_reset = true;
    }

    /// Explicit user approval to transmit. Refused without an active, real input stream.
    pub fn approve_transmit(&mut self) -> Result<(), ApproveError> {
        if self.backend.kind() == BackendKind::Null {
            return Err(ApproveError::NoInputDevice);
        }
        if !self.input_state.is_active() {
            return Err(ApproveError::InputUnavailable(self.input_state.clone()));
        }
        // Whatever was captured while the gate was closed must not be sent after approval.
        self.reset_capture();
        self.gate.approve();
        Ok(())
    }

    /// Close the transmit gate after a Relay / transport loss (x0154 Phase 2b).
    ///
    /// Queued microphone audio is discarded so a later reconnect cannot flush it. The gate stays
    /// closed until [`Self::approve_transmit`] — never reopens by itself.
    pub fn revoke_transmit(&mut self, reason: BlockReason) {
        self.gate.block(reason);
        self.reset_capture();
    }

    /// Mic test: loop the microphone back to the local speakers (never sent).
    ///
    /// Switching it on or off discards queued microphone audio, so test audio is never encoded
    /// after the test ends.
    pub fn set_mic_test(&mut self, on: bool) {
        if self.mic_test != on {
            self.reset_capture();
        }
        self.mic_test = on;
    }

    pub fn mic_test(&self) -> bool {
        self.mic_test
    }

    /// Current send control for `muted`.
    pub fn send_control(&self, muted: bool) -> SendControl {
        SendControl {
            muted,
            mic_test: self.mic_test,
            gate_closed: match self.gate.state() {
                GateState::Open => None,
                GateState::Closed(r) => Some(r),
            },
        }
    }

    /// Pop one 20 ms mic frame into `out` (960 samples). Discards audio older than the backlog
    /// limit first, so a stalled voice thread never plays stale microphone audio.
    ///
    /// Pending asynchronous faults are applied first, so a frame is never handed out after a
    /// loss / denial / route change that the gate has not yet reacted to.
    ///
    /// For feeding a [`VoiceSender`] use [`process_capture`](Self::process_capture): only it
    /// applies the sender resets that belong to discarded audio and source changes. A caller
    /// driving [`VoiceSender::process`] itself must call
    /// [`VoiceSender::end_talk_spurt`] / [`VoiceSender::reset_source`] at those moments.
    pub fn pop_capture_frame(&mut self, out: &mut [f32]) -> bool {
        self.absorb(false);
        self.pop_capture_inner(out)
    }

    fn pop_capture_inner(&mut self, out: &mut [f32]) -> bool {
        let Some(ring) = self.input.as_mut() else {
            return false;
        };
        if out.len() != FRAME_SAMPLES {
            return false;
        }
        let keep = self
            .cfg
            .capture_backlog_frames
            .saturating_add(1)
            .saturating_mul(FRAME_SAMPLES);
        let len = ring.len();
        if len > keep {
            let drop_frames = (len - keep) / FRAME_SAMPLES;
            if drop_frames > 0 {
                ring.discard(drop_frames * FRAME_SAMPLES);
                self.counters.capture_frames_trimmed += drop_frames as u64;
            }
        }
        ring.pop_exact(out)
    }

    /// Retract mixed audio that is queued for the speakers but not yet taken by the device
    /// (replaced by silence; the queue length and timing are unchanged). Samples the OS already
    /// holds cannot be retracted. Returns the samples that were still queued.
    pub fn silence_playback(&mut self) -> usize {
        self.output.as_mut().map_or(0, RingProducer::silence_queued)
    }

    /// Queue one mixed stereo frame (`left` / `right`, 960 samples each) for the speakers.
    /// Returns `false` when there is no output or the device queue is full (frame dropped).
    pub fn play_stereo(&mut self, left: &[f32], right: &[f32]) -> bool {
        if left.len() != FRAME_SAMPLES || right.len() != FRAME_SAMPLES {
            return false;
        }
        let Some(ring) = self.output.as_mut() else {
            return false;
        };
        let queue_limit = self
            .cfg
            .playback_queue_frames
            .max(1)
            .saturating_mul(STEREO_FRAME_SAMPLES);
        if ring.len() >= queue_limit {
            self.counters.playback_frames_dropped += 1;
            return false;
        }
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            self.interleaved[2 * i] = *l;
            self.interleaved[2 * i + 1] = *r;
        }
        if ring.try_push_all(&self.interleaved) {
            true
        } else {
            self.counters.playback_frames_dropped += 1;
            false
        }
    }

    /// One capture step: pop a mic frame, loop it back when the mic test is on, and run the
    /// sender. `None` when no frame was available.
    pub fn process_capture(
        &mut self,
        sender: &mut VoiceSender,
        muted: bool,
        payload: &mut [u8],
    ) -> Result<Option<SendOutcome>, CodecError> {
        // An asynchronous fault (loss, denial, route change) must close the gate *before* this
        // frame is judged, not at the next `service()` tick.
        self.absorb(false);
        // Audio queued while muted is stale once the mute ends.
        if self.was_muted && !muted {
            self.reset_capture();
        }
        self.was_muted = muted;
        // Discarded audio / a new source: the sender must not carry its VAD hangover, encoder
        // look-ahead or LBRR redundancy across the cut.
        // The flags are cleared only after the reset succeeded, so a failure is retried.
        if self.source_reset {
            sender.reset_source()?;
            self.source_reset = false;
            self.spurt_reset = false;
        } else if self.spurt_reset {
            sender.end_talk_spurt()?;
            self.spurt_reset = false;
        }
        let mut mic = std::mem::take(&mut self.mic);
        let got = self.pop_capture_inner(&mut mic);
        let result = if got {
            // Meter uses raw PCM only (never enters the send preprocessor while suppressed).
            sender.update_input_meter(&mic);
            if self.mic_test && !muted {
                self.loopback(&mic);
            }
            let ctl = self.send_control(muted);
            sender.process(&mic, ctl, payload).map(Some)
        } else {
            Ok(None)
        };
        self.mic = mic;
        result
    }

    fn loopback(&mut self, mic: &[f32]) {
        self.left.copy_from_slice(mic);
        self.right.copy_from_slice(mic);
        self.limiter.process_stereo(&mut self.left, &mut self.right);
        let (l, r) = (
            std::mem::take(&mut self.left),
            std::mem::take(&mut self.right),
        );
        if self.play_stereo(&l, &r) {
            self.counters.loopback_frames += 1;
        }
        self.left = l;
        self.right = r;
    }

    /// Device and queue latency components for [`crate::latency::LatencyReport::compose`].
    pub fn io_latency(&self) -> IoLatency {
        let (input_device_ms, output_device_ms) = self.backend.device_latency_ms();
        let samples_ms = |samples: usize, per_frame: usize| {
            samples as f32 / per_frame as f32 * crate::FRAME_MS / FRAME_SAMPLES as f32
        };
        IoLatency {
            input_device_ms,
            output_device_ms,
            input_queue_ms: self.input.as_ref().map_or(0.0, |r| samples_ms(r.len(), 1)),
            output_queue_ms: self.output.as_ref().map_or(0.0, |r| samples_ms(r.len(), 2)),
        }
    }
}
