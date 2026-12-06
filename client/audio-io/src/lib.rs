//! Alchemy audio device I/O and Opus codec boundary (x0150).
//!
//! The crate turns OS audio devices into **48 kHz / 20 ms (960-sample) frames** and back, and
//! wraps libopus so the rest of the client never sees a device or a codec type. Everything
//! device-specific sits behind [`backend::AudioBackend`]; the always-available
//! [`null::NullAudioBackend`] keeps headless environments (CI, containers, `xr-emulator`, OS
//! permission denial) working.
//!
//! Modules (one guarantee unit per file):
//! - [`ring`]: preallocated lock-free SPSC `f32` ring between audio callbacks and the voice thread
//! - [`resample`]: streaming linear resampler and channel mapping at the device boundary
//! - [`codec`]: Opus encoder / decoder (48 kHz mono, 20 ms, in-band FEC, PLC)
//! - [`receive`]: per-peer Opus decode → jitter buffer glue (FEC / PLC / DTX distinction)
//! - [`gate`]: transmit gate; device changes stop sending until an explicit re-approval
//! - [`send`]: mic frame → VAD/DTX → Opus payload, with mute / mic-test / gate suppression
//! - [`backend`]: device I/O trait and shared types
//! - [`null`]: headless `NullAudioBackend` (also a deterministic test double)
//! - [`cpal_backend`]: `cpal` implementation (WASAPI / ALSA / CoreAudio …)
//! - [`engine`]: [`engine::VoiceIo`] ties a backend, the gate, mic test and fallback together
//! - [`latency`]: local capture → playback latency instrument (target ≤ 60 ms)
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`. libopus is reached only through the safe `opus` crate and OS
//!   audio only through `cpal`; neither is a dependency of `client/app` or `alchemy-audio-core`.
//! - Frames crossing the boundary are exactly 960 mono samples @ 48 kHz (capture / codec) or 960
//!   stereo frames (playback). Frame-length, payload-size and Opus-TOC validation happen before
//!   any payload reaches libopus; malformed payloads return `Err`, never panic.
//! - Audio-callback ↔ voice-thread hand-off uses fixed-size rings: no locks and no heap
//!   allocation in the callbacks after the stream is built.
//! - Mute, mic test (local loopback) and a closed transmit gate never reach the encoder, so
//!   neither network sending nor the report ring ever sees that audio.
//! - A change of the microphone source (selection, reopen, loss, permission denial, route change)
//!   closes the transmit gate until [`engine::VoiceIo::approve_transmit`].
//!
//! # Non-guarantees
//! - Network transport and verification (x0151), UI (x0152).
//! - Bluetooth HFP/A2DP profile switching, acoustic echo cancellation, surround output.
//! - Full tracking of OS default-device changes (platform dependent), high-quality resampling
//!   (linear interpolation only), reordering across the Opus decoder (see [`receive`]).
//! - WAN latency; [`latency`] measures the local path only.

#![forbid(unsafe_code)]

pub mod backend;
pub mod codec;
pub mod cpal_backend;
pub mod engine;
pub mod error;
pub mod gate;
pub mod latency;
pub mod null;
pub mod receive;
pub mod resample;
pub mod ring;
pub mod send;

/// Sample rate of every frame that crosses this crate's boundary.
pub const SAMPLE_RATE: u32 = 48_000;
/// Samples per mono frame (20 ms @ 48 kHz).
pub const FRAME_SAMPLES: usize = 960;
/// Frame duration in milliseconds.
pub const FRAME_MS: f32 = 20.0;
/// Interleaved samples per stereo playback frame.
pub const STEREO_FRAME_SAMPLES: usize = FRAME_SAMPLES * 2;
