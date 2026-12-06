//! RAM-only voice report ring buffer (x014f): the most recent 60 s of adopted / sent voice frames
//! and their checkpoints, kept only in memory, plus an explicit short-lived report draft.
//!
//! Modules (one guarantee unit per file):
//! - [`config`]: hard ceilings (60 s window, 5 min draft, frame / byte / stream caps)
//! - [`error`]: fail-closed ingest and draft errors
//! - `stream`: per-stream storage (crate-private)
//! - `draft`: draft slot (crate-private)
//! - `pool`: size-classed payload buffer pool (crate-private)
//! - `ring`: [`VoiceClipRingBuffer`] — ingest, eviction, cut, draft lifecycle
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, no file / network I/O API, no external crates (only the in-repo
//!   `alchemy-protocol` path dependency for wire types and limits).
//! - Retention follows the caller's **local monotonic arrival clock**, never the sender's
//!   `timestamp_ms`; hard caps bound memory; leave / sign-out / `Drop` free the audio.
//! - A cut keeps the signed context per `(sender_sub, session_pub, epoch)` and returns the
//!   report container type [`alchemy_protocol::VoiceReportClip`].
//!
//! # Non-guarantees
//! - Proof that the user heard the audio; signature verification (callers verify before ingest).
//! - Physical erasure of RAM, OS swap / crash dumps, retention beyond the caps.
//! - Wiring: Zenoh receive path ([x0151]) and the report UI / HTTP upload ([x0154]).
//!
//! [x0151]: ../../../.workspace/roadmap/slices/x0151-client-zenoh-voice-bus-and-fast-mute.md
//! [x0154]: ../../../.workspace/roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md

#![forbid(unsafe_code)]

pub mod config;
pub mod error;

mod draft;
mod pool;
mod ring;
mod stream;

pub use config::{VoiceClipConfig, DRAFT_TTL_CEILING, WINDOW_CEILING};
pub use error::{DraftError, RingError};
pub use ring::VoiceClipRingBuffer;
pub use stream::Origin;
