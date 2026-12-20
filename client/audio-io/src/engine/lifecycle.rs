//! [`VoiceIo`] configuration, backend/stream lifecycle, device selection, and event maintenance.

use alchemy_audio_core::limiter::{LimiterConfig, PeakLimiter};

use crate::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputHealth,
    OutputStream, StreamInfo,
};
use crate::cpal_backend::CpalBackend;
use crate::error::{AudioError, DeviceFault};
use crate::gate::{BlockReason, GateState, TransmitGate};
use crate::null::NullAudioBackend;
use crate::ring::{RingConsumer, RingProducer};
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

/// See the [module docs](super).
pub struct VoiceIo {
    pub(super) backend: Box<dyn AudioBackend>,
    pub(super) cfg: VoiceIoConfig,
    pub(super) input: Option<RingConsumer>,
    pub(super) output: Option<RingProducer>,
    pub(super) input_state: StreamState,
    pub(super) output_state: StreamState,
    input_sel: DeviceSelector,
    output_sel: DeviceSelector,
    pub(super) gate: TransmitGate,
    pub(super) mic_test: bool,
    pub(super) was_muted: bool,
    /// Queued audio was discarded: the sender must end its talk spurt before the next frame.
    pub(super) spurt_reset: bool,
    /// The audio source changed: the sender must also forget its noise floor / gain.
    pub(super) source_reset: bool,
    /// Scratch for one backend poll.
    events: Vec<DeviceEvent>,
    /// Handled by the fault check in [`VoiceIo::process_capture`] but not yet reported by
    /// [`VoiceIo::service`].
    pending: Vec<DeviceEvent>,
    reported: Vec<DeviceEvent>,
    pub(super) mic: Vec<f32>,
    pub(super) left: Vec<f32>,
    pub(super) right: Vec<f32>,
    pub(super) interleaved: Vec<f32>,
    pub(super) limiter: PeakLimiter,
    pub(super) counters: IoCounters,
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
    pub(super) fn absorb(&mut self, full: bool) {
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
}
