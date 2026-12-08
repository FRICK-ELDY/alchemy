//! [`VoiceIo`]: one backend, the transmit gate, mic test and headless fallback in one place.
//!
//! # Guarantees
//! - **Headless start-up never fails.** If the preferred backend cannot open *either* direction,
//!   [`VoiceIo`] falls back to [`NullAudioBackend`] and says so in [`OpenReport`]. If only one
//!   direction fails (e.g. microphone permission denied but speakers work) the other keeps
//!   working and the failure is reported per direction with its [`DeviceFault`].
//! - **The microphone never resumes sending by itself.** Selecting another input, reopening it,
//!   device loss, permission denial and OS route changes all close the
//!   [`TransmitGate`]; only [`VoiceIo::approve_transmit`] reopens it, and only while a real input
//!   stream is active.
//! - **Nothing recorded before a cut is sent after it.** Asynchronous faults are applied by every
//!   capture step before its frame is judged; approval, mic-test toggles, unmute and route
//!   changes discard the queued microphone audio, and the sender ends its talk spurt (VAD
//!   hangover, Opus look-ahead / LBRR history) so no packet carries audio from before the cut.
//!   (Audio already inside the OS / driver buffer, typically 10-20 ms, cannot be recalled; the
//!   gate and the cut apply to everything that reaches this crate afterwards.)
//! - **Mic test never leaves the machine.** Loopback audio is written to the local playback ring
//!   only; the encoder is never called for it ([`crate::send`]), so neither the network sender nor
//!   the report ring can receive it. Mute silences the loopback too.
//! - **Queues are bounded.** At most [`VoiceIoConfig::capture_backlog_frames`] of microphone audio
//!   wait for the voice thread (older audio is discarded, never played late) and at most
//!   [`VoiceIoConfig::playback_queue_frames`] of mixed audio wait for the device (newer frames are
//!   dropped); both are counted in [`IoCounters`].
//!
//! # Non-guarantees
//! - Pacing: the caller drives one capture pop and one playback push per 20 ms.
//! - That a given input is the one the user meant (see [`crate::gate`]).
//! - `Send`: backends are generally not `Send`; build and use [`VoiceIo`] on the voice thread.

use alchemy_audio_core::limiter::{LimiterConfig, PeakLimiter};

use crate::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputHealth,
    OutputStream, StreamInfo,
};
use crate::cpal_backend::CpalBackend;
use crate::error::{AudioError, CodecError, DeviceFault};
use crate::gate::{BlockReason, GateState, TransmitGate};
use crate::latency::IoLatency;
use crate::null::NullAudioBackend;
use crate::ring::{RingConsumer, RingProducer};
use crate::send::{SendControl, SendOutcome, VoiceSender};
use crate::{FRAME_SAMPLES, STEREO_FRAME_SAMPLES};

/// Sizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceIoConfig {
    /// Capture ring size in frames (hard cap on what the callback can queue).
    pub capture_ring_frames: usize,
    /// Frames of microphone audio allowed to wait for the voice thread before the oldest are
    /// discarded.
    pub capture_backlog_frames: usize,
    /// Playback ring size in frames.
    pub playback_ring_frames: usize,
    /// Frames of mixed audio allowed to wait for the device before new frames are dropped.
    pub playback_queue_frames: usize,
}

impl Default for VoiceIoConfig {
    fn default() -> Self {
        Self {
            capture_ring_frames: 8,
            capture_backlog_frames: 3,
            playback_ring_frames: 8,
            playback_queue_frames: 4,
        }
    }
}

/// Capacity of the (preallocated) device-event buffers.
const EVENT_CAP: usize = 32;

/// Upper bound for a configured ring size in frames (10 s): guards against absurd configs.
const MAX_RING_FRAMES: usize = 500;

/// State of one direction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamState {
    Active(StreamInfo),
    /// Could not open, or died; the reason is kept distinct for the UI.
    Unavailable(DeviceFault),
    /// Not opened.
    Closed,
}

impl StreamState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active(_))
    }
}

/// How start-up went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenReport {
    pub backend: BackendKind,
    pub input: StreamState,
    pub output: StreamState,
    /// Set when the preferred backend was abandoned for [`NullAudioBackend`].
    pub fell_back_from: Option<BackendKind>,
    /// What the **preferred** backend reported per direction before any fallback (equal to
    /// `input` / `output` when nothing fell back), so the UI can still say *why* it is headless.
    pub preferred_input: StreamState,
    pub preferred_output: StreamState,
}

/// Drop / trim counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IoCounters {
    /// Captured frames discarded because the voice thread fell behind.
    pub capture_frames_trimmed: u64,
    /// Mixed frames dropped because the device queue was full.
    pub playback_frames_dropped: u64,
    /// Mic-test frames played back locally.
    pub loopback_frames: u64,
}

/// Why [`VoiceIo::approve_transmit`] refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApproveError {
    /// Running on the headless backend: there is nothing to transmit from.
    NoInputDevice,
    /// The input stream is not active (lost, denied, closed).
    InputUnavailable(StreamState),
}

impl std::fmt::Display for ApproveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoInputDevice => f.write_str("no input device"),
            Self::InputUnavailable(_) => f.write_str("input stream is not active"),
        }
    }
}

impl std::error::Error for ApproveError {}

fn block_reason_for(fault: &DeviceFault) -> BlockReason {
    match fault {
        DeviceFault::PermissionDenied => BlockReason::PermissionDenied,
        DeviceFault::Lost => BlockReason::InputDeviceLost,
        _ => BlockReason::NoInputDevice,
    }
}

/// See the [module docs](self).
pub struct VoiceIo {
    backend: Box<dyn AudioBackend>,
    cfg: VoiceIoConfig,
    input: Option<RingConsumer>,
    output: Option<RingProducer>,
    input_state: StreamState,
    output_state: StreamState,
    input_sel: DeviceSelector,
    output_sel: DeviceSelector,
    gate: TransmitGate,
    mic_test: bool,
    was_muted: bool,
    /// Queued audio was discarded: the sender must end its talk spurt before the next frame.
    spurt_reset: bool,
    /// The audio source changed: the sender must also forget its noise floor / gain.
    source_reset: bool,
    /// Scratch for one backend poll.
    events: Vec<DeviceEvent>,
    /// Handled by the fault check in [`VoiceIo::process_capture`] but not yet reported by
    /// [`VoiceIo::service`].
    pending: Vec<DeviceEvent>,
    reported: Vec<DeviceEvent>,
    mic: Vec<f32>,
    left: Vec<f32>,
    right: Vec<f32>,
    interleaved: Vec<f32>,
    limiter: PeakLimiter,
    counters: IoCounters,
}

impl std::fmt::Debug for VoiceIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceIo")
            .field("backend", &self.backend.kind())
            .field("input", &self.input_state)
            .field("output", &self.output_state)
            .field("gate", &self.gate.state())
            .finish_non_exhaustive()
    }
}

impl VoiceIo {
    /// Open the default `cpal` host and the default devices, falling back to the headless
    /// backend when nothing can be opened.
    pub fn open_default(cfg: VoiceIoConfig) -> (Self, OpenReport) {
        let backend: Box<dyn AudioBackend> = match CpalBackend::new() {
            Ok(b) => Box::new(b),
            Err(_) => Box::new(NullAudioBackend::new()),
        };
        Self::open(
            backend,
            DeviceSelector::Default,
            DeviceSelector::Default,
            cfg,
        )
    }

    /// Headless instance on [`NullAudioBackend`].
    pub fn open_null(cfg: VoiceIoConfig) -> (Self, OpenReport) {
        Self::open(
            Box::new(NullAudioBackend::new()),
            DeviceSelector::Default,
            DeviceSelector::Default,
            cfg,
        )
    }

    /// Open `backend` with the given selections; falls back to the headless backend when both
    /// directions fail.
    pub fn open(
        backend: Box<dyn AudioBackend>,
        input_sel: DeviceSelector,
        output_sel: DeviceSelector,
        cfg: VoiceIoConfig,
    ) -> (Self, OpenReport) {
        let mut io = Self {
            backend,
            cfg,
            input: None,
            output: None,
            input_state: StreamState::Closed,
            output_state: StreamState::Closed,
            input_sel,
            output_sel,
            gate: TransmitGate::new(),
            mic_test: false,
            was_muted: false,
            spurt_reset: false,
            source_reset: false,
            events: Vec::with_capacity(EVENT_CAP),
            pending: Vec::with_capacity(EVENT_CAP),
            reported: Vec::with_capacity(EVENT_CAP),
            mic: vec![0.0; FRAME_SAMPLES],
            left: vec![0.0; FRAME_SAMPLES],
            right: vec![0.0; FRAME_SAMPLES],
            interleaved: vec![0.0; STEREO_FRAME_SAMPLES],
            limiter: PeakLimiter::new(LimiterConfig::default()),
            counters: IoCounters::default(),
        };
        let report = io.start();
        (io, report)
    }

    /// Open both directions on the installed backend, falling back to the headless backend when
    /// both fail.
    fn start(&mut self) -> OpenReport {
        let mut fell_back_from = None;
        self.open_streams();
        let (preferred_input, preferred_output) =
            (self.input_state.clone(), self.output_state.clone());
        let both_failed = !self.input_state.is_active() && !self.output_state.is_active();
        if both_failed && self.backend.kind() != BackendKind::Null {
            fell_back_from = Some(self.backend.kind());
            self.backend = Box::new(NullAudioBackend::new());
            self.open_streams();
        }
        OpenReport {
            backend: self.backend.kind(),
            input: self.input_state.clone(),
            output: self.output_state.clone(),
            fell_back_from,
            preferred_input,
            preferred_output,
        }
    }

    /// Replace the backend (e.g. retry the real `cpal` host after a headless start once a device
    /// appeared) and reopen both directions with the current selections.
    ///
    /// The transmit gate is reset to its initial closed state: a new backend is a new audio
    /// source and must be approved again. Mic test is switched off.
    pub fn switch_backend(&mut self, backend: Box<dyn AudioBackend>) -> OpenReport {
        self.backend.close_input();
        self.backend.close_output();
        self.input = None;
        self.output = None;
        self.input_state = StreamState::Closed;
        self.output_state = StreamState::Closed;
        self.gate = TransmitGate::new();
        self.mic_test = false;
        self.was_muted = false;
        self.source_reset = true;
        self.pending.clear();
        self.backend = backend;
        self.start()
    }

    fn open_streams(&mut self) {
        let in_sel = self.input_sel.clone();
        let out_sel = self.output_sel.clone();
        let _ = self.apply_input(&in_sel);
        let _ = self.apply_output(&out_sel);
    }

    fn apply_input(&mut self, sel: &DeviceSelector) -> Result<(), AudioError> {
        self.backend.close_input();
        self.input = None;
        // A new capture ring means a new source of audio: judge it from scratch.
        self.source_reset = true;
        let ring = self.cfg.capture_ring_frames.clamp(2, MAX_RING_FRAMES) * FRAME_SAMPLES;
        match self.backend.open_input(sel, ring) {
            Ok(InputStream { frames, info }) => {
                self.input = Some(frames);
                self.input_state = StreamState::Active(info);
                if self.backend.kind() == BackendKind::Null {
                    self.gate.block(BlockReason::NoInputDevice);
                }
                Ok(())
            }
            Err(e) => {
                self.gate.block(block_reason_for(&e.fault));
                self.input_state = StreamState::Unavailable(e.fault.clone());
                Err(e)
            }
        }
    }

    fn apply_output(&mut self, sel: &DeviceSelector) -> Result<(), AudioError> {
        self.backend.close_output();
        self.output = None;
        let ring = self.cfg.playback_ring_frames.clamp(2, MAX_RING_FRAMES) * STEREO_FRAME_SAMPLES;
        match self.backend.open_output(sel, ring) {
            Ok(OutputStream { frames, info }) => {
                self.output = Some(frames);
                self.output_state = StreamState::Active(info);
                Ok(())
            }
            Err(e) => {
                self.output_state = StreamState::Unavailable(e.fault.clone());
                Err(e)
            }
        }
    }

    pub fn backend_kind(&self) -> BackendKind {
        self.backend.kind()
    }

    pub fn input_state(&self) -> &StreamState {
        &self.input_state
    }

    pub fn output_state(&self) -> &StreamState {
        &self.output_state
    }

    pub fn gate_state(&self) -> GateState {
        self.gate.state()
    }

    pub fn counters(&self) -> IoCounters {
        self.counters
    }

    pub fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
        self.backend.list_devices()
    }

    /// Maintenance tick (about 1 Hz, **not** on the 20 ms audio cadence): poll the backend for
    /// asynchronous changes — including hot-plug detection, which enumerates devices — and apply
    /// their effect on gate and stream state.
    ///
    /// Returns every event handled since the previous call, including those already applied by
    /// the cheap fault check inside [`process_capture`](Self::process_capture) (valid until the
    /// next call).
    pub fn service(&mut self) -> &[DeviceEvent] {
        self.absorb(true);
        self.reported.clear();
        self.reported.append(&mut self.pending);
        &self.reported
    }

    /// Poll the backend and apply the events. `full` also runs hot-plug detection; otherwise only
    /// the (cheap, non-enumerating) stream faults are drained.
    fn absorb(&mut self, full: bool) {
        self.events.clear();
        if full {
            self.backend.poll_events(&mut self.events);
        } else {
            self.backend.poll_faults(&mut self.events);
        }
        for i in 0..self.events.len() {
            let ev = self.events[i];
            self.apply_event(ev);
            // Bounded: a flood of identical notifications must not grow the buffer.
            // Deduplicated (a few distinct variants at most), so a flood of one notification
            // can neither grow the buffer nor push out a different, more important event.
            if self.pending.len() < EVENT_CAP && !self.pending.contains(&ev) {
                self.pending.push(ev);
            }
        }
    }

    fn apply_event(&mut self, ev: DeviceEvent) {
        match ev {
            DeviceEvent::InputLost => {
                self.input_failed(DeviceFault::Lost, BlockReason::InputDeviceLost)
            }
            DeviceEvent::InputPermissionDenied => {
                self.input_failed(DeviceFault::PermissionDenied, BlockReason::PermissionDenied)
            }
            DeviceEvent::InputRouteChanged => {
                self.gate.block(BlockReason::InputRouteChanged);
                self.source_reset = true;
                // Audio already queued may come from either source: send neither.
                self.reset_capture();
            }
            DeviceEvent::OutputLost => {
                self.backend.close_output();
                self.output = None;
                self.output_state = StreamState::Unavailable(DeviceFault::Lost);
            }
            DeviceEvent::OutputRouteChanged | DeviceEvent::DeviceListChanged => {}
        }
    }

    fn input_failed(&mut self, fault: DeviceFault, reason: BlockReason) {
        self.source_reset = true;
        self.backend.close_input();
        self.input = None;
        self.input_state = StreamState::Unavailable(fault);
        self.gate.block(reason);
    }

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

    /// Switch the microphone. The gate closes **before** the new stream opens and stays closed
    /// whether or not the open succeeds.
    pub fn select_input(&mut self, sel: DeviceSelector) -> Result<(), AudioError> {
        self.gate.block(BlockReason::InputDeviceChanged);
        self.input_sel = sel.clone();
        self.apply_input(&sel)
    }

    /// Rebuild the input stream with the current selection (recovery after loss / denial).
    pub fn reopen_input(&mut self) -> Result<(), AudioError> {
        self.gate.block(BlockReason::InputReopened);
        let sel = self.input_sel.clone();
        self.apply_input(&sel)
    }

    pub fn select_output(&mut self, sel: DeviceSelector) -> Result<(), AudioError> {
        self.output_sel = sel.clone();
        self.apply_output(&sel)
    }

    /// Rebuild the playback stream with the current selection (recovery after loss). Playback
    /// has no gate: nothing leaves the machine through it.
    pub fn reopen_output(&mut self) -> Result<(), AudioError> {
        let sel = self.output_sel.clone();
        self.apply_output(&sel)
    }

    /// Counters of the playback stream, still readable after it was lost (see
    /// [`AudioBackend::output_health`]).
    pub fn output_health(&self) -> OutputHealth {
        self.backend.output_health()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::test_signal::voiced_frame;
    use crate::codec::EncoderConfig;
    use crate::error::Direction;
    use crate::null::SimulatedBackend;
    use crate::send::SuppressReason;
    use alchemy_audio_core::send::SendConfig;
    use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

    /// A "real device" stand-in (reports `Cpal`) that the tests can steer.
    fn open_fake(fail: Option<DeviceFault>) -> (VoiceIo, OpenReport, SimulatedBackend) {
        let dev = SimulatedBackend::new(BackendKind::Cpal);
        dev.with(|b| b.fail_opens_with(fail));
        let (io, report) = VoiceIo::open(
            Box::new(dev.clone()),
            DeviceSelector::Default,
            DeviceSelector::Default,
            VoiceIoConfig::default(),
        );
        (io, report, dev)
    }

    fn sender() -> VoiceSender {
        VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap()
    }

    fn speech(k: usize) -> Vec<f32> {
        voiced_frame(k).iter().map(|v| v * 1.5).collect()
    }

    fn step(
        io: &mut VoiceIo,
        dev: &SimulatedBackend,
        s: &mut VoiceSender,
        k: usize,
        muted: bool,
    ) -> Option<SendOutcome> {
        dev.with(|b| b.feed_capture(&speech(k)));
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        io.process_capture(s, muted, &mut buf).unwrap()
    }

    fn is_encoded(o: &Option<SendOutcome>) -> bool {
        matches!(o, Some(SendOutcome::Encoded { .. }))
    }

    #[test]
    fn headless_start_falls_back_to_null_when_nothing_opens() {
        let (io, report, _dev) = open_fake(Some(DeviceFault::NotFound));
        assert_eq!(report.fell_back_from, Some(BackendKind::Cpal));
        assert_eq!(report.backend, BackendKind::Null);
        assert!(report.input.is_active() && report.output.is_active());
        assert_eq!(io.backend_kind(), BackendKind::Null);
    }

    #[test]
    fn null_instance_starts_and_refuses_transmit() {
        let (mut io, report) = VoiceIo::open_null(VoiceIoConfig::default());
        assert_eq!(report.fell_back_from, None);
        assert_eq!(io.approve_transmit(), Err(ApproveError::NoInputDevice));
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::NoInputDevice)
        );
        let mut frame = vec![0.0; FRAME_SAMPLES];
        assert!(!io.pop_capture_frame(&mut frame));
        assert!(io.play_stereo(&frame, &frame));
        io.service();
    }

    #[test]
    fn open_default_never_fails_even_without_hardware() {
        let (io, report) = VoiceIo::open_default(VoiceIoConfig::default());
        // Either real devices opened, or we are on the headless backend.
        if report.backend == BackendKind::Null {
            assert!(report.input.is_active());
        }
        assert_eq!(io.backend_kind(), report.backend);
    }

    /// Output works, only the microphone is denied.
    struct DenyInput(SimulatedBackend);

    impl AudioBackend for DenyInput {
        fn kind(&self) -> BackendKind {
            BackendKind::Cpal
        }
        fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
            self.0.list_devices()
        }
        fn open_input(&mut self, _: &DeviceSelector, _: usize) -> Result<InputStream, AudioError> {
            Err(AudioError::new(
                Direction::Input,
                DeviceFault::PermissionDenied,
            ))
        }
        fn open_output(
            &mut self,
            sel: &DeviceSelector,
            n: usize,
        ) -> Result<OutputStream, AudioError> {
            self.0.open_output(sel, n)
        }
        fn close_input(&mut self) {}
        fn close_output(&mut self) {
            self.0.close_output();
        }
        fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
            self.0.poll_faults(out);
        }
        fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
            self.0.poll_events(out);
        }
        fn device_latency_ms(&self) -> (f32, f32) {
            (0.0, 0.0)
        }
    }

    #[test]
    fn permission_denied_is_distinct_and_per_direction() {
        let (mut io, report) = VoiceIo::open(
            Box::new(DenyInput(SimulatedBackend::new(BackendKind::Cpal))),
            DeviceSelector::Default,
            DeviceSelector::Default,
            VoiceIoConfig::default(),
        );
        assert_eq!(report.fell_back_from, None, "speakers still work");
        assert_eq!(
            report.input,
            StreamState::Unavailable(DeviceFault::PermissionDenied)
        );
        assert!(report.output.is_active());
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::PermissionDenied)
        );
        assert!(matches!(
            io.approve_transmit(),
            Err(ApproveError::InputUnavailable(_))
        ));
    }

    #[test]
    fn transmit_requires_explicit_approval_and_closed_gate_never_encodes() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        let o = step(&mut io, &dev, &mut s, 0, false);
        assert!(matches!(
            o,
            Some(SendOutcome::Suppressed {
                reason: SuppressReason::GateClosed(BlockReason::NotYetApproved),
                ..
            })
        ));
        assert_eq!(s.encode_timing().count(), 0);
        io.approve_transmit().unwrap();
        assert!(is_encoded(&step(&mut io, &dev, &mut s, 1, false)));
    }

    #[test]
    fn device_switch_loss_denial_and_route_change_stop_sending_until_reapproval() {
        enum How {
            Select,
            Reopen,
            Event(DeviceEvent),
        }
        for how in [
            How::Select,
            How::Reopen,
            How::Event(DeviceEvent::InputLost),
            How::Event(DeviceEvent::InputPermissionDenied),
            How::Event(DeviceEvent::InputRouteChanged),
        ] {
            let (mut io, _r, dev) = open_fake(None);
            let mut s = sender();
            io.approve_transmit().unwrap();
            assert!(is_encoded(&step(&mut io, &dev, &mut s, 0, false)));

            match how {
                How::Select => io
                    .select_input(DeviceSelector::ById("null:input".into()))
                    .unwrap(),
                How::Reopen => io.reopen_input().unwrap(),
                How::Event(ev) => {
                    dev.with(|b| b.inject_event(ev));
                    assert_eq!(io.service(), &[ev]);
                    // Lost / denied streams are gone; bring the mic back like a user would.
                    if ev != DeviceEvent::InputRouteChanged {
                        assert!(!io.input_state().is_active());
                        io.reopen_input().unwrap();
                    }
                }
            }
            // The microphone is live again but must NOT transmit by itself, however long.
            for k in 1..20 {
                let o = step(&mut io, &dev, &mut s, k, false);
                assert!(!is_encoded(&o), "frame {k} was sent without re-approval");
            }
            io.approve_transmit().unwrap();
            assert!(is_encoded(&step(&mut io, &dev, &mut s, 21, false)));
        }
    }

    #[test]
    fn failed_reopen_keeps_the_gate_closed_and_approval_is_refused() {
        let (mut io, _r, dev) = open_fake(None);
        io.approve_transmit().unwrap();
        dev.with(|b| b.fail_opens_with(Some(DeviceFault::Busy)));
        assert!(io.select_input(DeviceSelector::Default).is_err());
        assert_eq!(
            *io.input_state(),
            StreamState::Unavailable(DeviceFault::Busy)
        );
        assert_ne!(io.gate_state(), GateState::Open);
        assert!(io.approve_transmit().is_err());
    }

    #[test]
    fn mic_test_loops_back_locally_and_never_reaches_the_encoder() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        io.set_mic_test(true);
        for k in 0..10 {
            let o = step(&mut io, &dev, &mut s, k, false);
            assert!(matches!(
                o,
                Some(SendOutcome::Suppressed {
                    reason: SuppressReason::MicTest,
                    ..
                })
            ));
        }
        assert_eq!(
            s.encode_timing().count(),
            0,
            "encoder never saw mic-test audio"
        );
        assert_eq!(
            s.next_seq(),
            0,
            "no seq consumed: nothing for network / report ring"
        );
        assert_eq!(
            io.counters().loopback_frames,
            4,
            "bounded by the playback queue"
        );
        dev.with(|b| b.poll_events(&mut Vec::new()));
        assert!(
            dev.with(|b| b.sunk_samples()) > 0,
            "audio reached the local speakers"
        );

        // Mute silences the loopback too; turning the test off restores sending.
        let before = io.counters().loopback_frames;
        step(&mut io, &dev, &mut s, 11, true);
        assert_eq!(io.counters().loopback_frames, before);
        io.set_mic_test(false);
        // The first unmuted tick crosses the mute boundary: audio queued during the mute is
        // discarded, not sent.
        assert!(!is_encoded(&step(&mut io, &dev, &mut s, 12, false)));
        assert!(is_encoded(&step(&mut io, &dev, &mut s, 13, false)));
    }

    /// Feed `n` frames of recognisable audio without processing them.
    fn queue(dev: &SimulatedBackend, n: usize) {
        for k in 0..n {
            dev.with(|b| b.feed_capture(&speech(k)));
        }
    }

    fn process(io: &mut VoiceIo, s: &mut VoiceSender, muted: bool) -> Option<SendOutcome> {
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        io.process_capture(s, muted, &mut buf).unwrap()
    }

    fn feed_silence(dev: &SimulatedBackend) {
        dev.with(|b| b.feed_capture(&vec![0.0; FRAME_SAMPLES]));
    }

    #[test]
    fn talk_spurt_does_not_leak_across_a_mute() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        for k in 0..5 {
            assert!(is_encoded(&step(&mut io, &dev, &mut s, k, false)));
        }
        // Mute in the middle of speech, then unmute into a silent room: the VAD hangover and the
        // encoder look-ahead of the cut-off speech must not produce packets.
        step(&mut io, &dev, &mut s, 5, true);
        for _ in 0..14 {
            feed_silence(&dev);
            let o = process(&mut io, &mut s, false);
            assert!(!is_encoded(&o), "stale talk spurt was encoded: {o:?}");
        }
        assert_eq!(s.encode_timing().count(), 5);
    }

    #[test]
    fn talk_spurt_does_not_leak_across_a_device_change() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        for k in 0..5 {
            assert!(is_encoded(&step(&mut io, &dev, &mut s, k, false)));
        }
        // Switch microphone without the app pumping capture while the gate is closed.
        io.select_input(DeviceSelector::ById("null:input".into()))
            .unwrap();
        io.approve_transmit().unwrap();
        for _ in 0..14 {
            feed_silence(&dev);
            let o = process(&mut io, &mut s, false);
            assert!(!is_encoded(&o), "old source's hangover was encoded: {o:?}");
        }
        assert_eq!(s.encode_timing().count(), 5);
    }

    #[test]
    fn event_flood_is_deduplicated_and_cannot_push_out_a_fault() {
        let (mut io, _r, dev) = open_fake(None);
        for _ in 0..100 {
            dev.with(|b| b.inject_event(DeviceEvent::OutputRouteChanged));
        }
        dev.with(|b| b.inject_event(DeviceEvent::InputLost));
        assert_eq!(
            io.service(),
            &[DeviceEvent::OutputRouteChanged, DeviceEvent::InputLost]
        );
    }

    #[test]
    fn popping_a_frame_directly_still_honours_pending_faults() {
        let (mut io, _r, dev) = open_fake(None);
        io.approve_transmit().unwrap();
        dev.with(|b| b.feed_capture(&speech(0)));
        dev.with(|b| b.inject_event(DeviceEvent::InputRouteChanged));
        let mut frame = vec![0.0; FRAME_SAMPLES];
        assert!(
            !io.pop_capture_frame(&mut frame),
            "queued audio is discarded on a route change"
        );
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::InputRouteChanged)
        );
    }

    #[test]
    fn absurd_config_values_do_not_panic_or_starve_playback() {
        let dev = SimulatedBackend::new(BackendKind::Cpal);
        let cfg = VoiceIoConfig {
            capture_ring_frames: usize::MAX,
            capture_backlog_frames: usize::MAX,
            playback_ring_frames: usize::MAX,
            playback_queue_frames: 0,
        };
        let (mut io, _r) = VoiceIo::open(
            Box::new(dev.clone()),
            DeviceSelector::Default,
            DeviceSelector::Default,
            cfg,
        );
        let f = vec![0.1; FRAME_SAMPLES];
        assert!(
            io.play_stereo(&f, &f),
            "a queue limit of 0 still passes one frame"
        );
        dev.with(|b| b.feed_capture(&speech(0)));
        let mut frame = vec![0.0; FRAME_SAMPLES];
        assert!(io.pop_capture_frame(&mut frame));
    }

    #[test]
    fn audio_captured_before_approval_is_never_sent() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        queue(&dev, 3);
        io.approve_transmit().unwrap();
        assert!(
            process(&mut io, &mut s, false).is_none(),
            "stale backlog discarded"
        );
        assert_eq!(s.encode_timing().count(), 0);
    }

    #[test]
    fn mic_test_audio_is_not_encoded_after_the_test_ends() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        io.set_mic_test(true);
        queue(&dev, 3);
        io.set_mic_test(false);
        assert!(process(&mut io, &mut s, false).is_none());
        assert_eq!(s.encode_timing().count(), 0);
    }

    #[test]
    fn audio_captured_while_muted_is_not_sent_after_unmute() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        assert!(matches!(
            step(&mut io, &dev, &mut s, 0, true),
            Some(SendOutcome::Suppressed { .. })
        ));
        // Mute continues; audio piles up between ticks, then the user unmutes.
        queue(&dev, 2);
        assert!(process(&mut io, &mut s, false).is_none());
        assert_eq!(s.encode_timing().count(), 0);
        assert!(is_encoded(&step(&mut io, &dev, &mut s, 5, false)));
    }

    #[test]
    fn route_change_closes_the_gate_before_the_next_frame_without_waiting_for_service() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        assert!(is_encoded(&step(&mut io, &dev, &mut s, 0, false)));
        dev.with(|b| b.inject_event(DeviceEvent::InputRouteChanged));
        // No `service()` call: the capture step itself must notice the fault.
        let o = step(&mut io, &dev, &mut s, 1, false);
        assert!(
            !is_encoded(&o),
            "frame after a route change must not be encoded"
        );
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::InputRouteChanged)
        );
        // The maintenance tick still reports the event exactly once.
        assert_eq!(io.service(), &[DeviceEvent::InputRouteChanged]);
        assert!(io.service().is_empty());
    }

    #[test]
    fn lost_input_stops_capture_before_service_runs() {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        dev.with(|b| b.inject_event(DeviceEvent::InputLost));
        assert!(step(&mut io, &dev, &mut s, 0, false).is_none());
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::InputDeviceLost)
        );
        assert_eq!(
            *io.input_state(),
            StreamState::Unavailable(DeviceFault::Lost)
        );
        assert_eq!(io.service(), &[DeviceEvent::InputLost]);
    }

    #[test]
    fn failed_select_reports_the_fault_not_just_the_operation() {
        let (mut io, _r, dev) = open_fake(None);
        io.approve_transmit().unwrap();
        dev.with(|b| b.fail_opens_with(Some(DeviceFault::PermissionDenied)));
        assert!(io.select_input(DeviceSelector::Default).is_err());
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::PermissionDenied)
        );
    }

    #[test]
    fn fallback_keeps_the_preferred_backends_reasons_and_can_retry() {
        let (mut io, report, dev) = open_fake(Some(DeviceFault::PermissionDenied));
        assert_eq!(report.fell_back_from, Some(BackendKind::Cpal));
        assert_eq!(
            report.preferred_input,
            StreamState::Unavailable(DeviceFault::PermissionDenied)
        );
        assert_eq!(
            report.preferred_output,
            StreamState::Unavailable(DeviceFault::PermissionDenied)
        );
        assert!(report.input.is_active(), "headless backend is running");

        // The device becomes available: retry the real backend.
        dev.with(|b| b.fail_opens_with(None));
        let report = io.switch_backend(Box::new(dev.clone()));
        assert_eq!(report.backend, BackendKind::Cpal);
        assert_eq!(report.fell_back_from, None);
        assert_eq!(io.backend_kind(), BackendKind::Cpal);
        // A new source starts closed and must be approved again.
        assert_eq!(
            io.gate_state(),
            GateState::Closed(BlockReason::NotYetApproved)
        );
        io.approve_transmit().unwrap();
    }

    #[test]
    fn capture_backlog_is_trimmed_so_stale_audio_is_never_played() {
        let (mut io, _r, dev) = open_fake(None);
        // The voice thread stalls: 8 frames pile up (ring cap), backlog limit is 3 + 1.
        for k in 0..8 {
            dev.with(|b| b.feed_capture(&vec![k as f32; FRAME_SAMPLES]));
        }
        let mut frame = vec![0.0; FRAME_SAMPLES];
        assert!(io.pop_capture_frame(&mut frame));
        assert_eq!(frame[0], 4.0, "oldest frames were discarded, newest 4 kept");
        assert_eq!(io.counters().capture_frames_trimmed, 4);
    }

    #[test]
    fn playback_queue_is_bounded_and_counts_drops() {
        let (mut io, _r, dev) = open_fake(None);
        let f = vec![0.1; FRAME_SAMPLES];
        let mut accepted = 0;
        for _ in 0..10 {
            if io.play_stereo(&f, &f) {
                accepted += 1;
            }
        }
        assert_eq!(accepted, 4);
        assert_eq!(io.counters().playback_frames_dropped, 6);
        let lat = io.io_latency();
        assert!((lat.output_queue_ms - 80.0).abs() < 0.5, "{lat:?}");
        dev.with(|b| b.poll_events(&mut Vec::new()));
        assert!(
            io.play_stereo(&f, &f),
            "queue drains once the device consumes"
        );
    }

    #[test]
    fn silence_playback_retracts_queued_audio_without_changing_the_queue() {
        let (mut io, _r, _dev) = open_fake(None);
        assert_eq!(io.silence_playback(), 0, "nothing queued yet");
        let f = vec![0.5; FRAME_SAMPLES];
        assert!(io.play_stereo(&f, &f));
        assert!(io.play_stereo(&f, &f));
        assert_eq!(io.silence_playback(), 2 * STEREO_FRAME_SAMPLES);
        let lat = io.io_latency();
        assert!((lat.output_queue_ms - 40.0).abs() < 0.5, "{lat:?}");
    }

    #[test]
    fn output_loss_is_reported_without_closing_the_transmit_gate() {
        let (mut io, _r, dev) = open_fake(None);
        io.approve_transmit().unwrap();
        dev.with(|b| b.inject_event(DeviceEvent::OutputLost));
        io.service();
        assert_eq!(
            *io.output_state(),
            StreamState::Unavailable(DeviceFault::Lost)
        );
        assert_eq!(io.gate_state(), GateState::Open);
        let f = vec![0.0; FRAME_SAMPLES];
        assert!(!io.play_stereo(&f, &f));
    }

    #[test]
    fn lost_output_can_be_reopened_without_touching_the_gate() {
        // #497: after OutputLost the voice thread reopens playback itself.
        let (mut io, _r, dev) = open_fake(None);
        io.approve_transmit().unwrap();
        dev.with(|b| b.inject_event(DeviceEvent::OutputLost));
        io.service();
        assert!(!io.output_state().is_active());

        io.reopen_output().unwrap();
        assert!(io.output_state().is_active());
        assert_eq!(io.gate_state(), GateState::Open, "playback has no gate");
        let f = vec![0.0; FRAME_SAMPLES];
        assert!(io.play_stereo(&f, &f), "playback works again");
    }

    #[test]
    fn wrong_sized_buffers_are_rejected_not_panicked() {
        let (mut io, _r, _d) = open_fake(None);
        assert!(!io.pop_capture_frame(&mut [0.0; 3]));
        assert!(!io.play_stereo(&[0.0; 3], &[0.0; 3]));
    }
}
