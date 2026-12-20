//! [`VoiceIo`]: one backend, the transmit gate, mic test and headless fallback in one place.
//!
//! # Guarantees
//! - **Headless start-up never fails.** If the preferred backend cannot open *either* direction,
//!   [`VoiceIo`] falls back to [`crate::null::NullAudioBackend`] and says so in [`OpenReport`]. If
//!   only one direction fails (e.g. microphone permission denied but speakers work) the other keeps
//!   working and the failure is reported per direction with its [`crate::error::DeviceFault`].
//! - **The microphone never resumes sending by itself.** Selecting another input, reopening it,
//!   device loss, permission denial and OS route changes all close the
//!   [`crate::gate::TransmitGate`]; only [`VoiceIo::approve_transmit`] reopens it, and only while
//!   a real input stream is active.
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

mod capture_playback;
mod lifecycle;

#[cfg(test)]
mod tests;

pub use lifecycle::{ApproveError, IoCounters, OpenReport, StreamState, VoiceIo, VoiceIoConfig};
