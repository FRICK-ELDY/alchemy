//! Room lifecycle: Zenoh open/close, join, bus start, token refresh, Leave.
//!
//! Guarantees:
//! - Explicit Leave + Zenoh liveliness on join/logout (x0019); Intent TTL is host fallback
//! - `close_zenoh` uses `session.close()` (not Drop alone) so bus threads holding clones stop
//! - Access + Room Token auto-refresh at ~80% TTL while joined (x0021 P1-1); pending Intent
//!   session commit respects backoff; guest ≈15s `room_key_epoch` probe + AEAD-fail nudge
//!   (x007e; host seal cadence)
//! - Intent Ed25519 session minted before guest Room Token fetch so `cnf.spk` matches bind
//!   `session_pub` (x003e)
//! - `ensure_room_bus` idempotent via `room_bus_started`; spawn failure clears the flag
//! - Frame subscribe is exclusive (x00c5/x00c6): default Moore per-key ≤27 cell mainline
//!   (Room frame **not** subscribed; wire center follow + enter snapshot + exit prune).
//!   `ALCHEMY_ROOM_FRAME=1` opts into Room `…/frame` only
//! - Reopen after join when `mtls_reopen_pending`, session slot empty, **or** held session
//!   is already `is_closed()` (x0068 / #525 — closed Some must not skip open)
//! - While `room_bus_started`, soft refresh skips CSR and disk PEM rewrite (Token / epoch
//!   only). PEMs apply on next open / Leave→Join / `mtls_reopen` — mid-flight reopen is
//!   not done (full close orphans Intent → Presence TTL / liveliness Delete). NotAfter hang
//!   across a long live session is **not** guaranteed
//! - Epoch probe (~15s) uses `GET …/room_key_epoch` (x00d2). Same-epoch success skips
//!   `/tokens` (no `jti` churn / Presence reclaim). `/tokens` runs when epoch advances,
//!   soft-TTL / pending rotate is due, **or** the probe HTTP fails (soft-fail to legacy
//!   path; same policy as host credential worker).
//! - Join starts a mesh-remount worker: Manifest blake3 jobs → assets GET →
//!   `try_apply_world_remount` upsert per blake3 (x007d / #354 multi-GLB)
//! - In-flight remount after Leave / host-generation reset is discarded via
//!   `try_apply_world_remount` (generation + `wire_cap` + remounted/status under pending lock);
//!   Leave empty shell is not overwritten; stale remounted-set write-back cannot skip re-Join
//!
//! Non-guarantees: wire decode/verify (see `bus::*`), GPU buffer upload (surfaces poll
//! `pending_world_mesh`), mid-GET cancel of the HTTP request itself, GET failure retry for the
//! same blake3 within a session (sticky until Leave / re-Join), Steal, email verify UI,
//! Quest standalone.

mod bus;
mod join;
mod remount;
#[cfg(test)]
mod tests;
mod texture_fetch;
mod token_refresh;

pub use bus::{bind_room_after_join, close_zenoh};
pub use join::{install_host_inventory_token, join_room_with_access, leave_room};
pub(crate) use token_refresh::spawn_token_refresh;

#[cfg(test)]
pub(crate) use bus::{frame_subscribe_mode, FrameSubscribeMode};
