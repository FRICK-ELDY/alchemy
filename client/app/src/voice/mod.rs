//! Per-account voice runtime, local block persistence, and voice-report flow.
//!
//! Guarantees:
//! - [`control`] owns per-account voice runtime lifecycle (`on_room_left` / `on_sign_out` /
//!   persisted block re-application).
//! - [`block_prefs`] persists per-account blocked peer lists as local JSON without voice samples.
//! - [`report`] and [`report_api`] implement the UI-free two-step voice-report confirmation and
//!   idempotent HTTPS submission.
//!
//! Non-guarantees:
//! - Zenoh audio transport / device I/O wiring (lives in [`crate::bus::audio`] and
//!   `alchemy_voice_bus`).
//! - Dash UI rendering (lives in [`crate::system_ui`]).

#![forbid(unsafe_code)]

pub mod block_prefs;
pub mod control;
pub mod report;
pub mod report_api;
