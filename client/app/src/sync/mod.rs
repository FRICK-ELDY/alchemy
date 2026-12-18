//! Client-side frame mirrors, interpolation clock, local prediction, and edit/intent session sync.
//!
//! Guarantees:
//! - [`epoch_mirror`] / [`epoch_view`] / [`mvcc_mirror`] ingest verified applied frames into
//!   display-frozen Epoch / MVCC faces and GPU interpolation buffers.
//! - [`sim_jitter`] provides the host-time playhead interpolation clock with wall-clock fallback.
//! - [`owned_prediction`] and [`pending_local_ops`] perform Ring-3 display-only lag compensation
//!   (Keep / Blend / Snap) against host authority without mutating published Epoch sheets.
//! - [`intent_session`] owns the client Ed25519 session key and `control_seq` for Input/Edit puts.
//! - [`soft_lease_hint`] caches short-lived SoftLease holder hints from `EditCommit`.
//!
//! Non-guarantees:
//! - Zenoh publish/subscribe transport (lives in [`crate::bus`]).
//! - Authoritative physics / CRDT persistence (lives in `host-server` and `shared-sim`).

#![forbid(unsafe_code)]

pub mod epoch_mirror;
pub mod epoch_view;
pub mod intent_session;
pub mod mvcc_mirror;
pub mod owned_prediction;
pub mod pending_local_ops;
pub mod sim_jitter;
pub mod soft_lease_hint;
