//! Functional E2E scenarios for `voice-e2e-probe` (x0154 Phase 2a + 2b).
//!
//! Each child module owns one scenario group's assertions against the live Compose stack:
//! - [`core_voice`]: Phase 2a scenarios 1–5 (Hear, Spoof, Minor/audit, Report, Mute)
//! - [`key_epoch`]: Phase 2b scenario 6 (room AEAD key epoch rotation)
//! - [`relay_disconnect`]: Phase 2b scenario 7 (Relay stop/restart, no P2P, no auto-resume)
//! - [`tos_reprompt`]: Phase 2b scenario 8 (ToS version bump, re-consent gate, clip-less report)

mod core_voice;
mod key_epoch;
mod relay_disconnect;
mod tos_reprompt;

pub(crate) use core_voice::{check_minor_and_audit, run_core_scenarios};
pub(crate) use key_epoch::run_key_epoch_scenario;
pub(crate) use relay_disconnect::run_relay_disconnect_scenario;
pub(crate) use tos_reprompt::run_tos_reprompt_scenario;
