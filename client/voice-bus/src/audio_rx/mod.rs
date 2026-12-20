//! Voice receive gate + per-peer playback state + final mix (x0151).
//!
//! Gate order for one `…/audio/{sub}` sample (each step drops and counts, never logs a frame):
//! 1. key-expression shape / own echo
//! 2. **Fast Discard** — `sub` silenced (mute / block / out of range): dropped before AEAD,
//!    decode, DSP or the report ring
//! 3. Presence-known peer (cheap map lookup, done early so unknown subs cannot allocate state)
//!    and the room / per-peer verification budgets
//! 4. ciphertext ceiling + audio-only AEAD open with the **live** key (no dual-open)
//! 5. decode limits (borrowed view, no allocation)
//! 6. Ed25519 against the **key-segment `sub`'s Presence `session_pub`** and the opened epoch
//! 7. bounded replay window + playout deadline (state is updated only after step 6)
//! 8. audibility re-check on the verified `sub`, then Opus decode → jitter buffer → report ring
//!
//! Guarantees:
//! - A frame signed by anyone other than the Presence `session_pub` of the key-segment `sub`
//!   fails step 6: a muted peer cannot slip through by using someone else's key expression.
//! - Per-peer state (decoder, jitter buffer, replay window) is created only after a signature
//!   verified, and at most [`pipeline::MAX_PEERS`] exist.
//! - [`RxPipeline::mix_frame`] re-reads the silence state for every peer on every tick; a peer
//!   silenced meanwhile contributes nothing and its queued audio is flushed (also when it was
//!   un-silenced again before the mix ran, see [`crate::voice_control`]).
//! - Steady-state ingest + mix (open → decode view → verify → jitter → report ring → mix) reuses
//!   buffers and does not allocate per frame once pools / queues are warm (pinned by a test with
//!   fixed-size packets; the report ring's size-class pool may allocate once when a packet first
//!   lands in a new class).
//! - Overload drops: the room queue is a drop-oldest ring (see `audio`), and the room / per-peer
//!   token buckets reject excess frames **before** AEAD / signature work.
//!
//! Non-guarantees: sender identity beyond host-signed Presence, reordering of already decoded
//! packets (see `audio-io::receive`), loss recovery guarantees, and protection of a peer's
//! per-peer budget from a flood that spoofs its key segment (the room budget still bounds CPU).

mod gate;
mod guard;
mod mix;
mod pipeline;
mod ring_slot;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub use guard::RxVerdict;
pub use guard::{DropReason, RxStats};
#[cfg(test)]
pub use pipeline::MAX_PEERS;
pub use pipeline::{RxConfig, RxPipeline};
pub use ring_slot::RingSlot;
