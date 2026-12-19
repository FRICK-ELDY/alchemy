//! Voice-report intake parser for the `voice-report-intake --serve` Port (x0153).
//!
//! Turns the raw bytes of a [`VoiceReportClip`] into a compact, length-framed **reply** the
//! `world-server` (OTP) side consumes. The Port parses, bounds and digests; **OTP owns the
//! attribution against the issuance ledger and the Ed25519 verification** (`:crypto`), so a
//! single process never both claims and confirms a sender.
//!
//! # Guarantees
//! - Input is bounded before anything else: [`crate::decode_limits::decode_voice_report_clip_checked`]
//!   (byte ceiling → allocation-free count pre-scan → prost decode → post-decode shape checks),
//!   so a hostile body cannot allocate more than the documented ceilings.
//! - Per stream `(sender_sub, session_pub, epoch)` (a stream identity may appear once): frames are
//!   sorted by `seq`; a repeated `seq`, a non-advancing `capture_tick`, a `seq` advance larger
//!   than the tick advance ([`SeqStep::Stale`]), a weak (small-order) `session_pub`, overlapping
//!   checkpoints and empty streams are **rejected** with a stable code.
//! - For every frame and checkpoint the reply carries the exact **canonical signing bytes**
//!   (`alchemy/audio/v1|…` / `alchemy/audio-ckpt/v1|…`, [`crate::audio_wire`]) plus the signature,
//!   so the verifier checks signatures over the same bytes the sender signed (no re-encode).
//! - Each checkpoint is audited with [`audit_checkpoint`] over **exactly** the frames of its span
//!   (digest is BLAKE3, computed here because OTP has no BLAKE3): `Verified` only when every
//!   frame of the span is present and the digest matches; `DigestMismatch` is a statement about
//!   the sender; `Incomplete` (missing frames) is "unauditable", never "verified".
//! - Missing-frame statistics ([`classify_seq_step`]): real `seq` gaps are counted separately
//!   from DTX silence (`capture_tick` jumps with consecutive `seq`).
//! - `clip_blake3` is BLAKE3 over the **entire request body** (what the quarantine stores).
//!
//! # Non-guarantees
//! - Signatures are **not** verified here. The audit codes are only meaningful once the caller has
//!   verified every frame / checkpoint signature of the clip (OTP rejects the whole clip on any
//!   failure before it trusts them).
//! - Whether `session_pub` / `epoch` belong to the claimed `sender_sub` (issuance ledger, OTP),
//!   real presence / hearing / speaking, true wall-clock time, or why frames are missing.
//!
//! # Reply layout (all integers big-endian; matches `World.Moderation.VoiceReportIntake`)
//! ```text
//! "VR1" | clip_blake3[32] | u32 total_frames | u16 len(room_id) | room_id | u16 stream_count
//! stream*:
//!   u16 len(sender_sub) | sender_sub | session_pub[32] | u64 epoch
//!   | u64 ts_min | u64 ts_max | u64 tick_min | u64 tick_max
//!   | u64 missing_frames | u64 dtx_silent_ticks | u32 frame_count | u32 verified_frames
//!   frame*:  u64 seq | u64 capture_tick | u64 timestamp_ms | u16 len(canon) | canon | sig[64]
//!   u16 checkpoint_count
//!   ckpt*:   u64 start_seq | u64 end_seq | u32 frame_count | u8 audit | u16 len(canon) | canon | sig[64]
//! ```
//! Soft errors use the Port convention `"!" + code + ": " + detail` (see [`IntakeError::code`]).

use crate::audio_wire::{
    audio_checkpoint_signing_bytes, audio_frame_signing_bytes, audit_checkpoint, classify_seq_step,
    parse_session_pub, AudioSpanDigest, AudioStreamCtx, AudioWireError, CheckpointAudit, SeqStep,
};
use crate::decode_limits::{decode_voice_report_clip_checked, CheckedDecodeError};
use crate::wire_crypto::PUBLIC_KEY_LENGTH;
use crate::{AudioCheckpoint, AudioFrame, VoiceReportStream};

/// Reply marker (never starts with the soft-error prefix `!`).
pub const REPLY_MAGIC: &[u8; 3] = b"VR1";

/// Checkpoint audit codes carried in the reply.
pub mod audit_code {
    /// Every frame of the span present and the digest matches.
    pub const VERIFIED: u8 = 0;
    /// Every frame of the span present but the digest differs (statement about the sender).
    pub const DIGEST_MISMATCH: u8 = 1;
    /// Some frames of the span are not in the clip: unauditable.
    pub const INCOMPLETE: u8 = 2;
    /// The collected frames do not cover exactly the signed span (cannot occur from this parser;
    /// kept so the mapping is total).
    pub const SPAN_MISMATCH: u8 = 3;
    /// Stream context mismatch (cannot occur from this parser; kept so the mapping is total).
    pub const CONTEXT_MISMATCH: u8 = 4;
}

/// Why a body was rejected. [`Self::code`] is the stable machine-readable label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntakeError {
    /// Body byte ceiling, count ceilings, post-decode shape limits or protobuf decode failed.
    Decode(String),
    EmptyClip,
    EmptyStream,
    InvalidRoomId,
    DuplicateStream,
    DuplicateSeq {
        seq: u64,
    },
    /// Non-advancing `capture_tick`, or `seq` advanced further than `capture_tick`.
    InconsistentSeqTick {
        prev_seq: u64,
        next_seq: u64,
    },
    WeakSessionPub,
    InvalidSessionPub,
    CheckpointOverlap {
        start_seq: u64,
    },
    InvalidFrame(String),
    InvalidCheckpoint(String),
}

impl IntakeError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Decode(_) => "decode_failed",
            Self::EmptyClip => "empty_clip",
            Self::EmptyStream => "empty_stream",
            Self::InvalidRoomId => "invalid_room_id",
            Self::DuplicateStream => "duplicate_stream",
            Self::DuplicateSeq { .. } => "duplicate_seq",
            Self::InconsistentSeqTick { .. } => "inconsistent_seq_tick",
            Self::WeakSessionPub => "weak_session_pub",
            Self::InvalidSessionPub => "invalid_session_pub",
            Self::CheckpointOverlap { .. } => "checkpoint_overlap",
            Self::InvalidFrame(_) => "invalid_frame",
            Self::InvalidCheckpoint(_) => "invalid_checkpoint",
        }
    }
}

impl std::fmt::Display for IntakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode(why) | Self::InvalidFrame(why) | Self::InvalidCheckpoint(why) => {
                write!(f, "{}: {why}", self.code())
            }
            Self::DuplicateSeq { seq } => write!(f, "{}: seq {seq}", self.code()),
            Self::InconsistentSeqTick { prev_seq, next_seq } => {
                write!(f, "{}: seq {prev_seq} -> {next_seq}", self.code())
            }
            Self::CheckpointOverlap { start_seq } => {
                write!(f, "{}: start_seq {start_seq}", self.code())
            }
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for IntakeError {}

impl From<CheckedDecodeError> for IntakeError {
    fn from(e: CheckedDecodeError) -> Self {
        Self::Decode(e.to_string())
    }
}

/// Parse `body` (a `VoiceReportClip`) and build the reply described in the module docs.
pub fn intake(body: &[u8]) -> Result<Vec<u8>, IntakeError> {
    let clip = decode_voice_report_clip_checked(body)?;
    // Same room-id rule as world / the Zenoh key segment, before any canonical bytes are built.
    if crate::validate_room_id(&clip.room_id).is_err() {
        return Err(IntakeError::InvalidRoomId);
    }
    if clip.streams.is_empty() {
        return Err(IntakeError::EmptyClip);
    }
    reject_duplicate_streams(&clip.streams)?;

    let total_frames: usize = clip.streams.iter().map(|s| s.frames.len()).sum();
    // Reply ≈ 2x body (each frame repeats its ~110-byte stream context in the canonical bytes).
    let mut out = Vec::with_capacity(body.len().saturating_mul(2).saturating_add(256));
    out.extend_from_slice(REPLY_MAGIC);
    out.extend_from_slice(blake3::hash(body).as_bytes());
    // Bounded by MAX_VOICE_REPORT_STREAMS x MAX_VOICE_REPORT_FRAMES_PER_STREAM (decode limits).
    out.extend_from_slice(&(total_frames as u32).to_be_bytes());
    put_str16(&mut out, &clip.room_id);
    out.extend_from_slice(&(clip.streams.len() as u16).to_be_bytes());
    for stream in &clip.streams {
        encode_stream(&mut out, &clip.room_id, stream)?;
    }
    Ok(out)
}

fn reject_duplicate_streams(streams: &[VoiceReportStream]) -> Result<(), IntakeError> {
    // ≤ MAX_VOICE_REPORT_STREAMS (64): quadratic scan is fine and allocation-free.
    for (i, a) in streams.iter().enumerate() {
        for b in &streams[i + 1..] {
            if a.sender_sub == b.sender_sub && a.session_pub == b.session_pub && a.epoch == b.epoch
            {
                return Err(IntakeError::DuplicateStream);
            }
        }
    }
    Ok(())
}

fn put_str16(out: &mut Vec<u8>, s: &str) {
    // Callers pass strings already bounded by decode limits (≤ 128 bytes).
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn put_bytes16(out: &mut Vec<u8>, b: &[u8]) {
    // Canonical bytes are ≤ ~1.7 KiB (see `audio_wire` CANON_CAP).
    out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    out.extend_from_slice(b);
}

fn wire_err(e: AudioWireError) -> IntakeError {
    match e {
        AudioWireError::WeakSessionPub => IntakeError::WeakSessionPub,
        AudioWireError::BadSessionPubLen(_) => IntakeError::InvalidSessionPub,
        other => IntakeError::InvalidFrame(other.to_string()),
    }
}

struct StreamStats {
    ts_min: u64,
    ts_max: u64,
    tick_min: u64,
    tick_max: u64,
    missing_frames: u64,
    dtx_silent_ticks: u64,
}

fn frame_stats(sorted: &[&AudioFrame]) -> Result<StreamStats, IntakeError> {
    let first = sorted.first().ok_or(IntakeError::EmptyStream)?;
    let mut st = StreamStats {
        ts_min: first.timestamp_ms,
        ts_max: first.timestamp_ms,
        tick_min: first.capture_tick,
        tick_max: first.capture_tick,
        missing_frames: 0,
        dtx_silent_ticks: 0,
    };
    for w in sorted.windows(2) {
        let (prev, next) = (w[0], w[1]);
        if prev.seq == next.seq {
            return Err(IntakeError::DuplicateSeq { seq: next.seq });
        }
        match classify_seq_step(prev.seq, prev.capture_tick, next.seq, next.capture_tick) {
            SeqStep::Contiguous => {}
            SeqStep::DtxSilence { silent_ticks } => {
                st.dtx_silent_ticks = st.dtx_silent_ticks.saturating_add(silent_ticks);
            }
            SeqStep::MissingFrames { missing } => {
                st.missing_frames = st.missing_frames.saturating_add(missing);
            }
            SeqStep::Stale => {
                return Err(IntakeError::InconsistentSeqTick {
                    prev_seq: prev.seq,
                    next_seq: next.seq,
                });
            }
        }
        st.ts_min = st.ts_min.min(next.timestamp_ms);
        st.ts_max = st.ts_max.max(next.timestamp_ms);
        st.tick_min = st.tick_min.min(next.capture_tick);
        st.tick_max = st.tick_max.max(next.capture_tick);
    }
    Ok(st)
}

fn audit_to_code(a: CheckpointAudit) -> u8 {
    match a {
        CheckpointAudit::Verified => audit_code::VERIFIED,
        CheckpointAudit::DigestMismatch => audit_code::DIGEST_MISMATCH,
        // `NoCheckpoint` is "no checkpoint at all"; here a checkpoint exists, so only reachable
        // through the total mapping below.
        CheckpointAudit::Incomplete { .. } | CheckpointAudit::NoCheckpoint => {
            audit_code::INCOMPLETE
        }
        CheckpointAudit::SpanMismatch => audit_code::SPAN_MISMATCH,
        CheckpointAudit::ContextMismatch => audit_code::CONTEXT_MISMATCH,
    }
}

fn encode_stream(
    out: &mut Vec<u8>,
    room_id: &str,
    stream: &VoiceReportStream,
) -> Result<(), IntakeError> {
    if stream.frames.is_empty() {
        return Err(IntakeError::EmptyStream);
    }
    parse_session_pub(&stream.session_pub).map_err(wire_err)?;
    let ctx = AudioStreamCtx {
        room_id,
        sender_sub: &stream.sender_sub,
        session_pub: &stream.session_pub,
        epoch: stream.epoch,
    };

    let mut frames: Vec<&AudioFrame> = stream.frames.iter().collect();
    frames.sort_unstable_by_key(|f| f.seq);
    let stats = frame_stats(&frames)?;

    let mut ckpts: Vec<&AudioCheckpoint> = stream.checkpoints.iter().collect();
    ckpts.sort_unstable_by_key(|c| (c.start_seq, c.end_seq));
    for w in ckpts.windows(2) {
        if w[0].end_seq >= w[1].start_seq {
            return Err(IntakeError::CheckpointOverlap {
                start_seq: w[1].start_seq,
            });
        }
    }

    // Audit before writing so `verified_frames` precedes the frame records.
    let mut audits: Vec<u8> = Vec::with_capacity(ckpts.len());
    let mut verified_frames: u32 = 0;
    for c in &ckpts {
        let lo = frames.partition_point(|f| f.seq < c.start_seq);
        let hi = frames.partition_point(|f| f.seq <= c.end_seq);
        let mut span = AudioSpanDigest::new();
        for f in &frames[lo..hi] {
            span.push_frame(&ctx, f).map_err(wire_err)?;
        }
        let code = audit_to_code(audit_checkpoint(Some(c), &span, &ctx));
        if code == audit_code::VERIFIED {
            // frame_count ≤ MAX_AUDIO_CHECKPOINT_FRAMES (decode limits).
            verified_frames = verified_frames.saturating_add(c.frame_count);
        }
        audits.push(code);
    }

    put_str16(out, &stream.sender_sub);
    debug_assert_eq!(stream.session_pub.len(), PUBLIC_KEY_LENGTH);
    out.extend_from_slice(&stream.session_pub);
    out.extend_from_slice(&stream.epoch.to_be_bytes());
    for v in [
        stats.ts_min,
        stats.ts_max,
        stats.tick_min,
        stats.tick_max,
        stats.missing_frames,
        stats.dtx_silent_ticks,
    ] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    // ≤ MAX_VOICE_REPORT_FRAMES_PER_STREAM.
    out.extend_from_slice(&(frames.len() as u32).to_be_bytes());
    out.extend_from_slice(&verified_frames.to_be_bytes());

    for f in &frames {
        let canon = audio_frame_signing_bytes(&ctx, f).map_err(wire_err)?;
        out.extend_from_slice(&f.seq.to_be_bytes());
        out.extend_from_slice(&f.capture_tick.to_be_bytes());
        out.extend_from_slice(&f.timestamp_ms.to_be_bytes());
        put_bytes16(out, &canon);
        // `sig` is exactly 64 bytes (decode limits).
        out.extend_from_slice(&f.sig);
    }

    // ≤ MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM.
    out.extend_from_slice(&(ckpts.len() as u16).to_be_bytes());
    for (c, audit) in ckpts.iter().zip(audits) {
        let canon = audio_checkpoint_signing_bytes(&ctx, c)
            .map_err(|e| IntakeError::InvalidCheckpoint(e.to_string()))?;
        out.extend_from_slice(&c.start_seq.to_be_bytes());
        out.extend_from_slice(&c.end_seq.to_be_bytes());
        out.extend_from_slice(&c.frame_count.to_be_bytes());
        out.push(audit);
        put_bytes16(out, &canon);
        out.extend_from_slice(&c.sig);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
