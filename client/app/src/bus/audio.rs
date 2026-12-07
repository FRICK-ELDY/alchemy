//! Client wiring of the voice bus (x0151 / x0154): production device choice + [`SharedState`] as
//! the [`alchemy_voice_bus::audio_env::VoiceEnv`].
//!
//! Guarantees: the gate, send path and threads are [`alchemy_voice_bus::audio`]'s; this unit only
//! picks the device layer (real `cpal`, or headless for `ALCHEMY_VOICE_BACKEND=null` / the
//! `xr-emulator` build). Audio failure never fails the room bus (callers log the error).
//!
//! Non-guarantees: that the OS grants microphone access, device selection UI (x0152).

use std::sync::Arc;

use alchemy_audio_io::engine::{VoiceIo, VoiceIoConfig};
use alchemy_voice_bus::audio::{spawn_audio_bus_with, VoiceIoFactory};
use anyhow::Result;

use crate::scene::SharedState;

/// Production device layer: real `cpal` devices, or headless when `ALCHEMY_VOICE_BACKEND=null`
/// or the build is the `xr-emulator`.
pub(crate) fn default_io_factory() -> VoiceIoFactory {
    Box::new(|| {
        let headless = cfg!(feature = "xr-emulator")
            || std::env::var("ALCHEMY_VOICE_BACKEND")
                .map(|v| v.eq_ignore_ascii_case("null"))
                .unwrap_or(false);
        let (io, report) = if headless {
            VoiceIo::open_null(VoiceIoConfig::default())
        } else {
            VoiceIo::open_default(VoiceIoConfig::default())
        };
        log::info!(
            "voice io: backend={:?} input_active={} output_active={} fell_back={}",
            report.backend,
            report.input.is_active(),
            report.output.is_active(),
            report.fell_back_from.is_some()
        );
        io
    })
}

/// Start the voice bus for the room `shared` has just joined.
pub(crate) fn spawn_audio_bus(session: zenoh::Session, shared: Arc<SharedState>) -> Result<()> {
    spawn_audio_bus_with(session, shared, default_io_factory())
}
