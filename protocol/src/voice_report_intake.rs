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
mod tests {
    use super::*;
    use crate::audio_wire::{sign_audio_checkpoint, sign_audio_frame};
    use crate::wire_crypto::{generate_signing_key, SigningKey};
    use crate::{AudioCodec, VoiceReportClip};
    use prost::Message;

    const ROOM: &str = "report-room";
    const SUB: &str = "11111111-2222-3333-4444-555555555555";
    const EPOCH: u64 = 7;

    fn frame(seq: u64, tick: u64) -> AudioFrame {
        AudioFrame {
            seq,
            capture_tick: tick,
            timestamp_ms: 1_700_000_000_000 + tick * 20,
            codec: AudioCodec::Opus as i32,
            payload: vec![seq as u8; 60],
            sig: Vec::new(),
        }
    }

    fn signed(key: &SigningKey, sub: &str, epoch: u64, mut f: AudioFrame) -> AudioFrame {
        sign_audio_frame(key, ROOM, sub, epoch, &mut f).unwrap();
        f
    }

    /// Contiguous `1..=n` frames (tick == seq), signed.
    fn contiguous(key: &SigningKey, n: u64) -> Vec<AudioFrame> {
        (1..=n)
            .map(|s| signed(key, SUB, EPOCH, frame(s, s)))
            .collect()
    }

    /// Checkpoint over `frames` (all pushed), signed.
    fn checkpoint(
        key: &SigningKey,
        sub: &str,
        epoch: u64,
        frames: &[AudioFrame],
    ) -> AudioCheckpoint {
        let pubkey = key.verifying_key().to_bytes();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: sub,
            session_pub: &pubkey,
            epoch,
        };
        let mut span = AudioSpanDigest::new();
        for f in frames {
            span.push_frame(&ctx, f).unwrap();
        }
        let mut c = span.to_checkpoint().unwrap();
        sign_audio_checkpoint(key, ROOM, sub, epoch, &mut c).unwrap();
        c
    }

    fn stream(
        key: &SigningKey,
        frames: Vec<AudioFrame>,
        checkpoints: Vec<AudioCheckpoint>,
    ) -> VoiceReportStream {
        VoiceReportStream {
            sender_sub: SUB.into(),
            session_pub: key.verifying_key().to_bytes().to_vec(),
            epoch: EPOCH,
            frames,
            checkpoints,
        }
    }

    fn clip(streams: Vec<VoiceReportStream>) -> Vec<u8> {
        VoiceReportClip {
            room_id: ROOM.into(),
            streams,
        }
        .encode_to_vec()
    }

    // -- reply reader (mirror of the documented layout) --------------------------------

    struct Rd<'a>(&'a [u8]);
    impl<'a> Rd<'a> {
        fn take(&mut self, n: usize) -> &'a [u8] {
            let (h, t) = self.0.split_at(n);
            self.0 = t;
            h
        }
        fn u8(&mut self) -> u8 {
            self.take(1)[0]
        }
        fn u16(&mut self) -> u16 {
            u16::from_be_bytes(self.take(2).try_into().unwrap())
        }
        fn u32(&mut self) -> u32 {
            u32::from_be_bytes(self.take(4).try_into().unwrap())
        }
        fn u64(&mut self) -> u64 {
            u64::from_be_bytes(self.take(8).try_into().unwrap())
        }
    }

    type ParsedFrame = (u64, u64, u64, Vec<u8>, Vec<u8>);
    type ParsedCkpt = (u64, u64, u32, u8, Vec<u8>, Vec<u8>);

    #[derive(Debug)]
    struct ParsedStream {
        sender_sub: String,
        session_pub: Vec<u8>,
        epoch: u64,
        stats: [u64; 6],
        frame_count: u32,
        verified_frames: u32,
        frames: Vec<ParsedFrame>,
        ckpts: Vec<ParsedCkpt>,
    }

    fn parse(reply: &[u8]) -> ([u8; 32], u32, String, Vec<ParsedStream>) {
        let mut r = Rd(reply);
        assert_eq!(r.take(3), REPLY_MAGIC);
        let blake: [u8; 32] = r.take(32).try_into().unwrap();
        let total = r.u32();
        let rl = r.u16() as usize;
        let room = String::from_utf8(r.take(rl).to_vec()).unwrap();
        let n = r.u16();
        let mut streams = Vec::new();
        for _ in 0..n {
            let sl = r.u16() as usize;
            let sender_sub = String::from_utf8(r.take(sl).to_vec()).unwrap();
            let session_pub = r.take(32).to_vec();
            let epoch = r.u64();
            let stats = [r.u64(), r.u64(), r.u64(), r.u64(), r.u64(), r.u64()];
            let frame_count = r.u32();
            let verified_frames = r.u32();
            let mut frames = Vec::new();
            for _ in 0..frame_count {
                let (seq, tick, ts) = (r.u64(), r.u64(), r.u64());
                let cl = r.u16() as usize;
                let canon = r.take(cl).to_vec();
                let sig = r.take(64).to_vec();
                frames.push((seq, tick, ts, canon, sig));
            }
            let cc = r.u16();
            let mut ckpts = Vec::new();
            for _ in 0..cc {
                let (s, e, c) = (r.u64(), r.u64(), r.u32());
                let audit = r.u8();
                let cl = r.u16() as usize;
                let canon = r.take(cl).to_vec();
                let sig = r.take(64).to_vec();
                ckpts.push((s, e, c, audit, canon, sig));
            }
            streams.push(ParsedStream {
                sender_sub,
                session_pub,
                epoch,
                stats,
                frame_count,
                verified_frames,
                frames,
                ckpts,
            });
        }
        assert!(r.0.is_empty(), "trailing bytes");
        (blake, total, room, streams)
    }

    // -- tests -------------------------------------------------------------------------

    #[test]
    fn happy_path_verified_checkpoint_and_stats() {
        let key = generate_signing_key();
        let frames = contiguous(&key, 50);
        let ck = checkpoint(&key, SUB, EPOCH, &frames);
        let body = clip(vec![stream(&key, frames, vec![ck])]);

        let reply = intake(&body).unwrap();
        let (blake, total, room, streams) = parse(&reply);
        assert_eq!(blake, *blake3::hash(&body).as_bytes());
        assert_eq!((total, room.as_str()), (50, ROOM));
        let s = &streams[0];
        assert_eq!(s.sender_sub, SUB);
        assert_eq!(s.epoch, EPOCH);
        assert_eq!(s.session_pub, key.verifying_key().to_bytes());
        assert_eq!((s.frame_count, s.verified_frames), (50, 50));
        assert_eq!(s.stats[2..], [1, 50, 0, 0]);
        assert_eq!(s.ckpts.len(), 1);
        assert_eq!(s.ckpts[0].3, audit_code::VERIFIED);
    }

    #[test]
    fn canonical_bytes_and_sigs_are_the_signed_ones() {
        let key = generate_signing_key();
        let frames = contiguous(&key, 3);
        let ck = checkpoint(&key, SUB, EPOCH, &frames);
        let body = clip(vec![stream(&key, frames.clone(), vec![ck.clone()])]);
        let (_, _, _, streams) = parse(&intake(&body).unwrap());
        let pubkey = key.verifying_key().to_bytes();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: SUB,
            session_pub: &pubkey,
            epoch: EPOCH,
        };
        for (got, want) in streams[0].frames.iter().zip(&frames) {
            assert_eq!(got.3, audio_frame_signing_bytes(&ctx, want).unwrap());
            assert_eq!(got.4, want.sig);
        }
        let c = &streams[0].ckpts[0];
        assert_eq!(c.4, audio_checkpoint_signing_bytes(&ctx, &ck).unwrap());
        assert_eq!(c.5, ck.sig);
    }

    #[test]
    fn frames_are_sorted_by_seq_regardless_of_submission_order() {
        let key = generate_signing_key();
        let mut frames = contiguous(&key, 5);
        let ck = checkpoint(&key, SUB, EPOCH, &frames);
        frames.reverse();
        let body = clip(vec![stream(&key, frames, vec![ck])]);
        let (_, _, _, streams) = parse(&intake(&body).unwrap());
        let seqs: Vec<u64> = streams[0].frames.iter().map(|f| f.0).collect();
        assert_eq!(seqs, [1, 2, 3, 4, 5]);
        assert_eq!(streams[0].ckpts[0].3, audit_code::VERIFIED);
    }

    #[test]
    fn dtx_silence_is_not_missing_but_a_seq_gap_is() {
        let key = generate_signing_key();
        // seq 1,2 contiguous; 3 after a 4-tick DTX gap; 6 after a real seq gap (4,5 lost).
        let frames = vec![
            signed(&key, SUB, EPOCH, frame(1, 1)),
            signed(&key, SUB, EPOCH, frame(2, 2)),
            signed(&key, SUB, EPOCH, frame(3, 7)),
            signed(&key, SUB, EPOCH, frame(6, 10)),
        ];
        let body = clip(vec![stream(&key, frames, vec![])]);
        let (_, _, _, streams) = parse(&intake(&body).unwrap());
        let s = &streams[0];
        assert_eq!(s.stats[4], 2, "missing frames");
        assert_eq!(s.stats[5], 4, "dtx silent ticks");
        assert_eq!((s.stats[2], s.stats[3]), (1, 10), "tick min / max");
    }

    #[test]
    fn four_checkpoint_outcomes_are_distinguished() {
        let key = generate_signing_key();
        let all = contiguous(&key, 30);

        // Verified: span 1..=10 complete.
        let ck_ok = checkpoint(&key, SUB, EPOCH, &all[0..10]);
        // Incomplete: span 11..=20 signed, but frame 15 absent from the clip.
        let ck_inc = checkpoint(&key, SUB, EPOCH, &all[10..20]);
        // DigestMismatch: span 21..=30 signed over `all`, clip holds another validly signed 25.
        let ck_bad = checkpoint(&key, SUB, EPOCH, &all[20..30]);

        let mut frames = all.clone();
        frames.retain(|f| f.seq != 15);
        let alt25 = {
            let mut f = frame(25, 25);
            f.payload = vec![0xEE; 60];
            signed(&key, SUB, EPOCH, f)
        };
        for f in frames.iter_mut() {
            if f.seq == 25 {
                *f = alt25.clone();
            }
        }
        let body = clip(vec![stream(&key, frames, vec![ck_ok, ck_inc, ck_bad])]);
        let (_, _, _, streams) = parse(&intake(&body).unwrap());
        let s = &streams[0];
        let codes: Vec<u8> = s.ckpts.iter().map(|c| c.3).collect();
        assert_eq!(
            codes,
            [
                audit_code::VERIFIED,
                audit_code::INCOMPLETE,
                audit_code::DIGEST_MISMATCH
            ]
        );
        // Only the verified span counts as integrity-confirmed frames.
        assert_eq!(s.verified_frames, 10);
        assert_eq!(s.frame_count, 29);
    }

    #[test]
    fn no_checkpoint_means_nothing_verified() {
        let key = generate_signing_key();
        let body = clip(vec![stream(&key, contiguous(&key, 5), vec![])]);
        let (_, _, _, streams) = parse(&intake(&body).unwrap());
        assert_eq!(streams[0].ckpts.len(), 0);
        assert_eq!(streams[0].verified_frames, 0);
    }

    #[test]
    fn checkpoint_partially_outside_the_clip_is_incomplete() {
        let key = generate_signing_key();
        let all = contiguous(&key, 20);
        let ck = checkpoint(&key, SUB, EPOCH, &all[5..15]); // span 6..=15
                                                            // Clip cut starts at 11: half of the span is absent.
        let body = clip(vec![stream(&key, all[10..].to_vec(), vec![ck])]);
        let (_, _, _, streams) = parse(&intake(&body).unwrap());
        assert_eq!(streams[0].ckpts[0].3, audit_code::INCOMPLETE);
        assert_eq!(streams[0].verified_frames, 0);
    }

    #[test]
    fn two_streams_for_one_sender_with_different_keys_are_accepted() {
        let (k1, k2) = (generate_signing_key(), generate_signing_key());
        let s1 = stream(&k1, contiguous(&k1, 3), vec![]);
        let s2 = stream(&k2, contiguous(&k2, 3), vec![]);
        let (_, total, _, streams) = parse(&intake(&clip(vec![s1, s2])).unwrap());
        assert_eq!((total, streams.len()), (6, 2));
        assert_ne!(streams[0].session_pub, streams[1].session_pub);
    }

    #[test]
    fn rejects_duplicate_seq_stale_ticks_and_duplicate_streams() {
        let key = generate_signing_key();

        let mut dup = contiguous(&key, 3);
        dup.push(dup[1].clone());
        assert_eq!(
            intake(&clip(vec![stream(&key, dup, vec![])])),
            Err(IntakeError::DuplicateSeq { seq: 2 })
        );

        // seq advances by 1 but capture_tick does not advance.
        let stale = vec![
            signed(&key, SUB, EPOCH, frame(1, 5)),
            signed(&key, SUB, EPOCH, frame(2, 5)),
        ];
        assert_eq!(
            intake(&clip(vec![stream(&key, stale, vec![])])),
            Err(IntakeError::InconsistentSeqTick {
                prev_seq: 1,
                next_seq: 2
            })
        );

        // seq advanced further than ticks (impossible for an honest sender).
        let impossible = vec![
            signed(&key, SUB, EPOCH, frame(1, 1)),
            signed(&key, SUB, EPOCH, frame(5, 2)),
        ];
        assert!(matches!(
            intake(&clip(vec![stream(&key, impossible, vec![])])),
            Err(IntakeError::InconsistentSeqTick { .. })
        ));

        let s = stream(&key, contiguous(&key, 2), vec![]);
        assert_eq!(
            intake(&clip(vec![s.clone(), s])),
            Err(IntakeError::DuplicateStream)
        );
    }

    #[test]
    fn rejects_overlapping_checkpoints_empty_and_weak_inputs() {
        let key = generate_signing_key();
        let all = contiguous(&key, 20);
        let a = checkpoint(&key, SUB, EPOCH, &all[0..10]);
        let b = checkpoint(&key, SUB, EPOCH, &all[9..19]);
        assert_eq!(
            intake(&clip(vec![stream(&key, all.clone(), vec![a, b])])),
            Err(IntakeError::CheckpointOverlap { start_seq: 10 })
        );

        assert_eq!(intake(&clip(vec![])), Err(IntakeError::EmptyClip));
        assert_eq!(
            intake(&clip(vec![stream(&key, vec![], vec![])])),
            Err(IntakeError::EmptyStream)
        );

        let mut weak = stream(&key, contiguous(&key, 2), vec![]);
        let mut identity = [0u8; 32];
        identity[0] = 1; // y = 1: small-order point
        weak.session_pub = identity.to_vec();
        assert_eq!(intake(&clip(vec![weak])), Err(IntakeError::WeakSessionPub));

        let no_room = VoiceReportClip {
            room_id: String::new(),
            streams: vec![stream(&key, contiguous(&key, 2), vec![])],
        }
        .encode_to_vec();
        assert_eq!(intake(&no_room), Err(IntakeError::InvalidRoomId));

        // Same room-id rule as world: charset / length are enforced before any signing bytes.
        // (An over-long id never gets this far: the checked decode refuses it first.)
        for bad in ["a/b", "has space", "日本語"] {
            let body = VoiceReportClip {
                room_id: bad.to_string(),
                streams: vec![stream(&key, contiguous(&key, 2), vec![])],
            }
            .encode_to_vec();
            assert_eq!(intake(&body), Err(IntakeError::InvalidRoomId), "{bad}");
        }
    }

    #[test]
    fn rejects_malformed_and_oversize_bodies_without_panicking() {
        assert!(matches!(
            intake(&[0xFF, 0xFF, 0xFF]),
            Err(IntakeError::Decode(_))
        ));
        let huge = vec![0u8; crate::decode_limits::MAX_VOICE_REPORT_BYTES + 1];
        let err = intake(&huge).unwrap_err();
        assert_eq!(err.code(), "decode_failed");
        // Bad frame shape (sig length) is rejected by the post-decode limits.
        let key = generate_signing_key();
        let mut f = contiguous(&key, 1);
        f[0].sig.truncate(10);
        assert!(matches!(
            intake(&clip(vec![stream(&key, f, vec![])])),
            Err(IntakeError::Decode(_))
        ));
    }

    #[test]
    fn reply_never_starts_with_the_soft_error_prefix() {
        let key = generate_signing_key();
        let reply = intake(&clip(vec![stream(&key, contiguous(&key, 1), vec![])])).unwrap();
        assert_ne!(reply[0], crate::port_framing::SOFT_ERR_PREFIX);
    }

    #[test]
    fn serve_loop_roundtrip_returns_reply_and_soft_error() {
        use crate::port_framing::{read_packet, serve_loop, write_packet, ServeReply};
        use std::io::Cursor;

        let key = generate_signing_key();
        let good = clip(vec![stream(&key, contiguous(&key, 2), vec![])]);
        let mut req = Vec::new();
        write_packet(&mut req, &good).unwrap();
        write_packet(&mut req, &[1, 2, 3]).unwrap();
        let mut out = Vec::new();
        serve_loop(
            &mut Cursor::new(req),
            &mut out,
            crate::decode_limits::MAX_VOICE_REPORT_BYTES as u32,
            |payload| match intake(payload) {
                Ok(bytes) => ServeReply::ok_bytes(bytes).unwrap(),
                Err(e) => ServeReply::soft_error(e.to_string()),
            },
        )
        .unwrap();
        let mut resp = Cursor::new(out);
        let first = read_packet(&mut resp, u32::MAX).unwrap().unwrap();
        assert!(first.starts_with(REPLY_MAGIC));
        let second = read_packet(&mut resp, u32::MAX).unwrap().unwrap();
        assert!(second.starts_with(b"!decode_failed"));
    }
}
