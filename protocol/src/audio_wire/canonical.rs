use ed25519_dalek::{Signer, VerifyingKey};

use crate::decode_limits::{
    AUDIO_DIGEST_BYTES, MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_PAYLOAD_BYTES,
};
use crate::wire_aead::AEAD_OVERHEAD;
use crate::wire_crypto::{
    signature_from, verifying_key_from, SigningKey, WireCryptoError, PUBLIC_KEY_LENGTH,
};
use crate::{
    AudioCheckpoint, AudioCodec, AudioFrame, AUDIO_SENDER_SUB_MAX_BYTES, ROOM_ID_MAX_BYTES,
};

use super::view::AudioFrameView;

/// Frame signing domain (ASCII, ends with `|`).
pub const AUDIO_FRAME_SIGN_DOMAIN: &[u8] = b"alchemy/audio/v1|";
/// Checkpoint signing domain (ASCII, ends with `|`).
pub const AUDIO_CHECKPOINT_SIGN_DOMAIN: &[u8] = b"alchemy/audio-ckpt/v1|";

/// Stream context bytes: `u16 + room_id + u16 + sender_sub + session_pub + u64 epoch`.
pub(super) const CTX_CANON_MAX: usize =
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
    /// [`super::AudioSpanDigest::push_frame`] requires strictly increasing `seq`.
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
pub(super) struct Canon {
    buf: [u8; CANON_CAP],
    len: usize,
}

impl Canon {
    pub(super) fn new() -> Self {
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

    pub(super) fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Byte length of the stream-context part of the canonical bytes (after the domain).
pub(super) fn ctx_wire_len(ctx: &AudioStreamCtx<'_>) -> usize {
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
pub(super) fn put_ctx(
    c: &mut Canon,
    domain: &[u8],
    ctx: &AudioStreamCtx<'_>,
) -> Result<(), AudioWireError> {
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

pub(super) fn canon_frame_view(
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
pub(super) fn verify_canon(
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
