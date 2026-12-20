//! Per-peer ordered jitter buffer over decoded PCM frames, with a codec-agnostic
//! concealment hook.
//!
//! The buffer is indexed by the signed, stream-local `capture_tick` (20 ms units, advances
//! during DTX) and uses `seq` to tell DTX silence from real loss (x0149):
//! - missing tick, but the next buffered frame has `seq == last_played_seq + 1`
//!   → DTX silence (no concealment);
//! - missing tick with a `seq` gap (or nothing buffered after it) → loss → bounded concealment.
//!
//! # Guarantees
//! - Fixed capacity (= hard upper bound on playout delay); all storage is allocated in
//!   [`JitterBuffer::new`]. `push` / `pop_into` never allocate, lock, or block.
//! - Late and duplicate frames are rejected; frames beyond the window evict the oldest.
//! - Concealment is bounded in both count (`max_conceal_consecutive`) and rate
//!   (`conceal_window_max` per `conceal_window_frames`). When the hook is absent, refuses,
//!   or the budget is exhausted, a single click-free fade-out is played, then silence.
//! - Long underruns return the buffer to idle so the next talk-spurt re-primes.
//!
//! # Non-guarantees
//! - Decoding / authentication (callers push already verified, decoded PCM).
//! - Adaptive delay: the target delay is fixed per buffer.
//! - Detecting the end of a talk-spurt: with no later frame buffered, a missing frame is
//!   indistinguishable from a stall, so at most `max_conceal_consecutive` frames are
//!   concealed before fading out.

mod buffer;
mod playout;

#[cfg(test)]
mod tests;

pub use buffer::{
    JitterBuffer, JitterConfig, JitterConfigError, JitterStats, MAX_BUFFER_SAMPLES, MAX_TICK,
};
pub use playout::{ConcealSource, NoConceal, PopOutcome, PushOutcome};
