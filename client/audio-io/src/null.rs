//! Headless audio backend: no hardware, never fails to open.
//!
//! Used when no device exists or access is denied (CI, containers, `xr-emulator`), and as a
//! deterministic test double: tests inject microphone samples, observe playback, raise
//! [`DeviceEvent`]s and make opens fail with a chosen [`DeviceFault`].
//!
//! # Guarantees
//! - `open_input` / `open_output` succeed (unless a fault is injected), so headless start-up never
//!   fails; capture simply never produces audio on its own.
//! - Playback is consumed and discarded on every [`AudioBackend::poll_events`] (it doubles as the
//!   simulated device clock; [`AudioBackend::poll_faults`] does not drain). Between two calls the
//!   ring follows the normal queue limits, so a caller that polls rarely sees the excess counted
//!   in `IoCounters::playback_frames_dropped`; `sunk_samples` counts what was discarded.
//!
//! # Non-guarantees
//! - Real-time pacing: nothing here runs on a clock.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use crate::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputStream,
    StreamInfo,
};
use crate::error::{AudioError, DeviceFault, Direction};
use crate::ring::{spsc_ring, RingConsumer, RingProducer};
use crate::SAMPLE_RATE;

/// Identifier of the pseudo input device.
pub const NULL_INPUT_ID: &str = "null:input";
/// Identifier of the pseudo output device.
pub const NULL_OUTPUT_ID: &str = "null:output";

/// See the [module docs](self).
#[derive(Debug, Default)]
pub struct NullAudioBackend {
    capture: Option<RingProducer>,
    playback: Option<RingConsumer>,
    events: VecDeque<DeviceEvent>,
    fail_open: Option<DeviceFault>,
    sunk_samples: u64,
}

impl NullAudioBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Test hook: act as the microphone. Returns samples accepted.
    pub fn feed_capture(&mut self, samples: &[f32]) -> usize {
        self.capture.as_mut().map_or(0, |p| p.push_slice(samples))
    }

    /// Test hook: raise an asynchronous event.
    pub fn inject_event(&mut self, ev: DeviceEvent) {
        self.events.push_back(ev);
    }

    /// Test hook: make every following open fail with `fault` (`None` restores success).
    pub fn fail_opens_with(&mut self, fault: Option<DeviceFault>) {
        self.fail_open = fault;
    }

    /// Playback samples discarded so far.
    pub fn sunk_samples(&self) -> u64 {
        self.sunk_samples
    }

    fn stream_info(id: &str, name: &str) -> StreamInfo {
        StreamInfo {
            device_id: id.to_owned(),
            device_name: name.to_owned(),
            device_sample_rate: SAMPLE_RATE,
            device_channels: if id == NULL_INPUT_ID { 1 } else { 2 },
            device_buffer_frames: None,
        }
    }
}

impl AudioBackend for NullAudioBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Null
    }

    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
        Ok(vec![
            DeviceInfo {
                id: NULL_INPUT_ID.to_owned(),
                name: "No microphone (null)".to_owned(),
                direction: Direction::Input,
                is_default: true,
            },
            DeviceInfo {
                id: NULL_OUTPUT_ID.to_owned(),
                name: "No speaker (null)".to_owned(),
                direction: Direction::Output,
                is_default: true,
            },
        ])
    }

    fn open_input(
        &mut self,
        _sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<InputStream, AudioError> {
        if let Some(f) = &self.fail_open {
            return Err(AudioError::new(Direction::Input, f.clone()));
        }
        let (p, c) = spsc_ring(ring_samples);
        self.capture = Some(p);
        Ok(InputStream {
            frames: c,
            info: Self::stream_info(NULL_INPUT_ID, "No microphone (null)"),
        })
    }

    fn open_output(
        &mut self,
        _sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<OutputStream, AudioError> {
        if let Some(f) = &self.fail_open {
            return Err(AudioError::new(Direction::Output, f.clone()));
        }
        let (p, c) = spsc_ring(ring_samples);
        self.playback = Some(c);
        Ok(OutputStream {
            frames: p,
            info: Self::stream_info(NULL_OUTPUT_ID, "No speaker (null)"),
        })
    }

    fn close_input(&mut self) {
        self.capture = None;
    }

    fn close_output(&mut self) {
        self.playback = None;
    }

    fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
        out.extend(self.events.drain(..));
    }

    fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
        // The headless playback side drains here: this call doubles as the simulated device clock.
        if let Some(c) = self.playback.as_mut() {
            self.sunk_samples += c.discard_all() as u64;
        }
        self.poll_faults(out);
    }

    fn device_latency_ms(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}

/// A cloneable handle to a [`NullAudioBackend`] that keeps working after
/// [`crate::engine::VoiceIo`] took ownership of the boxed backend, and that can claim to be
/// real hardware (`kind`). For tests and demos: steer the "device" while `VoiceIo` runs.
///
/// Not `Send` (shares via `Rc`), like real backends.
#[derive(Debug, Clone)]
pub struct SimulatedBackend {
    inner: Rc<RefCell<NullAudioBackend>>,
    kind: BackendKind,
}

impl SimulatedBackend {
    pub fn new(kind: BackendKind) -> Self {
        Self {
            inner: Rc::new(RefCell::new(NullAudioBackend::new())),
            kind,
        }
    }

    /// Run `f` on the underlying [`NullAudioBackend`] (feed mic samples, inject events, …).
    pub fn with<R>(&self, f: impl FnOnce(&mut NullAudioBackend) -> R) -> R {
        f(&mut self.inner.borrow_mut())
    }
}

impl AudioBackend for SimulatedBackend {
    fn kind(&self) -> BackendKind {
        self.kind
    }

    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
        self.with(|b| b.list_devices())
    }

    fn open_input(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<InputStream, AudioError> {
        self.with(|b| b.open_input(sel, ring_samples))
    }

    fn open_output(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<OutputStream, AudioError> {
        self.with(|b| b.open_output(sel, ring_samples))
    }

    fn close_input(&mut self) {
        self.with(|b| b.close_input());
    }

    fn close_output(&mut self) {
        self.with(|b| b.close_output());
    }

    fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
        self.with(|b| b.poll_faults(out));
    }

    fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
        self.with(|b| b.poll_events(out));
    }

    fn device_latency_ms(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_without_hardware_and_lists_pseudo_devices() {
        let mut b = NullAudioBackend::new();
        assert_eq!(b.kind(), BackendKind::Null);
        assert_eq!(b.list_devices().unwrap().len(), 2);
        assert!(b.open_input(&DeviceSelector::Default, 4096).is_ok());
        assert!(b.open_output(&DeviceSelector::Default, 4096).is_ok());
    }

    #[test]
    fn capture_is_fed_by_the_test_hook_and_playback_is_sunk() {
        let mut b = NullAudioBackend::new();
        let mut input = b.open_input(&DeviceSelector::Default, 64).unwrap();
        let mut output = b.open_output(&DeviceSelector::Default, 64).unwrap();
        assert_eq!(b.feed_capture(&[0.5; 10]), 10);
        let mut buf = [0.0; 10];
        assert!(input.frames.pop_exact(&mut buf));
        assert_eq!(buf, [0.5; 10]);

        assert!(output.frames.try_push_all(&[0.1; 20]));
        b.poll_events(&mut Vec::new());
        assert_eq!(b.sunk_samples(), 20);
        assert!(output.frames.is_empty());
    }

    #[test]
    fn injected_faults_and_events() {
        let mut b = NullAudioBackend::new();
        b.fail_opens_with(Some(DeviceFault::PermissionDenied));
        let err = b.open_input(&DeviceSelector::Default, 64).unwrap_err();
        assert_eq!(err.fault, DeviceFault::PermissionDenied);
        assert_eq!(err.direction, Some(Direction::Input));
        b.fail_opens_with(None);
        assert!(b.open_input(&DeviceSelector::Default, 64).is_ok());

        b.inject_event(DeviceEvent::InputLost);
        let mut ev = Vec::new();
        b.poll_events(&mut ev);
        assert_eq!(ev, vec![DeviceEvent::InputLost]);
        b.poll_events(&mut ev);
        assert_eq!(ev.len(), 1, "events are delivered once");
    }
}
