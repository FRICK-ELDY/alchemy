//! Device I/O boundary: everything OS-specific sits behind [`AudioBackend`].
//!
//! Ring contract: **capture** is mono `f32` @ 48 kHz; **playback** is interleaved stereo `f32`
//! (`L, R, L, R …`) @ 48 kHz. Rate / channel conversion to the real device happens inside the
//! backend, in its audio callback, with no allocation.
//!
//! # Guarantees
//! - Device faults are reported distinctly ([`crate::error::DeviceFault`]): not found, lost,
//!   permission denied, busy, host unavailable, unsupported.
//! - Asynchronous faults (unplug, route change, permission revoked) surface only through
//!   [`AudioBackend::poll_faults`] / [`AudioBackend::poll_events`]; backends never panic from a
//!   callback.
//!
//! # Non-guarantees
//! - A backend instance is not required to be `Send` (OS stream handles often are not): create and
//!   use it on the voice thread.
//! - Event delivery latency; polling cadence is the caller's.

use crate::error::{AudioError, Direction};
use crate::ring::{RingConsumer, RingProducer};

/// Which implementation is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Cpal,
    /// Headless fallback: no hardware.
    Null,
}

/// One enumerated device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Stable identifier, usable in [`DeviceSelector::ById`].
    pub id: String,
    /// Human-readable name for the UI.
    pub name: String,
    pub direction: Direction,
    pub is_default: bool,
}

/// Which device to open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DeviceSelector {
    /// The OS default.
    #[default]
    Default,
    ById(String),
}

/// What was actually opened (after rate / channel negotiation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    pub device_id: String,
    pub device_name: String,
    pub device_sample_rate: u32,
    pub device_channels: u16,
    /// Requested device buffer size in frames, when the device lets us choose one.
    pub device_buffer_frames: Option<u32>,
}

/// Open capture stream: read mono 48 kHz frames from `frames`.
#[derive(Debug)]
pub struct InputStream {
    pub frames: RingConsumer,
    pub info: StreamInfo,
}

/// Open playback stream: write interleaved stereo 48 kHz samples into `frames`.
#[derive(Debug)]
pub struct OutputStream {
    pub frames: RingProducer,
    pub info: StreamInfo,
}

/// Asynchronous change reported by [`AudioBackend::poll_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEvent {
    /// A device was added or removed (hot-plug).
    DeviceListChanged,
    /// The open capture device disappeared or its stream died.
    InputLost,
    OutputLost,
    /// The OS revoked / denied microphone access.
    InputPermissionDenied,
    /// The OS re-routed the default input stream to another device.
    InputRouteChanged,
    OutputRouteChanged,
}

/// Runtime events of the playback stream: the open one, or after it was closed the last one that
/// was (zero before any was opened; a newly opened stream starts again at zero).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputHealth {
    /// Buffer underruns / overruns the host reported.
    pub xruns: u64,
    /// Unclassified backend errors that did not, by themselves, end the stream. Many are
    /// harmless (a plug-in layer's transient EIO); an unclassified error that really killed the
    /// stream shows up here too, together with [`DeviceEvent::OutputLost`].
    pub transient_errors: u64,
}

/// OS audio device access.
pub trait AudioBackend {
    fn kind(&self) -> BackendKind;

    /// Enumerate input and output devices (not real-time safe).
    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError>;

    /// Open a capture stream; `ring_samples` is the minimum capture ring size (mono samples).
    fn open_input(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<InputStream, AudioError>;

    /// Open a playback stream; `ring_samples` is the minimum playback ring size (interleaved
    /// stereo samples).
    fn open_output(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<OutputStream, AudioError>;

    fn close_input(&mut self);
    fn close_output(&mut self);

    /// Append pending asynchronous **stream faults** (loss, permission denial, route change) to
    /// `out`. Cheap: reads atomics only, never enumerates devices, so the voice thread may call
    /// it every frame. Each fault is reported once.
    fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>);

    /// Everything [`poll_faults`](Self::poll_faults) reports, plus periodic hot-plug detection
    /// (which enumerates devices and may allocate): call from a maintenance tick, not per frame.
    fn poll_events(&mut self, out: &mut Vec<DeviceEvent>);

    /// Current `(input, output)` device buffer latency estimate in milliseconds.
    fn device_latency_ms(&self) -> (f32, f32);

    /// Counters of the playback stream (see [`OutputHealth`]). A backend may keep playing through
    /// transient errors: they are counted here, not turned into [`DeviceEvent::OutputLost`]. The
    /// default reports nothing.
    fn output_health(&self) -> OutputHealth {
        OutputHealth::default()
    }
}
