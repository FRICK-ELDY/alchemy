//! Per-stream storage for the live ring (x014f). Crate-private: one guarantee unit — a stream's
//! frames / checkpoints are held in arrival (= `seq`) order with fixed-size, `Copy`-able metadata.
//!
//! Layout note (data-oriented): the hot path is a single `push_back` / `pop_front` of a flat
//! entry; the only heap payload is the Opus bytes, which come from a recycled buffer pool.

use std::collections::VecDeque;
use std::mem::size_of;
use std::time::{Duration, Instant};

use alchemy_protocol::audio_wire::AudioStreamCtx;
use alchemy_protocol::decode_limits::AUDIO_DIGEST_BYTES;
use alchemy_protocol::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};

/// Whether a stream was received from a peer or sent by the local user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Verified frame adopted for playback.
    Received,
    /// Signed frame the local user actually sent into the room.
    Sent,
}

pub(crate) struct FrameEntry {
    /// Local monotonic arrival time. The sender's `timestamp_ms` is stored only so the signed
    /// bytes can be reproduced; it never influences retention.
    pub arrived: Instant,
    pub seq: u64,
    pub capture_tick: u64,
    pub timestamp_ms: u64,
    pub codec: i32,
    pub sig: [u8; SIGNATURE_LENGTH],
    pub payload: Vec<u8>,
}

pub(crate) struct CkptEntry {
    pub arrived: Instant,
    pub start_seq: u64,
    pub end_seq: u64,
    pub frame_count: u32,
    pub digest: [u8; AUDIO_DIGEST_BYTES],
    pub sig: [u8; SIGNATURE_LENGTH],
}

/// Accounted bytes of one frame: fixed entry + payload buffer (allocator overhead excluded).
/// Pass the buffer's **capacity** for a live entry (what is actually held; a pooled buffer may be
/// larger than the payload) and the length for an exact-size copy (a cut).
pub(crate) const fn frame_cost(payload_bytes: usize) -> usize {
    size_of::<FrameEntry>() + payload_bytes
}

/// Accounted bytes of one checkpoint.
pub(crate) const CKPT_COST: usize = size_of::<CkptEntry>();

/// Retained while `now - arrived <= window`; older entries are expired.
pub(crate) fn expired(now: Instant, arrived: Instant, window: Duration) -> bool {
    now.saturating_duration_since(arrived) > window
}

pub(crate) struct StreamState {
    pub origin: Origin,
    pub sender_sub: String,
    pub session_pub: [u8; PUBLIC_KEY_LENGTH],
    pub epoch: u64,
    pub frames: VecDeque<FrameEntry>,
    pub ckpts: VecDeque<CkptEntry>,
    pub last_frame_seq: Option<u64>,
    pub last_ckpt_start: Option<u64>,
    /// Accounted bytes of this stream's entries (same accounting as the ring total).
    pub bytes: usize,
}

impl StreamState {
    /// `ctx.session_pub` length is validated by the caller.
    pub fn new(
        origin: Origin,
        ctx: &AudioStreamCtx<'_>,
        session_pub: [u8; PUBLIC_KEY_LENGTH],
    ) -> Self {
        Self {
            origin,
            sender_sub: ctx.sender_sub.to_owned(),
            session_pub,
            epoch: ctx.epoch,
            frames: VecDeque::new(),
            ckpts: VecDeque::new(),
            last_frame_seq: None,
            last_ckpt_start: None,
            bytes: 0,
        }
    }

    pub fn matches(&self, origin: Origin, ctx: &AudioStreamCtx<'_>) -> bool {
        self.origin == origin
            && self.epoch == ctx.epoch
            && self.sender_sub == ctx.sender_sub
            && self.session_pub[..] == *ctx.session_pub
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty() && self.ckpts.is_empty()
    }

    /// Arrival time of the newest entry (stream activity).
    pub fn newest(&self) -> Option<Instant> {
        match (self.frames.back(), self.ckpts.back()) {
            (Some(f), Some(c)) => Some(f.arrived.max(c.arrived)),
            (Some(f), None) => Some(f.arrived),
            (None, Some(c)) => Some(c.arrived),
            (None, None) => None,
        }
    }
}
