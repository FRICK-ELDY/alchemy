//! Zenoh voice bus: receive subscriber thread + 20 ms voice thread (x0151).
//!
//! Guarantees:
//! - One drop-oldest `RingChannel` subscriber on `…/audio/*` bounds the room-wide receive queue;
//!   overload loses the **oldest** audio first and never blocks space sync or the audio device
//!   (the subscriber thread only runs the gate in `audio_rx`; device callbacks are
//!   lock-free rings owned by `audio-io`).
//! - Publishing uses `CongestionControl::Drop` on `…/audio/{local_sub}`; the send path is
//!   `audio_tx` (mic unmuted + transmit gate open + armed only).
//! - Both threads hold Zenoh handles that only keep a `WeakSession` (the strong `Session` clone
//!   is dropped after declaring), so closing the session ends them; they also stop when the
//!   [`crate::voice_control::VoiceControl`] lifecycle moves on (Leave or a newer
//!   [`spawn_audio_bus_with`]), at which point the voice thread drops its audio streams. The
//!   report ring is cleared by [`crate::voice_control::leave_room`].
//! - Audio failure never fails the room bus: [`spawn_audio_bus_with`] errors are logged by the
//!   caller.
//! - Rejections are aggregated and logged every [`crate::GATE_LOG_INTERVAL`] (counts only; no
//!   audio, keys or URLs); the same counters go to [`crate::audio_env::VoiceEnv::on_rx_stats`].
//! - A lost or unavailable playback stream is reopened by the voice thread (backoff) and its
//!   loss / reopen is logged; see `watch::OutputWatch`.
//!
//! Non-guarantees: delivery or ordering on the wire, latency over WAN (TCP), device selection UI
//! (x0152), that the OS grants microphone access, `ZENOH` ACL decisions, and microphone recovery
//! (a lost capture stream is logged only; reopening it needs a new transmit approval). Relay loss
//! (x0154 Phase 2b) is detected by `routers_zid` going empty after a prior sighting (and by a
//! Failed put while live); sub-tick flaps that never present an empty sample are not guaranteed
//! to mute. Neither path opens a peer / P2P link.

mod bus;
#[cfg(any(test, feature = "test-support"))]
mod tx_hook;
mod watch;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub use bus::spawn_audio_bus_with_tx_hook;
pub use bus::{spawn_audio_bus_with, VoiceIoFactory};
#[cfg(any(test, feature = "test-support"))]
pub use tx_hook::{TxAction, TxHook};
