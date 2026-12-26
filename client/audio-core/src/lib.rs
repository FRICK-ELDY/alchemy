//! Alchemy audio DSP safety core (x014e): Pure Rust, real-time-callback safe.
//!
//! Modules (one guarantee unit per file):
//! - [`limiter`]: peak hard limiter (`-1.0 dBFS`) + `NaN`/`Inf` zeroing
//! - [`jitter`]: per-peer ordered jitter buffer + [`jitter::ConcealSource`] hook
//! - [`send`]: VAD + noise gate + simple AGC + DTX decision
//! - [`speaking`]: receiver-side RMS speech flag for the speaker indicator (x0152)
//! - [`pitch`]: chrome-meter F0 estimate (autocorrelation; ~100–400 Hz @ 20 ms)
//! - [`spatial`]: 3D distance attenuation + stereo pan
//! - [`shield`]: non-friend proximity shield (voice gain / avatar opacity), minor-forced
//! - [`mixer`]: per-peer / master volume, ramped gains, immediate mute, final limiter
//! - `kernels` (crate-private): mix / limiter / distance-batch DSP with optional `simd`
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`. Default features have no external dependencies; optional
//!   feature `simd` links human-approved `fearless_simd` (s-1096) for mix / limiter
//!   kernels. Distance batch production stays scalar (AoS gather SIMD was slower).
//!   wasm32 builds without simd128 use the crate's scalar fallback.
//! - Hot-path functions (`push`, `pop_into`, `process`, `mix_frame`) allocate nothing,
//!   take no locks, and do no I/O; all buffers are sized at construction.
//! - Final mix output is finite and at or below the limiter ceiling.
//!
//! # Non-guarantees
//! - OS audio devices and the Opus codec (x0150), Zenoh transport (x0151), UI / avatar
//!   rendering (x0152).
//! - HRTF, reverb, AEC, ML noise suppression; musical-instrument pitch accuracy.
//! - Real sound pressure or hearing safety; only digital sample values are bounded.
//! - Friend status and age verification (callers pass [`shield::PeerTrust`] / [`shield::AgeTier`]).

#![forbid(unsafe_code)]

pub mod jitter;
pub(crate) mod kernels;
pub mod limiter;
pub mod mixer;
pub mod pitch;
pub mod send;
pub mod shield;
pub mod spatial;
pub mod speaking;
