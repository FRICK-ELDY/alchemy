use crate::wire_aead::{open_into_current_or_prev, AeadKind, WireAeadError};
use crate::AudioFrame;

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

/// Which audio envelope an opened `…/audio/{sender_sub}` sample was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEnvelopeKind {
    Frame,
    Checkpoint,
}

/// Receive step for `…/audio/{sender_sub}`: open `envelope` into `out` and report **what** it was
/// and **which epoch** opened it (feed that epoch into [`super::AudioStreamCtx`]).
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
