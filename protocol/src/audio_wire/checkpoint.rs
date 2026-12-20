use blake3::Hasher;
use ed25519_dalek::VerifyingKey;

use crate::decode_limits::{AUDIO_DIGEST_BYTES, MAX_AUDIO_CHECKPOINT_FRAMES};
use crate::{AudioCheckpoint, AudioFrame};

use super::canonical::{
    canon_frame_view, ctx_wire_len, put_ctx, verify_canon, AudioStreamCtx, AudioWireError, Canon,
    AUDIO_FRAME_SIGN_DOMAIN, CTX_CANON_MAX,
};
use super::view::AudioFrameView;

/// Running BLAKE3 over seq-ordered per-frame canonical bytes (sender + receiver).
///
/// Sender: push every frame it emits in the interval, then [`Self::to_checkpoint`] and sign.
/// Receiver: push **verified** frames whose `seq` is in the checkpoint span, in seq order, then
/// [`audit_checkpoint`].
///
/// A span is bound to **one** stream context `(room_id, sender_sub, session_pub, epoch)`: the first
/// frame fixes it and a frame under any other context is rejected
/// ([`AudioWireError::ContextMismatch`]). Senders must therefore close a checkpoint span at a Room
/// key epoch / session key switch — a span never crosses a stream boundary, matching the stream
/// identity above.
#[derive(Clone)]
pub struct AudioSpanDigest {
    hasher: Hasher,
    count: u32,
    first_seq: u64,
    last_seq: u64,
    /// Stream-context canonical bytes of the first frame (`ctx_len` valid bytes).
    ctx_buf: [u8; CTX_CANON_MAX],
    ctx_len: usize,
}

impl Default for AudioSpanDigest {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSpanDigest {
    pub fn new() -> Self {
        Self {
            hasher: Hasher::new(),
            count: 0,
            first_seq: 0,
            last_seq: 0,
            ctx_buf: [0u8; CTX_CANON_MAX],
            ctx_len: 0,
        }
    }

    /// Start a new span (reuses the hasher; releases the stream-context binding).
    pub fn reset(&mut self) {
        self.hasher.reset();
        self.count = 0;
        self.first_seq = 0;
        self.last_seq = 0;
        self.ctx_len = 0;
    }

    fn ctx_bytes(&self) -> &[u8] {
        &self.ctx_buf[..self.ctx_len]
    }

    /// Absorb `frame` (signature not checked here; verify first on the receive path).
    pub fn push_frame(
        &mut self,
        ctx: &AudioStreamCtx<'_>,
        frame: &AudioFrame,
    ) -> Result<(), AudioWireError> {
        self.push_frame_view(ctx, &frame.view())
    }

    /// [`Self::push_frame`] on a zero-copy [`AudioFrameView`].
    pub fn push_frame_view(
        &mut self,
        ctx: &AudioStreamCtx<'_>,
        frame: &AudioFrameView<'_>,
    ) -> Result<(), AudioWireError> {
        if self.count > 0 && frame.seq <= self.last_seq {
            return Err(AudioWireError::SeqNotIncreasing {
                last: self.last_seq,
                next: frame.seq,
            });
        }
        let next_count = self
            .count
            .checked_add(1)
            .ok_or(AudioWireError::SpanTooLong)?;
        let canon = canon_frame_view(ctx, frame)?;
        self.absorb(&canon, ctx, frame.seq, next_count)
    }

    /// Verify the frame signature **and** absorb it, building the canonical bytes once
    /// (receive hot path). Nothing is absorbed when verification fails.
    pub fn verify_and_push_frame_view(
        &mut self,
        vk: &VerifyingKey,
        ctx: &AudioStreamCtx<'_>,
        frame: &AudioFrameView<'_>,
    ) -> Result<(), AudioWireError> {
        if self.count > 0 && frame.seq <= self.last_seq {
            return Err(AudioWireError::SeqNotIncreasing {
                last: self.last_seq,
                next: frame.seq,
            });
        }
        let next_count = self
            .count
            .checked_add(1)
            .ok_or(AudioWireError::SpanTooLong)?;
        if vk.as_bytes() != ctx.session_pub {
            return Err(AudioWireError::SessionPubMismatch);
        }
        let canon = canon_frame_view(ctx, frame)?;
        verify_canon(vk, ctx, &canon, frame.sig)?;
        self.absorb(&canon, ctx, frame.seq, next_count)
    }

    /// Bind the span to `ctx` (first frame) or reject a different context, then hash `canon`.
    fn absorb(
        &mut self,
        canon: &Canon,
        ctx: &AudioStreamCtx<'_>,
        seq: u64,
        next_count: u32,
    ) -> Result<(), AudioWireError> {
        // Frame canonical bytes = domain | ctx | fields; the ctx part is `ctx_wire_len` long.
        let start = AUDIO_FRAME_SIGN_DOMAIN.len();
        let end = start + ctx_wire_len(ctx);
        let frame_ctx = &canon.as_slice()[start..end];
        if self.count == 0 {
            self.ctx_buf[..frame_ctx.len()].copy_from_slice(frame_ctx);
            self.ctx_len = frame_ctx.len();
            self.first_seq = seq;
        } else if self.ctx_bytes() != frame_ctx {
            return Err(AudioWireError::ContextMismatch);
        }
        self.hasher.update(canon.as_slice());
        self.last_seq = seq;
        self.count = next_count;
        Ok(())
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    /// `(first_seq, last_seq)` pushed so far, or `None` when empty.
    pub fn span(&self) -> Option<(u64, u64)> {
        (self.count > 0).then_some((self.first_seq, self.last_seq))
    }

    /// Current digest (non-consuming; empty span hashes the empty input).
    pub fn digest(&self) -> [u8; AUDIO_DIGEST_BYTES] {
        *self.hasher.finalize().as_bytes()
    }

    /// Unsigned checkpoint for a contiguous span (sender side; sign with
    /// [`super::sign_audio_checkpoint`]).
    pub fn to_checkpoint(&self) -> Result<AudioCheckpoint, AudioWireError> {
        let (start_seq, end_seq) = self.span().ok_or(AudioWireError::EmptySpan)?;
        if self.count > MAX_AUDIO_CHECKPOINT_FRAMES {
            return Err(AudioWireError::SpanTooLong);
        }
        // Contiguous span only: `end - start + 1 == count` (checked; seq may span u64).
        let span = end_seq
            .checked_sub(start_seq)
            .and_then(|d| d.checked_add(1));
        if span != Some(u64::from(self.count)) {
            return Err(AudioWireError::InvalidSpan);
        }
        Ok(AudioCheckpoint {
            start_seq,
            end_seq,
            frame_count: self.count,
            frames_digest: self.digest().to_vec(),
            sig: Vec::new(),
        })
    }
}

/// Outcome of comparing a (signature-verified) checkpoint with locally collected frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointAudit {
    /// No checkpoint arrived: the span is **unauditable** (not evidence of tampering).
    NoCheckpoint,
    /// Fewer frames than the checkpoint counts: unauditable (drop cause unknown).
    Incomplete { expected: u32, collected: u32 },
    /// All frames present and the digest matches.
    Verified,
    /// Exactly the signed span `[start_seq, end_seq]` was collected, all frames present, but the
    /// digest differs: the frames are inconsistent with what the sender signed.
    DigestMismatch,
    /// The collected frames do not cover exactly `[start_seq, end_seq]` (e.g. out-of-span frames
    /// were pushed). This is a **caller error**, never evidence about the sender; re-collect.
    SpanMismatch,
    /// The frames were collected under a different stream context than the checkpoint is audited
    /// under (e.g. a span that straddled an epoch switch). **Caller error**, not sender evidence.
    ContextMismatch,
}

/// Audit a span. `ckpt` must already pass [`super::verify_audio_checkpoint`] under `ctx`; `collected`
/// must hold the verified frames of `[start_seq, end_seq]` (only those) in seq order, all under
/// `ctx`.
///
/// Only [`CheckpointAudit::DigestMismatch`] is a statement about the sender; every other
/// non-`Verified` outcome means "unauditable" or "caller fed the wrong frames / context".
pub fn audit_checkpoint(
    ckpt: Option<&AudioCheckpoint>,
    collected: &AudioSpanDigest,
    ctx: &AudioStreamCtx<'_>,
) -> CheckpointAudit {
    let Some(ckpt) = ckpt else {
        return CheckpointAudit::NoCheckpoint;
    };
    if collected.count() < ckpt.frame_count {
        return CheckpointAudit::Incomplete {
            expected: ckpt.frame_count,
            collected: collected.count(),
        };
    }
    // The ctx bytes of `ctx` (after a domain of the same length, which `absorb` also skips).
    let ctx_matches = {
        let mut c = Canon::new();
        match put_ctx(&mut c, AUDIO_FRAME_SIGN_DOMAIN, ctx) {
            Ok(()) => &c.as_slice()[AUDIO_FRAME_SIGN_DOMAIN.len()..] == collected.ctx_bytes(),
            Err(_) => false,
        }
    };
    if !ctx_matches {
        return CheckpointAudit::ContextMismatch;
    }
    if collected.span() != Some((ckpt.start_seq, ckpt.end_seq)) {
        // Includes `count > frame_count` (seq is strictly increasing, so extra frames lie
        // outside the signed span).
        return CheckpointAudit::SpanMismatch;
    }
    if ckpt.frames_digest == collected.digest() {
        CheckpointAudit::Verified
    } else {
        CheckpointAudit::DigestMismatch
    }
}

/// How consecutive verified frames relate (DTX silence vs real loss).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeqStep {
    /// `seq + 1` and `capture_tick + 1`.
    Contiguous,
    /// `seq + 1` but `capture_tick` jumped: DTX / no speech (nothing was lost).
    DtxSilence { silent_ticks: u64 },
    /// `seq` skipped: frames were dropped (queue, network, …).
    MissingFrames { missing: u64 },
    /// Duplicate / reordered `seq`, non-advancing `capture_tick`, or a `seq` advance larger than
    /// the `capture_tick` advance (impossible for an honest sender: each sent frame consumes at
    /// least one tick), so the implied loss is **not** trusted.
    Stale,
}

/// Classify `next` against `prev` (both from verified frames of the same stream).
pub fn classify_seq_step(prev_seq: u64, prev_tick: u64, next_seq: u64, next_tick: u64) -> SeqStep {
    if next_seq <= prev_seq || next_tick <= prev_tick {
        return SeqStep::Stale;
    }
    // Both strictly advance. Honest senders spend >= 1 tick per frame: tick_delta >= seq_delta.
    if next_tick - prev_tick < next_seq - prev_seq {
        return SeqStep::Stale;
    }
    // `next_seq > prev_seq`, so `prev_seq + 1` cannot overflow.
    if next_seq == prev_seq + 1 {
        if next_tick == prev_tick + 1 {
            SeqStep::Contiguous
        } else {
            SeqStep::DtxSilence {
                silent_ticks: next_tick - prev_tick - 1,
            }
        }
    } else {
        SeqStep::MissingFrames {
            missing: next_seq - prev_seq - 1,
        }
    }
}
