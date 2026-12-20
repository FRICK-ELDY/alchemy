//! Receive-gate verdict counters, token buckets, sliding replay window, and stream tombstones.

use std::time::Instant;

use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;

/// Why a sample did not reach playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// Not a valid `…/audio/{sub}` key for this room.
    BadKey,
    /// Our own publication echoed back.
    OwnEcho,
    /// Not armed (join / key / generation not settled).
    NotArmed,
    /// Fast Discard: sub is muted / blocked / out of range (before AEAD).
    Silenced,
    /// Sub not announced by verified Presence.
    UnknownPeer,
    BudgetRoom,
    BudgetPeer,
    Aead,
    /// Generation changed while the sample was being processed.
    Generation,
    Decode,
    BadPeerKey,
    BadSig,
    PeerCap,
    Replay,
    /// Silenced between Fast Discard and playback hand-off.
    SilencedLate,
    OutOfOrder,
    Codec,
    /// Valid but not playable (late / duplicate in the jitter buffer).
    NotPlayable,
    /// Checkpoint without a matching verified stream.
    NoStream,
    /// Payload longer than any valid audio envelope (rejected before it is copied).
    TooLarge,
}

impl DropReason {
    pub(super) const COUNT: usize = 20;
    pub(super) const fn index(self) -> usize {
        self as usize
    }
}

/// Outcome of [`super::RxPipeline::ingest_lazy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxVerdict {
    /// Frame handed to the jitter buffer (and the report ring).
    Played,
    /// Checkpoint verified and stored.
    Checkpoint,
    Dropped(DropReason),
}

/// Aggregated counters; logged periodically, never per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RxStats {
    pub played: u64,
    pub checkpoints: u64,
    /// Wire bytes of envelopes that reached AEAD open (admitted past Fast Discard / budgets).
    pub bytes_opened: u64,
    /// Nanoseconds spent in Ed25519 frame / checkpoint verify this interval.
    pub verify_ns: u64,
    /// Ed25519 verify **attempts** this interval (frames + checkpoints; includes failures).
    pub verify_count: u64,
    pub(super) dropped: [u64; DropReason::COUNT],
}

impl Default for RxStats {
    fn default() -> Self {
        Self {
            played: 0,
            checkpoints: 0,
            bytes_opened: 0,
            verify_ns: 0,
            verify_count: 0,
            dropped: [0; DropReason::COUNT],
        }
    }
}

impl RxStats {
    pub fn dropped(&self, reason: DropReason) -> u64 {
        self.dropped[reason.index()]
    }

    /// Sum of drops excluding our own echo (which is expected, not a rejection).
    pub fn rejected_total(&self) -> u64 {
        self.dropped
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != DropReason::OwnEcho.index())
            .map(|(_, n)| *n)
            .sum()
    }
}

/// Token bucket (rate per second, 250 ms burst).
#[derive(Debug, Clone, Copy)]
pub(super) struct Bucket {
    tokens: f32,
    cap: f32,
    rate: f32,
    last: Instant,
}

impl Bucket {
    pub(super) fn new(rate_per_sec: u32, now: Instant) -> Self {
        let rate = rate_per_sec as f32;
        let cap = (rate * 0.25).max(2.0);
        Self {
            tokens: cap,
            cap,
            rate,
            last: now,
        }
    }

    pub(super) fn try_take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        self.last = self.last.max(now);
        self.tokens = (self.tokens + dt * self.rate).min(self.cap);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// 64-entry sliding replay window. Bit `i` set = `hi - i` was accepted.
#[derive(Debug, Clone, Copy)]
pub(super) struct ReplayWindow {
    pub(super) hi: Option<u64>,
    mask: u64,
}

impl ReplayWindow {
    pub(super) const fn new() -> Self {
        Self { hi: None, mask: 0 }
    }

    /// Everything up to `hi` counts as seen (released stream resumed).
    pub(super) const fn seen_through(hi: u64) -> Self {
        Self {
            hi: Some(hi),
            mask: u64::MAX,
        }
    }

    /// Everything accepted so far counts as seen and stays so (a flush: a delayed pre-flush
    /// frame must not be admitted behind the high-water mark afterwards).
    pub(super) fn close(&mut self) {
        if self.hi.is_some() {
            self.mask = u64::MAX;
        }
    }

    /// `true` and record when `seq` is new and inside the window; `false` for a replay or a
    /// sequence number older than the window.
    pub(super) fn admit(&mut self, seq: u64) -> bool {
        let Some(hi) = self.hi else {
            self.hi = Some(seq);
            self.mask = 1;
            return true;
        };
        if seq > hi {
            let shift = seq - hi;
            self.mask = if shift >= 64 { 0 } else { self.mask << shift };
            self.mask |= 1;
            self.hi = Some(seq);
            true
        } else {
            let back = hi - seq;
            if back >= 64 || self.mask & (1u64 << back) != 0 {
                false
            } else {
                self.mask |= 1u64 << back;
                true
            }
        }
    }
}

pub(super) struct Retired {
    pub(super) sub: String,
    pub(super) session_pub: [u8; PUBLIC_KEY_LENGTH],
    pub(super) epoch: u64,
    pub(super) hi: u64,
}
