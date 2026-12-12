//! Re-export of [`alchemy_client_core::gizmo`] (moved in P2-1 / W5).
//!
//! Call sites pass monotonic milliseconds into [`GizmoRuntime::tick_pointer`] /
//! [`GizmoRuntime::tick_two_hand`] (see [`gizmo_now_ms`]).
//!
//! Glob re-export matches S27 (`pending_edits` / `undo_stack`): keeps `#[cfg(test)]`
//! helpers visible to app tests and avoids an explicit list that bitrots when
//! client-core adds pub items. Primary crate surface is listed in
//! `alchemy_client_core::lib` `pub use gizmo::{...}`.

#![forbid(unsafe_code)]

pub use alchemy_client_core::gizmo::*;

use std::sync::OnceLock;
use std::time::Instant;

/// Process-local monotonic milliseconds for Gizmo scrub throttling (no Instant in client-core).
#[inline]
pub fn gizmo_now_ms() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}
