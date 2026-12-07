//! Zenoh voice bus (x0151 / x0152): receive gate, send path, final mix and the local voice policy
//! they read. Extracted from the GUI client (x0154 Phase 2a) so the Compose voice E2E probe runs
//! the **same** verification and mute code as the client instead of a re-implementation.
//!
//! Modules (one guarantee unit per file):
//! - [`audio`]: subscriber thread + 20 ms voice thread ([`audio::spawn_audio_bus_with`])
//! - [`audio_env`]: what the bus needs from its host ([`audio_env::VoiceEnv`])
//! - `audio_rx` (crate-private; verdict counters re-exported as [`RxStats`] / [`DropReason`]):
//!   receive gate (AEAD → Ed25519 → replay → mute re-check) + jitter + mix
//! - `audio_tx` (crate-private): send path (encode → sign → seal → checkpoints)
//! - [`voice_control`]: mute / block / audible-range policy, microphone and lifecycle flags
//! - [`friend_cache`]: fail-closed friend relations for the personal-space shield
//! - [`peer_presence`]: Presence-announced `(entity, session_pub)` per remote `sub`
//! - `test_support` (feature `test-support`): scriptable env, simulated speakers, headless device.
//!   The client requests it only as a dev-dependency (its unit tests). Cargo unifies features
//!   across a workspace build, so `cargo build --workspace` may still compile it into the client
//!   binary (unused there); `cargo build -p client` does not. Non-test client code must not use it.
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`; no new external crate beyond what the client already depends on.
//! - The crate knows nothing about the GUI, rooms or HTTP: the host supplies keys, Presence and
//!   signing through [`audio_env::VoiceEnv`].
//!
//! # Non-guarantees
//! - Room lifecycle, Room Token / key refresh, Presence delivery (the host's job).
//! - Anything `audio_env::VoiceEnv` implementations get wrong (e.g. a stale peer table).

#![forbid(unsafe_code)]

use std::time::Duration;

pub mod audio;
pub mod audio_env;
mod audio_rx;
mod audio_tx;
pub mod friend_cache;
pub mod peer_presence;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod voice_control;

pub use audio_rx::{DropReason, RxStats};

/// Interval for aggregated receive / send counter logs (and [`audio_env::VoiceEnv::on_rx_stats`]).
pub const GATE_LOG_INTERVAL: Duration = Duration::from_secs(5);
