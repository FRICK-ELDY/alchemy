//! Voice wire contract: sender Ed25519 over domain-separated canonical bytes (x0149).
//!
//! # Guarantees
//! - `sign_audio_frame` / `verify_audio_frame` sign a **fixed binary layout**
//!   (`alchemy/audio/v1|…`), never a Protobuf re-encode. Layout (all integers little-endian):
//!   `domain | u16 len(room_id) | room_id | u16 len(sender_sub) | sender_sub | session_pub[32]
//!   | u64 epoch | u64 seq | u64 capture_tick | u64 timestamp_ms | i32 codec | u32 len(payload)
//!   | payload`.
//! - `room_id` / `sender_sub` / `session_pub` / `epoch` are signed but not on the wire; swapping
//!   any of them (or any frame field) invalidates the signature.
//! - [`AudioCheckpoint`] signs `alchemy/audio-ckpt/v1|` + the same stream context +
//!   `u64 start_seq | u64 end_seq | u32 frame_count | digest[32]`. The digest is BLAKE3 over the
//!   seq-ordered per-frame canonical bytes ([`AudioSpanDigest`]). Frame and checkpoint domains
//!   differ, so a signature of one never verifies as the other.
//! - Sign / verify / digest paths use stack buffers only (no per-call heap allocation after the
//!   caller's `sig` Vec has capacity); payload bytes are never cloned. The receive path is
//!   allocation-free end to end via [`open_audio_envelope_into`] (reused buffer) →
//!   `decode_limits::decode_audio_frame_view_checked` (borrowed [`AudioFrameView`]) →
//!   [`verify_audio_frame_view_with`] (cached [`parse_session_pub`] key) →
//!   [`AudioSpanDigest::push_frame_view`]; pinned by `tests/audio_hot_path_alloc.rs`.
//!
//! # Non-guarantees
//! - Opus encode / decode, capture, jitter handling.
//! - Why frames are missing; checkpoint delivery; clip-edge completeness; whole-conversation
//!   integrity. A checkpoint only makes a span auditable when **every** frame of it arrived
//!   ([`audit_checkpoint`]).
//! - Authenticity of the `session_pub` itself (Presence `host_sig` + x014d wiring) and of
//!   `…/audio/{sub}` key segments (Zenoh ACL is CN-level; the signature is the authority).
//! - Replay protection across epochs beyond the signed `epoch` / `seq`.

use blake3::Hasher;
use ed25519_dalek::{Signer, VerifyingKey};

use crate::decode_limits::{
    AUDIO_DIGEST_BYTES, MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_PAYLOAD_BYTES,
};
use crate::wire_aead::{open_into_current_or_prev, AeadKind, WireAeadError, AEAD_OVERHEAD};
use crate::wire_crypto::{
    signature_from, verifying_key_from, SigningKey, WireCryptoError, PUBLIC_KEY_LENGTH,
};
use crate::{
    AudioCheckpoint, AudioCodec, AudioFrame, AUDIO_SENDER_SUB_MAX_BYTES, ROOM_ID_MAX_BYTES,
};

/// Frame signing domain (ASCII, ends with `|`).
pub const AUDIO_FRAME_SIGN_DOMAIN: &[u8] = b"alchemy/audio/v1|";
/// Checkpoint signing domain (ASCII, ends with `|`).
pub const AUDIO_CHECKPOINT_SIGN_DOMAIN: &[u8] = b"alchemy/audio-ckpt/v1|";

/// Stream context bytes: `u16 + room_id + u16 + sender_sub + session_pub + u64 epoch`.
const CTX_CANON_MAX: usize =
    2 + ROOM_ID_MAX_BYTES + 2 + AUDIO_SENDER_SUB_MAX_BYTES + PUBLIC_KEY_LENGTH + 8;
const FRAME_CANON_MAX: usize =
    AUDIO_FRAME_SIGN_DOMAIN.len() + CTX_CANON_MAX + 8 * 3 + 4 + 4 + MAX_AUDIO_PAYLOAD_BYTES;
const CHECKPOINT_CANON_MAX: usize =
    AUDIO_CHECKPOINT_SIGN_DOMAIN.len() + CTX_CANON_MAX + 8 + 8 + 4 + AUDIO_DIGEST_BYTES;
/// Stack capacity covering the larger of the frame / checkpoint canonical layouts.
const CANON_CAP: usize = if FRAME_CANON_MAX > CHECKPOINT_CANON_MAX {
    FRAME_CANON_MAX
} else {
    CHECKPOINT_CANON_MAX
};

/// Per-frame wire overhead ceiling beyond the Opus payload for realistic counters
/// (seq / capture_tick < 2^28, ms epoch timestamp): protobuf tags/varints + 64-byte `sig`
/// + AEAD `nonce(24)+tag(16)`. Pinned by test (x0149 完了条件 6).
pub const AUDIO_FRAME_OVERHEAD_REALISTIC_MAX: usize = 128;
/// Worst-case overhead (all u64 fields at 10-byte varints, 1-byte payload length).
pub const AUDIO_FRAME_OVERHEAD_WORST_MAX: usize = 144;
/// AEAD envelope overhead (re-export for budget math).
pub const AUDIO_AEAD_OVERHEAD: usize = AEAD_OVERHEAD;

/// Stream identity reconstructed by the receiver (never on the audio wire).
#[derive(Debug, Clone, Copy)]
pub struct AudioStreamCtx<'a> {
    pub room_id: &'a str,
    pub sender_sub: &'a str,
    /// Ed25519 session public key (32 bytes) from verified Presence.
    pub session_pub: &'a [u8],
    /// Room key epoch the envelope was opened with.
    pub epoch: u64,
}

/// Why an audio sign / verify / digest step failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioWireError {
    FieldTooLong {
        field: &'static str,
        len: usize,
        max: usize,
    },
    /// `session_pub` must be exactly 32 bytes in a signing context.
    BadSessionPubLen(usize),
    /// `session_pub` is a small-order (weak) point: rejected before it can be trusted.
    WeakSessionPub,
    /// `frames_digest` must be exactly 32 bytes.
    BadDigestLen(usize),
    /// `codec` is unspecified or unknown (fail-closed).
    UnknownCodec(i32),
    /// Checkpoint span arithmetic is inconsistent (`frame_count != end - start + 1`).
    InvalidSpan,
    /// [`AudioSpanDigest::push_frame`] requires strictly increasing `seq`.
    SeqNotIncreasing {
        last: u64,
        next: u64,
    },
    /// Cannot checkpoint an empty span.
    EmptySpan,
    /// Span longer than [`MAX_AUDIO_CHECKPOINT_FRAMES`] (or `frame_count` beyond `u32`).
    SpanTooLong,
    /// A pre-parsed verifying key does not match `ctx.session_pub` (fail-closed).
    SessionPubMismatch,
    /// A frame was pushed under a different stream context (room / sender / session_pub / epoch)
    /// than the span's first frame.
    ContextMismatch,
    Crypto(WireCryptoError),
}

impl std::fmt::Display for AudioWireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FieldTooLong { field, len, max } => {
                write!(f, "{field} too long: {len} > {max} bytes")
            }
            Self::BadSessionPubLen(n) => {
                write!(f, "session_pub length {n}, expected {PUBLIC_KEY_LENGTH}")
            }
            Self::WeakSessionPub => write!(f, "session_pub is a weak (small-order) key"),
            Self::BadDigestLen(n) => {
                write!(f, "frames_digest length {n}, expected {AUDIO_DIGEST_BYTES}")
            }
            Self::UnknownCodec(c) => write!(f, "unknown audio codec {c}"),
            Self::InvalidSpan => write!(f, "checkpoint frame_count != end_seq - start_seq + 1"),
            Self::SeqNotIncreasing { last, next } => {
                write!(f, "seq not increasing: {next} after {last}")
            }
            Self::EmptySpan => write!(f, "empty span has no checkpoint"),
            Self::SpanTooLong => write!(f, "span frame_count exceeds the checkpoint ceiling"),
            Self::SessionPubMismatch => write!(f, "verifying key does not match session_pub"),
            Self::ContextMismatch => write!(f, "frame stream context differs from the span's"),
            Self::Crypto(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for AudioWireError {}

impl From<WireCryptoError> for AudioWireError {
    fn from(e: WireCryptoError) -> Self {
        Self::Crypto(e)
    }
}

/// Fixed-capacity canonical byte builder (stack; no heap).
struct Canon {
    buf: [u8; CANON_CAP],
    len: usize,
}

impl Canon {
    fn new() -> Self {
        Self {
            buf: [0u8; CANON_CAP],
            len: 0,
        }
    }

    /// Append `bytes`.
    ///
    /// Every caller validates field lengths against the maxima that sum to [`CANON_CAP`] before
    /// writing, so the slice range is in bounds by construction.
    fn put(&mut self, bytes: &[u8]) {
        let end = self.len + bytes.len();
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
    }

    fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Byte length of the stream-context part of the canonical bytes (after the domain).
fn ctx_wire_len(ctx: &AudioStreamCtx<'_>) -> usize {
    2 + ctx.room_id.len() + 2 + ctx.sender_sub.len() + PUBLIC_KEY_LENGTH + 8
}

fn check_len(field: &'static str, len: usize, max: usize) -> Result<(), AudioWireError> {
    if len > max {
        Err(AudioWireError::FieldTooLong { field, len, max })
    } else {
        Ok(())
    }
}

/// Validate the stream context and write its canonical bytes after `domain`.
fn put_ctx(c: &mut Canon, domain: &[u8], ctx: &AudioStreamCtx<'_>) -> Result<(), AudioWireError> {
    check_len("room_id", ctx.room_id.len(), ROOM_ID_MAX_BYTES)?;
    check_len(
        "sender_sub",
        ctx.sender_sub.len(),
        AUDIO_SENDER_SUB_MAX_BYTES,
    )?;
    if ctx.session_pub.len() != PUBLIC_KEY_LENGTH {
        return Err(AudioWireError::BadSessionPubLen(ctx.session_pub.len()));
    }
    c.put(domain);
    // Lengths ≤ 128 (checked above), so the u16 casts are lossless.
    c.put(&(ctx.room_id.len() as u16).to_le_bytes());
    c.put(ctx.room_id.as_bytes());
    c.put(&(ctx.sender_sub.len() as u16).to_le_bytes());
    c.put(ctx.sender_sub.as_bytes());
    c.put(ctx.session_pub);
    c.put(&ctx.epoch.to_le_bytes());
    Ok(())
}

fn canon_frame(ctx: &AudioStreamCtx<'_>, frame: &AudioFrame) -> Result<Canon, AudioWireError> {
    canon_frame_view(ctx, &frame.view())
}

fn canon_frame_view(
    ctx: &AudioStreamCtx<'_>,
    frame: &AudioFrameView<'_>,
) -> Result<Canon, AudioWireError> {
    check_len("payload", frame.payload.len(), MAX_AUDIO_PAYLOAD_BYTES)?;
    if !matches!(AudioCodec::try_from(frame.codec), Ok(AudioCodec::Opus)) {
        return Err(AudioWireError::UnknownCodec(frame.codec));
    }
    let mut c = Canon::new();
    put_ctx(&mut c, AUDIO_FRAME_SIGN_DOMAIN, ctx)?;
    c.put(&frame.seq.to_le_bytes());
    c.put(&frame.capture_tick.to_le_bytes());
    c.put(&frame.timestamp_ms.to_le_bytes());
    c.put(&frame.codec.to_le_bytes());
    // payload ≤ 1275 (checked above), so the u32 cast is lossless.
    c.put(&(frame.payload.len() as u32).to_le_bytes());
    c.put(frame.payload);
    Ok(c)
}

/// Borrowed, allocation-free view of an [`AudioFrame`] (zero-copy receive path; x0149).
/// Produced by [`parse_audio_frame_view`] / [`AudioFrame::view`]; must not outlive its buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFrameView<'a> {
    pub seq: u64,
    pub capture_tick: u64,
    pub timestamp_ms: u64,
    pub codec: i32,
    pub payload: &'a [u8],
    pub sig: &'a [u8],
}

impl AudioFrame {
    /// Borrow this frame as an [`AudioFrameView`].
    pub fn view(&self) -> AudioFrameView<'_> {
        AudioFrameView {
            seq: self.seq,
            capture_tick: self.capture_tick,
            timestamp_ms: self.timestamp_ms,
            codec: self.codec,
            payload: &self.payload,
            sig: &self.sig,
        }
    }
}

pub(crate) fn read_varint(buf: &mut &[u8]) -> Result<u64, &'static str> {
    let mut value = 0u64;
    for (i, &b) in buf.iter().enumerate().take(10) {
        value |= u64::from(b & 0x7F) << (7 * i);
        if b & 0x80 == 0 {
            // 10th byte may only carry the top bit of a u64.
            if i == 9 && b > 1 {
                return Err("varint overflow");
            }
            *buf = &buf[i + 1..];
            return Ok(value);
        }
    }
    Err("truncated or overlong varint")
}

pub(crate) fn read_len_delimited<'a>(buf: &mut &'a [u8]) -> Result<&'a [u8], &'static str> {
    let len = usize::try_from(read_varint(buf)?).map_err(|_| "length overflow")?;
    if len > buf.len() {
        return Err("length-delimited field truncated");
    }
    let (field, rest) = buf.split_at(len);
    *buf = rest;
    Ok(field)
}

/// Skip one unknown field body (`wire_type` already read). Groups (3/4) are rejected.
pub(crate) fn skip_field(wire_type: u64, buf: &mut &[u8]) -> Result<(), &'static str> {
    match wire_type {
        0 => {
            read_varint(buf)?;
        }
        1 => *buf = buf.get(8..).ok_or("truncated fixed64")?,
        2 => {
            read_len_delimited(buf)?;
        }
        5 => *buf = buf.get(4..).ok_or("truncated fixed32")?,
        _ => return Err("unsupported wire type"),
    }
    Ok(())
}

/// Minimal zero-copy protobuf parse of `AudioFrame` (fields 1..=6) with prost-compatible
/// semantics for everything an `AudioFrame` encoder emits: last occurrence wins, unknown
/// varint / fixed / length-delimited fields are skipped, known fields with the wrong wire type,
/// malformed lengths and keys above `u32::MAX` are errors.
///
/// **Deliberately stricter than prost** in one place: unknown *group* fields (wire types 3/4,
/// which prost skips recursively) are rejected — no encoder of this contract emits them and
/// refusing them keeps the parser non-recursive. No limits are applied here — use
/// `decode_limits::decode_audio_frame_view_checked`.
pub fn parse_audio_frame_view(mut buf: &[u8]) -> Result<AudioFrameView<'_>, &'static str> {
    let mut v = AudioFrameView {
        seq: 0,
        capture_tick: 0,
        timestamp_ms: 0,
        codec: 0,
        payload: &[],
        sig: &[],
    };
    while !buf.is_empty() {
        let key = read_varint(&mut buf)?;
        if key > u64::from(u32::MAX) {
            return Err("field key overflow");
        }
        let (tag, wire_type) = (key >> 3, key & 7);
        match (tag, wire_type) {
            (0, _) => return Err("field tag 0"),
            (1, 0) => v.seq = read_varint(&mut buf)?,
            (2, 0) => v.capture_tick = read_varint(&mut buf)?,
            (3, 0) => v.timestamp_ms = read_varint(&mut buf)?,
            // `int32` / enum: prost truncates the varint to 32 bits.
            (4, 0) => v.codec = read_varint(&mut buf)? as i32,
            (5, 2) => v.payload = read_len_delimited(&mut buf)?,
            (6, 2) => v.sig = read_len_delimited(&mut buf)?,
            (1..=6, _) => return Err("wrong wire type for known field"),
            (_, wt) => skip_field(wt, &mut buf)?,
        }
    }
    Ok(v)
}

fn canon_checkpoint(
    ctx: &AudioStreamCtx<'_>,
    ckpt: &AudioCheckpoint,
) -> Result<Canon, AudioWireError> {
    if ckpt.frames_digest.len() != AUDIO_DIGEST_BYTES {
        return Err(AudioWireError::BadDigestLen(ckpt.frames_digest.len()));
    }
    let span = ckpt
        .end_seq
        .checked_sub(ckpt.start_seq)
        .and_then(|d| d.checked_add(1));
    if span != Some(u64::from(ckpt.frame_count)) {
        return Err(AudioWireError::InvalidSpan);
    }
    // Sender and receiver share one ceiling, so nothing is signed that the peer must reject.
    if ckpt.frame_count > MAX_AUDIO_CHECKPOINT_FRAMES {
        return Err(AudioWireError::SpanTooLong);
    }
    let mut c = Canon::new();
    put_ctx(&mut c, AUDIO_CHECKPOINT_SIGN_DOMAIN, ctx)?;
    c.put(&ckpt.start_seq.to_le_bytes());
    c.put(&ckpt.end_seq.to_le_bytes());
    c.put(&ckpt.frame_count.to_le_bytes());
    c.put(&ckpt.frames_digest);
    Ok(c)
}

/// Canonical frame bytes that are signed (allocates; tools / test vectors only).
pub fn audio_frame_signing_bytes(
    ctx: &AudioStreamCtx<'_>,
    frame: &AudioFrame,
) -> Result<Vec<u8>, AudioWireError> {
    Ok(canon_frame(ctx, frame)?.as_slice().to_vec())
}

/// Canonical checkpoint bytes that are signed (allocates; tools / test vectors only).
pub fn audio_checkpoint_signing_bytes(
    ctx: &AudioStreamCtx<'_>,
    ckpt: &AudioCheckpoint,
) -> Result<Vec<u8>, AudioWireError> {
    Ok(canon_checkpoint(ctx, ckpt)?.as_slice().to_vec())
}

fn sign_ctx<'a>(
    pub_bytes: &'a [u8; PUBLIC_KEY_LENGTH],
    room_id: &'a str,
    sender_sub: &'a str,
    epoch: u64,
) -> AudioStreamCtx<'a> {
    AudioStreamCtx {
        room_id,
        sender_sub,
        session_pub: pub_bytes,
        epoch,
    }
}

/// Sign `frame` in place (`sig` filled; its capacity is reused). `session_pub` in the signed
/// context is derived from `key`.
pub fn sign_audio_frame(
    key: &SigningKey,
    room_id: &str,
    sender_sub: &str,
    epoch: u64,
    frame: &mut AudioFrame,
) -> Result<(), AudioWireError> {
    let pub_bytes = key.verifying_key().to_bytes();
    let ctx = sign_ctx(&pub_bytes, room_id, sender_sub, epoch);
    let canon = canon_frame(&ctx, frame)?;
    let sig = key.sign(canon.as_slice()).to_bytes();
    frame.sig.clear();
    frame.sig.extend_from_slice(&sig);
    Ok(())
}

/// Parse a Presence `session_pub` once per stream (Edwards decompress + weak-key check) so the
/// per-frame path can use [`verify_audio_frame_with`].
pub fn parse_session_pub(session_pub: &[u8]) -> Result<VerifyingKey, AudioWireError> {
    if session_pub.len() != PUBLIC_KEY_LENGTH {
        return Err(AudioWireError::BadSessionPubLen(session_pub.len()));
    }
    let vk = verifying_key_from(session_pub)?;
    // `verify_strict` already rejects weak keys on the Rust side; refuse them here too so the
    // key is never *trusted* (e.g. stored from Presence) and OTP `:crypto.verify`, which accepts
    // them, cannot disagree with Rust about the same stream.
    if vk.is_weak() {
        return Err(AudioWireError::WeakSessionPub);
    }
    Ok(vk)
}

/// Key↔context binding + canonical signature check, shared by every receive path.
fn verify_canon(
    vk: &VerifyingKey,
    ctx: &AudioStreamCtx<'_>,
    canon: &Canon,
    sig: &[u8],
) -> Result<(), AudioWireError> {
    if vk.as_bytes() != ctx.session_pub {
        return Err(AudioWireError::SessionPubMismatch);
    }
    let sig = signature_from(sig)?;
    vk.verify_strict(canon.as_slice(), &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)?;
    Ok(())
}

/// Verify `frame.sig` against the reconstructed stream context (strict Ed25519).
/// Parses `ctx.session_pub` each call; hot paths should cache [`parse_session_pub`] and call
/// [`verify_audio_frame_with`].
pub fn verify_audio_frame(
    ctx: &AudioStreamCtx<'_>,
    frame: &AudioFrame,
) -> Result<(), AudioWireError> {
    let vk = parse_session_pub(ctx.session_pub)?;
    verify_audio_frame_with(&vk, ctx, frame)
}

/// [`verify_audio_frame`] with a pre-parsed key. `vk` **must** be the key parsed from
/// `ctx.session_pub`; a mismatch is rejected up front ([`AudioWireError::SessionPubMismatch`]).
/// (Without this check a signer could put a victim's `session_pub` into the signed context and
/// sign with their own key; the 32-byte comparison makes the key↔context binding unforgeable.)
pub fn verify_audio_frame_with(
    vk: &VerifyingKey,
    ctx: &AudioStreamCtx<'_>,
    frame: &AudioFrame,
) -> Result<(), AudioWireError> {
    verify_audio_frame_view_with(vk, ctx, &frame.view())
}

/// [`verify_audio_frame_with`] on a zero-copy [`AudioFrameView`] (receive hot path).
pub fn verify_audio_frame_view_with(
    vk: &VerifyingKey,
    ctx: &AudioStreamCtx<'_>,
    frame: &AudioFrameView<'_>,
) -> Result<(), AudioWireError> {
    // Key↔context check first so a mismatching key costs no hashing.
    if vk.as_bytes() != ctx.session_pub {
        return Err(AudioWireError::SessionPubMismatch);
    }
    let canon = canon_frame_view(ctx, frame)?;
    verify_canon(vk, ctx, &canon, frame.sig)
}

/// Sign `ckpt` in place (`sig` filled).
pub fn sign_audio_checkpoint(
    key: &SigningKey,
    room_id: &str,
    sender_sub: &str,
    epoch: u64,
    ckpt: &mut AudioCheckpoint,
) -> Result<(), AudioWireError> {
    let pub_bytes = key.verifying_key().to_bytes();
    let ctx = sign_ctx(&pub_bytes, room_id, sender_sub, epoch);
    let canon = canon_checkpoint(&ctx, ckpt)?;
    let sig = key.sign(canon.as_slice()).to_bytes();
    ckpt.sig.clear();
    ckpt.sig.extend_from_slice(&sig);
    Ok(())
}

/// Verify `ckpt.sig` against the reconstructed stream context (strict Ed25519).
pub fn verify_audio_checkpoint(
    ctx: &AudioStreamCtx<'_>,
    ckpt: &AudioCheckpoint,
) -> Result<(), AudioWireError> {
    let canon = canon_checkpoint(ctx, ckpt)?;
    let vk = verifying_key_from(ctx.session_pub)?;
    let sig = signature_from(&ckpt.sig)?;
    vk.verify_strict(canon.as_slice(), &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)?;
    Ok(())
}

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
    /// [`sign_audio_checkpoint`]).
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

/// Audit a span. `ckpt` must already pass [`verify_audio_checkpoint`] under `ctx`; `collected`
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

/// Which audio envelope an opened `…/audio/{sender_sub}` sample was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEnvelopeKind {
    Frame,
    Checkpoint,
}

/// Receive step for `…/audio/{sender_sub}`: open `envelope` into `out` and report **what** it was
/// and **which epoch** opened it (feed that epoch into [`AudioStreamCtx`]).
///
/// Frames and checkpoints share the key and carry no cleartext type tag, so this tries
/// `AeadKind::Audio` first (the 50 Hz path), then `AeadKind::AudioCheckpoint` (~1 Hz); each
/// kind has its own AAD and its own envelope ceiling, enforced before any decryption.
/// Order for a receiver: this call → `decode_audio_frame_view_checked` /
/// `decode_audio_checkpoint_checked` per the returned kind → `verify_*` → collect.
/// `out` is cleared on failure.
pub fn open_audio_envelope_into(
    current_key: &[u8],
    current_epoch: u64,
    prev: Option<(&[u8], u64)>,
    room_id: &str,
    envelope: &[u8],
    out: &mut Vec<u8>,
) -> Result<(AudioEnvelopeKind, u64), WireAeadError> {
    match open_into_current_or_prev(
        current_key,
        current_epoch,
        prev,
        room_id,
        AeadKind::Audio,
        envelope,
        out,
    ) {
        Ok(epoch) => Ok((AudioEnvelopeKind::Frame, epoch)),
        Err(WireAeadError::CryptographicFailure) => {
            match open_into_current_or_prev(
                current_key,
                current_epoch,
                prev,
                room_id,
                AeadKind::AudioCheckpoint,
                envelope,
                out,
            ) {
                Ok(epoch) => Ok((AudioEnvelopeKind::Checkpoint, epoch)),
                // Too big for a checkpoint but within the frame ceiling and not a frame: reject.
                Err(WireAeadError::TooLarge { .. }) => Err(WireAeadError::CryptographicFailure),
                Err(other) => Err(other),
            }
        }
        Err(other) => Err(other),
    }
}

/// Shared fixed inputs for the cross-language test vector (`testdata/audio/`).
/// **Test / tooling only**: `SEED` is a public, non-secret constant. Never use it for real keys.
#[doc(hidden)]
pub mod test_vector {
    use super::*;

    pub const SEED: [u8; 32] = [0x49; 32];
    pub const ROOM_ID: &str = "demo-room";
    pub const SENDER_SUB: &str = "11111111-2222-3333-4444-555555555555";
    pub const EPOCH: u64 = 3;

    /// Unsigned frame: 60-byte Opus-sized payload `0..60`.
    pub fn frame(seq: u64, capture_tick: u64) -> AudioFrame {
        AudioFrame {
            seq,
            capture_tick,
            timestamp_ms: 1_700_000_000_123,
            codec: AudioCodec::Opus as i32,
            payload: (0u8..60).collect(),
            sig: Vec::new(),
        }
    }

    /// Ticks for the 3-frame checkpoint vector: seq 42..=44 with a DTX gap before 44.
    pub const CKPT_FRAMES: [(u64, u64); 3] = [(42, 1000), (43, 1001), (44, 1005)];
}

#[cfg(test)]
mod tests {
    use super::test_vector as tv;
    use super::*;
    use crate::wire_aead::{self, AeadKind};
    use crate::wire_crypto::SIGNATURE_LENGTH;
    use prost::Message;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&tv::SEED)
    }

    fn ctx_for<'a>(pub_bytes: &'a [u8; 32]) -> AudioStreamCtx<'a> {
        AudioStreamCtx {
            room_id: tv::ROOM_ID,
            sender_sub: tv::SENDER_SUB,
            session_pub: pub_bytes,
            epoch: tv::EPOCH,
        }
    }

    fn signed_frame(seq: u64, tick: u64) -> AudioFrame {
        let mut f = tv::frame(seq, tick);
        sign_audio_frame(&key(), tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut f).unwrap();
        f
    }

    fn read_hex(name: &str) -> Vec<u8> {
        let path = format!("{}/testdata/audio/{name}", env!("CARGO_MANIFEST_DIR"));
        let s = std::fs::read_to_string(path).unwrap();
        hex::decode(s.trim()).unwrap()
    }

    fn sign_checkpoint_vector() -> (AudioCheckpoint, [u8; 32]) {
        let k = key();
        let pub_bytes = k.verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let mut span = AudioSpanDigest::new();
        for (seq, tick) in tv::CKPT_FRAMES {
            span.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
        }
        let mut ckpt = span.to_checkpoint().unwrap();
        sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).unwrap();
        (ckpt, pub_bytes)
    }

    #[test]
    fn frame_sign_verify_roundtrip() {
        let f = signed_frame(42, 1000);
        let pub_bytes = key().verifying_key().to_bytes();
        verify_audio_frame(&ctx_for(&pub_bytes), &f).unwrap();
        assert_eq!(f.sig.len(), SIGNATURE_LENGTH);
    }

    #[test]
    fn frame_tamper_fails() {
        let f = signed_frame(42, 1000);
        let pub_bytes = key().verifying_key().to_bytes();
        let good = ctx_for(&pub_bytes);

        for mutate in [
            (|f: &mut AudioFrame| f.seq += 1) as fn(&mut AudioFrame),
            |f| f.capture_tick += 1,
            |f| f.timestamp_ms += 1,
            |f| f.payload[0] ^= 1,
            |f| f.payload.push(0),
        ] {
            let mut t = f.clone();
            mutate(&mut t);
            assert_eq!(
                verify_audio_frame(&good, &t),
                Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
            );
        }

        let bad_room = AudioStreamCtx {
            room_id: "other-room",
            ..good
        };
        let bad_sub = AudioStreamCtx {
            sender_sub: "11111111-2222-3333-4444-555555555556",
            ..good
        };
        let bad_epoch = AudioStreamCtx {
            epoch: tv::EPOCH + 1,
            ..good
        };
        for ctx in [bad_room, bad_sub, bad_epoch] {
            assert_eq!(
                verify_audio_frame(&ctx, &f),
                Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
            );
        }

        let other = crate::wire_crypto::generate_signing_key();
        let other_pub = other.verifying_key().to_bytes();
        assert!(verify_audio_frame(&ctx_for(&other_pub), &f).is_err());
    }

    #[test]
    fn frame_rejects_bad_inputs() {
        let pub_bytes = key().verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let mut f = tv::frame(1, 1);
        f.codec = AudioCodec::Unspecified as i32;
        assert_eq!(
            sign_audio_frame(&key(), tv::ROOM_ID, tv::SENDER_SUB, 0, &mut f),
            Err(AudioWireError::UnknownCodec(0))
        );
        let mut big = tv::frame(1, 1);
        big.payload = vec![0; MAX_AUDIO_PAYLOAD_BYTES + 1];
        assert!(matches!(
            verify_audio_frame(&ctx, &big),
            Err(AudioWireError::FieldTooLong {
                field: "payload",
                ..
            })
        ));
        let short = AudioStreamCtx {
            session_pub: &pub_bytes[..31],
            ..ctx
        };
        assert_eq!(
            verify_audio_frame(&short, &tv::frame(1, 1)),
            Err(AudioWireError::BadSessionPubLen(31))
        );
    }

    #[test]
    fn canonical_bytes_layout_is_fixed() {
        let pub_bytes = key().verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let f = tv::frame(42, 1000);
        let bytes = audio_frame_signing_bytes(&ctx, &f).unwrap();
        let mut want = Vec::new();
        want.extend_from_slice(b"alchemy/audio/v1|");
        want.extend_from_slice(&(tv::ROOM_ID.len() as u16).to_le_bytes());
        want.extend_from_slice(tv::ROOM_ID.as_bytes());
        want.extend_from_slice(&(tv::SENDER_SUB.len() as u16).to_le_bytes());
        want.extend_from_slice(tv::SENDER_SUB.as_bytes());
        want.extend_from_slice(&pub_bytes);
        want.extend_from_slice(&3u64.to_le_bytes());
        want.extend_from_slice(&42u64.to_le_bytes());
        want.extend_from_slice(&1000u64.to_le_bytes());
        want.extend_from_slice(&1_700_000_000_123u64.to_le_bytes());
        want.extend_from_slice(&1i32.to_le_bytes());
        want.extend_from_slice(&60u32.to_le_bytes());
        want.extend((0u8..60).collect::<Vec<_>>());
        assert_eq!(bytes, want);
    }

    #[test]
    fn golden_vector_matches_testdata() {
        let k = key();
        let pub_bytes = k.verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let f = signed_frame(42, 1000);
        assert_eq!(read_hex("session_pub.hex"), pub_bytes);
        assert_eq!(
            read_hex("frame_canonical.hex"),
            audio_frame_signing_bytes(&ctx, &f).unwrap()
        );
        assert_eq!(read_hex("frame_sig.hex"), f.sig);

        let (ckpt, _) = sign_checkpoint_vector();
        assert_eq!(
            read_hex("checkpoint_canonical.hex"),
            audio_checkpoint_signing_bytes(&ctx, &ckpt).unwrap()
        );
        assert_eq!(read_hex("checkpoint_sig.hex"), ckpt.sig);
        assert_eq!(read_hex("checkpoint_digest.hex"), ckpt.frames_digest);
    }

    #[test]
    fn frame_and_checkpoint_domains_are_separated() {
        assert!(AUDIO_FRAME_SIGN_DOMAIN.starts_with(b"alchemy/audio/v1|"));
        assert!(AUDIO_CHECKPOINT_SIGN_DOMAIN.starts_with(b"alchemy/audio-ckpt/v1|"));
        // A checkpoint signature must not verify as a frame signature (different domain/layout).
        let (ckpt, pub_bytes) = sign_checkpoint_vector();
        let mut f = tv::frame(42, 1000);
        f.sig = ckpt.sig.clone();
        assert!(verify_audio_frame(&ctx_for(&pub_bytes), &f).is_err());
    }

    #[test]
    fn checkpoint_audit_four_outcomes() {
        let (ckpt, pub_bytes) = sign_checkpoint_vector();
        let ctx = ctx_for(&pub_bytes);
        verify_audio_checkpoint(&ctx, &ckpt).unwrap();

        // Verified: all frames, same bytes.
        let mut all = AudioSpanDigest::new();
        for (seq, tick) in tv::CKPT_FRAMES {
            all.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
        }
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &all, &ctx),
            CheckpointAudit::Verified
        );

        // No checkpoint.
        assert_eq!(
            audit_checkpoint(None, &all, &ctx),
            CheckpointAudit::NoCheckpoint
        );

        // Incomplete: one frame missing.
        let mut part = AudioSpanDigest::new();
        for (seq, tick) in [tv::CKPT_FRAMES[0], tv::CKPT_FRAMES[2]] {
            part.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
        }
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &part, &ctx),
            CheckpointAudit::Incomplete {
                expected: 3,
                collected: 2
            }
        );

        // Digest mismatch: right count, one frame's bytes differ.
        let mut tampered = AudioSpanDigest::new();
        for (i, (seq, tick)) in tv::CKPT_FRAMES.into_iter().enumerate() {
            let mut f = tv::frame(seq, tick);
            if i == 1 {
                f.payload[0] ^= 0xFF;
            }
            tampered.push_frame(&ctx, &f).unwrap();
        }
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &tampered, &ctx),
            CheckpointAudit::DigestMismatch
        );

        // Caller error, not sender evidence: an out-of-span frame was collected too
        // (count exceeds the signed count) …
        let mut extra = AudioSpanDigest::new();
        for (seq, tick) in tv::CKPT_FRAMES {
            extra.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
        }
        extra.push_frame(&ctx, &tv::frame(45, 1006)).unwrap();
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &extra, &ctx),
            CheckpointAudit::SpanMismatch
        );
        // … or the right count but a shifted span (frames 43..=45).
        let mut shifted = AudioSpanDigest::new();
        for (seq, tick) in [(43, 1001), (44, 1005), (45, 1006)] {
            shifted.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
        }
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &shifted, &ctx),
            CheckpointAudit::SpanMismatch
        );
    }

    #[test]
    fn checkpoint_epoch_change_invalidates() {
        let (ckpt, pub_bytes) = sign_checkpoint_vector();
        let other_epoch = AudioStreamCtx {
            epoch: tv::EPOCH + 1,
            ..ctx_for(&pub_bytes)
        };
        assert_eq!(
            verify_audio_checkpoint(&other_epoch, &ckpt),
            Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
        );
        // Frames signed under another epoch also hash differently.
        let mut a = AudioSpanDigest::new();
        let mut b = AudioSpanDigest::new();
        let f = tv::frame(1, 1);
        a.push_frame(&ctx_for(&pub_bytes), &f).unwrap();
        b.push_frame(&other_epoch, &f).unwrap();
        assert_ne!(a.digest(), b.digest());
    }

    #[test]
    fn checkpoint_shape_rejected() {
        let (mut ckpt, pub_bytes) = sign_checkpoint_vector();
        ckpt.frame_count = 2;
        assert_eq!(
            verify_audio_checkpoint(&ctx_for(&pub_bytes), &ckpt),
            Err(AudioWireError::InvalidSpan)
        );
        let mut empty = AudioSpanDigest::new();
        assert_eq!(empty.to_checkpoint(), Err(AudioWireError::EmptySpan));
        let ctx = ctx_for(&pub_bytes);
        empty.push_frame(&ctx, &tv::frame(1, 1)).unwrap();
        empty.push_frame(&ctx, &tv::frame(3, 3)).unwrap();
        assert_eq!(empty.to_checkpoint(), Err(AudioWireError::InvalidSpan));
        // Full-range span must not overflow `end - start + 1`.
        let mut huge = AudioSpanDigest::new();
        huge.push_frame(&ctx, &tv::frame(0, 1)).unwrap();
        huge.push_frame(&ctx, &tv::frame(u64::MAX, 2)).unwrap();
        assert_eq!(huge.to_checkpoint(), Err(AudioWireError::InvalidSpan));
        assert_eq!(
            empty.push_frame(&ctx, &tv::frame(3, 4)),
            Err(AudioWireError::SeqNotIncreasing { last: 3, next: 3 })
        );
    }

    #[test]
    fn dtx_gap_vs_missing_frames() {
        // Vector: 42@1000 → 43@1001 → 44@1005 (DTX silence, seq not consumed).
        let [(s0, t0), (s1, t1), (s2, t2)] = tv::CKPT_FRAMES;
        assert_eq!(classify_seq_step(s0, t0, s1, t1), SeqStep::Contiguous);
        assert_eq!(
            classify_seq_step(s1, t1, s2, t2),
            SeqStep::DtxSilence { silent_ticks: 3 }
        );
        // Real loss: seq jumps.
        assert_eq!(
            classify_seq_step(42, 1000, 45, 1003),
            SeqStep::MissingFrames { missing: 2 }
        );
        assert_eq!(classify_seq_step(42, 1000, 42, 1001), SeqStep::Stale);
        assert_eq!(classify_seq_step(42, 1000, 43, 1000), SeqStep::Stale);
        assert_eq!(classify_seq_step(u64::MAX, 5, u64::MAX, 6), SeqStep::Stale);
    }

    #[test]
    fn aead_audio_kinds_cross_reject() {
        let key32 = [0x42u8; 32];
        let pt = b"audio-frame";
        let env = wire_aead::seal(&key32, "demo-room", 3, AeadKind::Audio, pt).unwrap();
        assert_eq!(
            wire_aead::open(&key32, "demo-room", 3, AeadKind::Audio, &env).unwrap(),
            pt
        );
        for other in [
            AeadKind::AudioCheckpoint,
            AeadKind::Frame,
            AeadKind::Input,
            AeadKind::Presence,
            AeadKind::Snapshot,
            AeadKind::InspectorScrub,
        ] {
            assert_eq!(
                wire_aead::open(&key32, "demo-room", 3, other, &env),
                Err(wire_aead::WireAeadError::CryptographicFailure)
            );
        }
        // And the reverse: other kinds do not open as Audio.
        let frame_env = wire_aead::seal(&key32, "demo-room", 3, AeadKind::Frame, pt).unwrap();
        assert!(wire_aead::open(&key32, "demo-room", 3, AeadKind::Audio, &frame_env).is_err());
        // Epoch / room binding.
        assert!(wire_aead::open(&key32, "demo-room", 4, AeadKind::Audio, &env).is_err());
        assert!(wire_aead::open(&key32, "other", 3, AeadKind::Audio, &env).is_err());
    }

    #[test]
    fn buffer_seal_open_roundtrip_with_fixed_capacity() {
        let key32 = [0x42u8; 32];
        let f = signed_frame(42, 1000);
        let plain = f.encode_to_vec();
        let mut sealed = Vec::with_capacity(plain.len() + AEAD_OVERHEAD);
        let mut opened = Vec::with_capacity(plain.len());
        let sealed_ptr = sealed.as_ptr();
        let opened_ptr = opened.as_ptr();

        for _ in 0..4 {
            wire_aead::seal_into(&key32, "demo-room", 3, AeadKind::Audio, &plain, &mut sealed)
                .unwrap();
            assert_eq!(sealed.len(), plain.len() + AEAD_OVERHEAD);
            wire_aead::open_into(
                &key32,
                "demo-room",
                3,
                AeadKind::Audio,
                &sealed,
                &mut opened,
            )
            .unwrap();
            assert_eq!(opened, plain);
        }
        // Buffers were reused (no reallocation).
        assert_eq!(sealed.as_ptr(), sealed_ptr);
        assert_eq!(opened.as_ptr(), opened_ptr);

        // Interop with the allocating API.
        let env = wire_aead::seal(&key32, "demo-room", 3, AeadKind::Audio, &plain).unwrap();
        wire_aead::open_into(&key32, "demo-room", 3, AeadKind::Audio, &env, &mut opened).unwrap();
        assert_eq!(opened, plain);
        assert_eq!(
            wire_aead::open(&key32, "demo-room", 3, AeadKind::Audio, &sealed).unwrap(),
            plain
        );
    }

    #[test]
    fn buffer_open_fails_closed_and_clears() {
        let key32 = [0x42u8; 32];
        let mut sealed = Vec::new();
        wire_aead::seal_into(&key32, "r", 1, AeadKind::Audio, b"secret", &mut sealed).unwrap();
        let mut out = Vec::from(&b"stale"[..]);
        // Wrong kind.
        assert!(wire_aead::open_into(&key32, "r", 1, AeadKind::Frame, &sealed, &mut out).is_err());
        assert!(out.is_empty());
        // Flipped ciphertext byte.
        let mut bad = sealed.clone();
        bad[wire_aead::AEAD_NONCE_LEN] ^= 1;
        assert!(wire_aead::open_into(&key32, "r", 1, AeadKind::Audio, &bad, &mut out).is_err());
        assert!(out.is_empty());
        // Truncated.
        assert_eq!(
            wire_aead::open_into(&key32, "r", 1, AeadKind::Audio, &sealed[..10], &mut out),
            Err(wire_aead::WireAeadError::CiphertextTooShort(10))
        );
        // Oversized room_id does not fit the AAD stack buffer; `out` is cleared on seal errors.
        let long_room = "x".repeat(200);
        assert!(!sealed.is_empty());
        assert!(matches!(
            wire_aead::seal_into(&key32, &long_room, 1, AeadKind::Audio, b"p", &mut sealed),
            Err(wire_aead::WireAeadError::RoomIdTooLong(200))
        ));
        assert!(
            sealed.is_empty(),
            "stale ciphertext must not survive an error"
        );
        sealed.extend_from_slice(b"stale");
        assert!(matches!(
            wire_aead::seal_into(&[0u8; 5], "r", 1, AeadKind::Audio, b"p", &mut sealed),
            Err(wire_aead::WireAeadError::BadKeyLen(5))
        ));
        assert!(sealed.is_empty());
    }

    #[test]
    fn buffer_api_enforces_per_kind_ceilings_before_work() {
        use crate::decode_limits::{MAX_AUDIO_CHECKPOINT_BYTES, MAX_AUDIO_FRAME_BYTES};
        let key32 = [0x42u8; 32];
        let mut out = Vec::new();
        // seal: plaintext over the kind ceiling.
        let too_big = vec![0u8; MAX_AUDIO_CHECKPOINT_BYTES + 1];
        assert!(matches!(
            wire_aead::seal_into(
                &key32,
                "r",
                1,
                AeadKind::AudioCheckpoint,
                &too_big,
                &mut out
            ),
            Err(wire_aead::WireAeadError::TooLarge { .. })
        ));
        // open: envelope over the kind ceiling is rejected without touching `out`'s capacity.
        let envelope = vec![0u8; MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD + 1];
        let mut reuse = Vec::with_capacity(8);
        let cap = reuse.capacity();
        assert!(matches!(
            wire_aead::open_into(&key32, "r", 1, AeadKind::Audio, &envelope, &mut reuse),
            Err(wire_aead::WireAeadError::TooLarge { .. })
        ));
        assert_eq!(reuse.capacity(), cap);
    }

    #[test]
    fn open_audio_envelope_discriminates_kind_and_reports_epoch() {
        let cur = [0x42u8; 32];
        let prev = [0x43u8; 32];
        let mut sealed = Vec::new();
        let mut out = Vec::new();

        // Frame under the current epoch.
        wire_aead::seal_into(&cur, "r", 5, AeadKind::Audio, b"frame", &mut sealed).unwrap();
        assert_eq!(
            open_audio_envelope_into(&cur, 5, Some((&prev, 4)), "r", &sealed, &mut out),
            Ok((AudioEnvelopeKind::Frame, 5))
        );
        assert_eq!(out, b"frame");

        // Checkpoint under the previous epoch (grace).
        wire_aead::seal_into(
            &prev,
            "r",
            4,
            AeadKind::AudioCheckpoint,
            b"ckpt",
            &mut sealed,
        )
        .unwrap();
        assert_eq!(
            open_audio_envelope_into(&cur, 5, Some((&prev, 4)), "r", &sealed, &mut out),
            Ok((AudioEnvelopeKind::Checkpoint, 4))
        );
        assert_eq!(out, b"ckpt");

        // Wrong room / no previous key / other kind: rejected and cleared.
        assert_eq!(
            open_audio_envelope_into(&cur, 5, None, "r", &sealed, &mut out),
            Err(WireAeadError::CryptographicFailure)
        );
        assert!(out.is_empty());
        wire_aead::seal_into(&cur, "r", 5, AeadKind::Frame, b"x", &mut sealed).unwrap();
        assert_eq!(
            open_audio_envelope_into(&cur, 5, None, "r", &sealed, &mut out),
            Err(WireAeadError::CryptographicFailure)
        );
        // Oversize (> frame ceiling) is rejected before decryption.
        let huge = vec![0u8; crate::decode_limits::MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD + 1];
        assert!(matches!(
            open_audio_envelope_into(&cur, 5, None, "r", &huge, &mut out),
            Err(WireAeadError::TooLarge { .. })
        ));
        // Between the checkpoint and frame ceilings and not a frame: plain auth failure.
        let mid = vec![0u8; crate::decode_limits::MAX_AUDIO_CHECKPOINT_BYTES + AEAD_OVERHEAD + 1];
        assert_eq!(
            open_audio_envelope_into(&cur, 5, None, "r", &mid, &mut out),
            Err(WireAeadError::CryptographicFailure)
        );
    }

    #[test]
    fn span_is_bound_to_one_stream_context() {
        let pub_bytes = key().verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let mut span = AudioSpanDigest::new();
        span.push_frame(&ctx, &tv::frame(1, 1)).unwrap();
        // Same span, epoch switched mid-way (grace period straddle): rejected, not absorbed.
        let next_epoch = AudioStreamCtx {
            epoch: tv::EPOCH + 1,
            ..ctx
        };
        assert_eq!(
            span.push_frame(&ctx_for_other_sub(&pub_bytes), &tv::frame(2, 2)),
            Err(AudioWireError::ContextMismatch)
        );
        assert_eq!(
            span.push_frame(&next_epoch, &tv::frame(2, 2)),
            Err(AudioWireError::ContextMismatch)
        );
        assert_eq!(span.count(), 1);
        span.push_frame(&ctx, &tv::frame(2, 2)).unwrap();

        // Auditing the same frames under another context is a caller error, never `DigestMismatch`.
        let mut ckpt = span.to_checkpoint().unwrap();
        sign_audio_checkpoint(&key(), tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).unwrap();
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &span, &ctx),
            CheckpointAudit::Verified
        );
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &span, &next_epoch),
            CheckpointAudit::ContextMismatch
        );
        // reset() releases the binding.
        span.reset();
        span.push_frame(&next_epoch, &tv::frame(1, 1)).unwrap();
    }

    fn ctx_for_other_sub<'a>(pub_bytes: &'a [u8; 32]) -> AudioStreamCtx<'a> {
        AudioStreamCtx {
            sender_sub: "someone-else",
            ..ctx_for(pub_bytes)
        }
    }

    #[test]
    fn equivocation_is_digest_mismatch_but_same_seq_twice_is_rejected() {
        let k = key();
        let pub_bytes = k.verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let vk = parse_session_pub(&pub_bytes).unwrap();

        // The sender checkpoints content A for seq 10..=11 …
        let (a10, a11) = (signed_frame(10, 10), signed_frame(11, 11));
        let mut sent = AudioSpanDigest::new();
        sent.verify_and_push_frame_view(&vk, &ctx, &a10.view())
            .unwrap();
        sent.verify_and_push_frame_view(&vk, &ctx, &a11.view())
            .unwrap();
        let mut ckpt = sent.to_checkpoint().unwrap();
        sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).unwrap();

        // … but a receiver holds a *validly signed* different seq 11 (equivocation).
        let mut other11 = tv::frame(11, 11);
        other11.payload[0] ^= 0xFF;
        sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut other11).unwrap();
        let mut got = AudioSpanDigest::new();
        got.verify_and_push_frame_view(&vk, &ctx, &a10.view())
            .unwrap();
        got.verify_and_push_frame_view(&vk, &ctx, &other11.view())
            .unwrap();
        assert_eq!(
            audit_checkpoint(Some(&ckpt), &got, &ctx),
            CheckpointAudit::DigestMismatch
        );

        // Two validly signed frames with the same seq can never both enter one span.
        assert_eq!(
            got.verify_and_push_frame_view(&vk, &ctx, &a11.view()),
            Err(AudioWireError::SeqNotIncreasing { last: 11, next: 11 })
        );
    }

    #[test]
    fn verify_and_push_absorbs_nothing_on_failure() {
        let k = key();
        let pub_bytes = k.verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let vk = parse_session_pub(&pub_bytes).unwrap();
        let mut span = AudioSpanDigest::new();
        let mut bad = signed_frame(1, 1);
        bad.payload[0] ^= 1;
        assert_eq!(
            span.verify_and_push_frame_view(&vk, &ctx, &bad.view()),
            Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
        );
        assert_eq!(span.count(), 0);
        assert_eq!(span.span(), None);
        // Key / context mismatch is rejected before any hashing.
        let other = parse_session_pub(
            &crate::wire_crypto::generate_signing_key()
                .verifying_key()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(
            span.verify_and_push_frame_view(&other, &ctx, &signed_frame(1, 1).view()),
            Err(AudioWireError::SessionPubMismatch)
        );
        assert_eq!(span.count(), 0);
        span.verify_and_push_frame_view(&vk, &ctx, &signed_frame(1, 1).view())
            .unwrap();
        assert_eq!(span.count(), 1);
    }

    #[test]
    fn checkpoint_ceiling_is_enforced_on_the_sender_too() {
        let k = key();
        let pub_bytes = k.verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let max = MAX_AUDIO_CHECKPOINT_FRAMES as u64;
        let mut span = AudioSpanDigest::new();
        for seq in 1..=max {
            span.push_frame(&ctx, &tv::frame(seq, seq)).unwrap();
        }
        let mut ok = span.to_checkpoint().unwrap();
        sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ok).unwrap();
        span.push_frame(&ctx, &tv::frame(max + 1, max + 1)).unwrap();
        assert_eq!(span.to_checkpoint(), Err(AudioWireError::SpanTooLong));
        // Even a hand-built over-long checkpoint cannot be signed or verified.
        let mut over = ok.clone();
        over.end_seq += 1;
        over.frame_count += 1;
        assert_eq!(
            sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut over),
            Err(AudioWireError::SpanTooLong)
        );
        assert_eq!(
            verify_audio_checkpoint(&ctx, &over),
            Err(AudioWireError::SpanTooLong)
        );
    }

    #[test]
    fn seq_jump_larger_than_tick_advance_is_not_trusted_as_loss() {
        // 2 frames "lost" but only 1 tick elapsed: impossible for an honest sender.
        assert_eq!(classify_seq_step(10, 100, 13, 101), SeqStep::Stale);
        assert_eq!(
            classify_seq_step(10, 100, 13, 103),
            SeqStep::MissingFrames { missing: 2 }
        );
    }

    #[test]
    fn weak_session_pub_is_rejected() {
        // Identity point (y = 1): small-order, accepted by naive OTP verify, refused here.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        assert_eq!(
            parse_session_pub(&identity).err(),
            Some(AudioWireError::WeakSessionPub)
        );
    }

    #[test]
    fn cached_verifying_key_path_matches() {
        let f = signed_frame(42, 1000);
        let pub_bytes = key().verifying_key().to_bytes();
        let ctx = ctx_for(&pub_bytes);
        let vk = parse_session_pub(&pub_bytes).unwrap();
        verify_audio_frame_with(&vk, &ctx, &f).unwrap();
        let mut t = f.clone();
        t.seq += 1;
        assert!(verify_audio_frame_with(&vk, &ctx, &t).is_err());
        // A key that does not match ctx.session_pub fails closed.
        let other = parse_session_pub(
            &crate::wire_crypto::generate_signing_key()
                .verifying_key()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(
            verify_audio_frame_with(&other, &ctx, &f),
            Err(AudioWireError::SessionPubMismatch)
        );
        // Wrong-length keys are rejected at parse time (small-order keys fail `verify_strict`).
        assert!(parse_session_pub(&[0u8; 31]).is_err());
    }

    #[test]
    fn stack_aad_matches_string_aad() {
        let key32 = [0x42u8; 32];
        // Cross-open between the allocating (String AAD) and buffer (stack AAD) paths proves
        // the AAD bytes are identical for max-width epoch and max-length room_id.
        let room = "r".repeat(ROOM_ID_MAX_BYTES);
        let mut sealed = Vec::new();
        wire_aead::seal_into(
            &key32,
            &room,
            u64::MAX,
            AeadKind::AudioCheckpoint,
            b"x",
            &mut sealed,
        )
        .unwrap();
        assert_eq!(
            wire_aead::open(&key32, &room, u64::MAX, AeadKind::AudioCheckpoint, &sealed).unwrap(),
            b"x"
        );
    }

    #[test]
    fn wire_frame_has_no_stream_identity_and_overhead_is_pinned() {
        let k = key();
        let key32 = [0x42u8; 32];

        // Realistic counters: 24 kbps / 20 ms Opus = 60-byte payload.
        let mut f = tv::frame((1 << 28) - 1, (1 << 28) - 1);
        sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut f).unwrap();
        let plain = f.encode_to_vec();
        // No identity strings / session_pub on the wire.
        for needle in [
            tv::ROOM_ID.as_bytes(),
            tv::SENDER_SUB.as_bytes(),
            &k.verifying_key().to_bytes()[..],
        ] {
            assert!(!plain.windows(needle.len()).any(|w| w == needle));
        }
        let sealed =
            wire_aead::seal(&key32, tv::ROOM_ID, tv::EPOCH, AeadKind::Audio, &plain).unwrap();
        let overhead = sealed.len() - f.payload.len();
        assert!(
            overhead <= AUDIO_FRAME_OVERHEAD_REALISTIC_MAX,
            "overhead {overhead}"
        );
        // Exact pin: seq(1+4) + tick(1+4) + ts(1+6) + codec(2) + payload tag/len(2) + sig(2+64)
        // + AEAD 40 = 127.
        assert_eq!(overhead, 127);

        // Worst case: u64::MAX counters (10-byte varints).
        let mut w = tv::frame(u64::MAX, u64::MAX);
        w.timestamp_ms = u64::MAX;
        sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut w).unwrap();
        let worst = wire_aead::seal(
            &key32,
            tv::ROOM_ID,
            tv::EPOCH,
            AeadKind::Audio,
            &w.encode_to_vec(),
        )
        .unwrap();
        assert!(worst.len() - w.payload.len() <= AUDIO_FRAME_OVERHEAD_WORST_MAX);
        assert_eq!(AUDIO_AEAD_OVERHEAD, 40);
    }

    #[test]
    fn max_size_frame_fits_wire_class() {
        let k = key();
        let mut f = tv::frame(u64::MAX, u64::MAX);
        f.timestamp_ms = u64::MAX;
        f.payload = vec![0xAB; MAX_AUDIO_PAYLOAD_BYTES];
        sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut f).unwrap();
        assert!(f.encode_to_vec().len() <= crate::decode_limits::MAX_AUDIO_FRAME_BYTES);
    }
}
