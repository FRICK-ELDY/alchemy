//! [`crate::backend::AudioBackend`] over `cpal` (WASAPI on Windows, ALSA / CoreAudio / … elsewhere).
//!
//! # Guarantees
//! - Callbacks only convert, resample and move samples through the preallocated rings of
//!   [`crate::ring`]: no locks, no heap allocation, no blocking, no panics on odd buffer sizes
//!   (work is chunked into fixed scratch buffers sized at stream-build time).
//! - Input: any channel count / rate is averaged to mono and resampled to 48 kHz; output: stereo
//!   48 kHz is resampled and mapped to the device layout. `f32`, `i16` and `u16` device formats are
//!   supported; anything else is [`crate::error::DeviceFault::UnsupportedConfig`].
//! - Failures are classified (`PermissionDenied`, `Busy`, `NotFound`, `HostUnavailable`, …) and
//!   runtime stream errors become [`crate::backend::DeviceEvent`]s; the capture ring never resumes
//!   silently after an event (that is the gate's job in [`crate::engine`]).
//! - Hot-plug is detected by re-enumerating at most once per [`HOTPLUG_POLL_INTERVAL`].
//! - A transient playback `BackendError` is counted ([`crate::backend::AudioBackend::output_health`]), not treated
//!   as device loss; a playback stream that reported one and then stops calling back is declared
//!   lost by the same 1 Hz scan (`OutputStall`).
//!
//! # Non-guarantees
//! - Following OS default-device changes on every platform (`cpal` reports them only on hosts that
//!   support it), Bluetooth profile switching, exclusive-mode or sub-10 ms latency.
//! - Opening succeeds on machines without audio hardware: it does not (callers fall back to
//!   [`crate::null::NullAudioBackend`]).
//! - `Send`: the `cpal` stream handles are kept on the creating thread.
//! - Tolerating transient errors on the **capture** stream: a capture `BackendError` is still
//!   treated as loss (it closes the transmit gate and needs a new approval), outside #497.
//! - Detecting a playback stream that stops after Xruns only (no `BackendError`), or on a host
//!   that reports errors from a different thread than the data callback (`OutputStall` assumes
//!   one worker thread, as `cpal` 0.18's WASAPI and ALSA hosts have; a wrong guess at worst
//!   reopens a healthy stream after a suspend).

mod backend;
mod device_config;
mod health;
mod streams;

#[cfg(test)]
mod tests;

pub use backend::{CpalBackend, HOTPLUG_POLL_INTERVAL};
