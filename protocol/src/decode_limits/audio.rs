use prost::Message;

use crate::audio_wire::{parse_audio_frame_view, AudioFrameView};
use crate::wire_crypto::PUBLIC_KEY_LENGTH;
use crate::{AudioCheckpoint, AudioCodec, AudioFrame, VoiceReportClip, ROOM_ID_MAX_BYTES};

use super::ceilings::{
    check_bytes, check_count, check_exact_bytes, check_payload_bytes, check_str,
    CheckedDecodeError, DecodeLimitError, WireClass, AUDIO_DIGEST_BYTES,
    MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_PAYLOAD_BYTES, MAX_INTENT_SIG_BYTES,
    MAX_PRESENCE_SUB_BYTES, MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM,
    MAX_VOICE_REPORT_FRAMES_PER_STREAM, MAX_VOICE_REPORT_STREAMS,
};

/// Post-decode `AudioFrame` ceilings + codec (x0149). Fail-closed on unspecified / unknown codec.
pub fn check_audio_frame(frame: &AudioFrame) -> Result<(), DecodeLimitError> {
    check_audio_frame_fields(frame.codec, &frame.payload, &frame.sig)
}

/// [`check_audio_frame`] on borrowed fields (shared with the zero-copy view decode).
pub fn check_audio_frame_fields(
    codec: i32,
    payload: &[u8],
    sig: &[u8],
) -> Result<(), DecodeLimitError> {
    check_bytes("payload", payload, MAX_AUDIO_PAYLOAD_BYTES)?;
    check_exact_bytes("sig", sig, MAX_INTENT_SIG_BYTES)?;
    match AudioCodec::try_from(codec) {
        Ok(AudioCodec::Opus) => Ok(()),
        _ => Err(DecodeLimitError::ValueOutOfRange {
            field: "codec",
            value: u64::from(codec as u32),
            max: AudioCodec::Opus as u64,
        }),
    }
}

/// Post-decode `AudioCheckpoint` shape: span arithmetic, digest length, sig length (x0149).
pub fn check_audio_checkpoint(ckpt: &AudioCheckpoint) -> Result<(), DecodeLimitError> {
    check_exact_bytes("frames_digest", &ckpt.frames_digest, AUDIO_DIGEST_BYTES)?;
    check_exact_bytes("sig", &ckpt.sig, MAX_INTENT_SIG_BYTES)?;
    if ckpt.frame_count > MAX_AUDIO_CHECKPOINT_FRAMES {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "frame_count",
            value: u64::from(ckpt.frame_count),
            max: u64::from(MAX_AUDIO_CHECKPOINT_FRAMES),
        });
    }
    // `end_seq >= start_seq` and `frame_count == end_seq - start_seq + 1`.
    let expected = ckpt
        .end_seq
        .checked_sub(ckpt.start_seq)
        .and_then(|d| d.checked_add(1));
    if expected != Some(u64::from(ckpt.frame_count)) {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "frame_count",
            value: u64::from(ckpt.frame_count),
            max: expected.unwrap_or(0),
        });
    }
    Ok(())
}

/// Post-decode `VoiceReportClip` structural ceilings (x0149; HTTP intake enforces byte size).
pub fn check_voice_report_clip(clip: &VoiceReportClip) -> Result<(), DecodeLimitError> {
    check_str("room_id", &clip.room_id, ROOM_ID_MAX_BYTES)?;
    check_count("streams", clip.streams.len(), MAX_VOICE_REPORT_STREAMS)?;
    for s in &clip.streams {
        check_str("stream.sender_sub", &s.sender_sub, MAX_PRESENCE_SUB_BYTES)?;
        if crate::validate_audio_sender_sub(&s.sender_sub).is_err() {
            return Err(DecodeLimitError::InvalidKeySegment {
                field: "stream.sender_sub",
            });
        }
        check_exact_bytes("stream.session_pub", &s.session_pub, PUBLIC_KEY_LENGTH)?;
        check_count(
            "stream.frames",
            s.frames.len(),
            MAX_VOICE_REPORT_FRAMES_PER_STREAM,
        )?;
        check_count(
            "stream.checkpoints",
            s.checkpoints.len(),
            MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM,
        )?;
        for f in &s.frames {
            check_audio_frame(f)?;
        }
        for c in &s.checkpoints {
            check_audio_checkpoint(c)?;
        }
    }
    Ok(())
}

/// Zero-copy decode of an `AudioFrame` (x0149 receive hot path): borrows `payload` / `sig` from
/// `payload_bytes` (the AEAD-opened buffer), so nothing is allocated. (`AudioFrame::decode` /
/// `merge` copy every `bytes` field into a fresh allocation, i.e. two heap allocations per frame.)
///
/// Same acceptance as prost for known fields (last-wins scalars, unknown fields skipped) plus
/// [`check_audio_frame_fields`]. The view must not outlive `payload_bytes`.
pub fn decode_audio_frame_view_checked(
    payload_bytes: &[u8],
) -> Result<AudioFrameView<'_>, CheckedDecodeError> {
    check_payload_bytes(WireClass::Audio, payload_bytes.len())
        .map_err(CheckedDecodeError::Limit)?;
    let view = parse_audio_frame_view(payload_bytes).map_err(CheckedDecodeError::Malformed)?;
    check_audio_frame_fields(view.codec, view.payload, view.sig)
        .map_err(CheckedDecodeError::Limit)?;
    Ok(view)
}

/// Decode + post-check `AudioFrame` after payload byte gate (x0149).
pub fn decode_audio_frame_checked(payload: &[u8]) -> Result<AudioFrame, CheckedDecodeError> {
    check_payload_bytes(WireClass::Audio, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let frame = AudioFrame::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_audio_frame(&frame).map_err(CheckedDecodeError::Limit)?;
    Ok(frame)
}

/// Allocation-free walk of a `VoiceReportClip` that enforces the stream / frame / checkpoint
/// count ceilings before prost allocates. Stricter than prost for malformed input (groups,
/// wrong wire types on `streams` / `frames` / `checkpoints` are rejected).
fn prescan_voice_report_counts(mut clip: &[u8]) -> Result<(), CheckedDecodeError> {
    use crate::audio_wire::{read_len_delimited, read_varint, skip_field};
    let bad = CheckedDecodeError::Malformed;
    let over = |field: &'static str, count: usize, max: usize| {
        CheckedDecodeError::Limit(DecodeLimitError::TooManyEntries { field, count, max })
    };
    let mut streams = 0usize;
    while !clip.is_empty() {
        let key = read_varint(&mut clip).map_err(bad)?;
        if key > u64::from(u32::MAX) {
            return Err(bad("field key overflow"));
        }
        let (tag, wire_type) = (key >> 3, key & 7);
        match (tag, wire_type) {
            (0, _) => return Err(bad("field tag 0")),
            (2, 2) => {
                let mut stream = read_len_delimited(&mut clip).map_err(bad)?;
                streams += 1;
                if streams > MAX_VOICE_REPORT_STREAMS {
                    return Err(over("streams", streams, MAX_VOICE_REPORT_STREAMS));
                }
                let (mut frames, mut ckpts) = (0usize, 0usize);
                while !stream.is_empty() {
                    let skey = read_varint(&mut stream).map_err(bad)?;
                    if skey > u64::from(u32::MAX) {
                        return Err(bad("field key overflow"));
                    }
                    match (skey >> 3, skey & 7) {
                        (0, _) => return Err(bad("field tag 0")),
                        (4, 2) => {
                            read_len_delimited(&mut stream).map_err(bad)?;
                            frames += 1;
                            if frames > MAX_VOICE_REPORT_FRAMES_PER_STREAM {
                                return Err(over(
                                    "stream.frames",
                                    frames,
                                    MAX_VOICE_REPORT_FRAMES_PER_STREAM,
                                ));
                            }
                        }
                        (5, 2) => {
                            read_len_delimited(&mut stream).map_err(bad)?;
                            ckpts += 1;
                            if ckpts > MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM {
                                return Err(over(
                                    "stream.checkpoints",
                                    ckpts,
                                    MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM,
                                ));
                            }
                        }
                        (4 | 5, _) => return Err(bad("wrong wire type for frames/checkpoints")),
                        (_, wt) => skip_field(wt, &mut stream).map_err(bad)?,
                    }
                }
            }
            (2, _) => return Err(bad("wrong wire type for streams")),
            (_, wt) => skip_field(wt, &mut clip).map_err(bad)?,
        }
    }
    Ok(())
}

/// Decode + post-check `VoiceReportClip` after the body byte gate (x0149 ceilings; the HTTP
/// intake in x0153 owns authN / DB checks).
pub fn decode_voice_report_clip_checked(
    payload: &[u8],
) -> Result<VoiceReportClip, CheckedDecodeError> {
    check_payload_bytes(WireClass::VoiceReport, payload.len())
        .map_err(CheckedDecodeError::Limit)?;
    // `Message::decode` allocates every element before any count check can run (a 2-byte empty
    // frame becomes an ~80-byte struct). Count first, without allocating, so memory stays bounded.
    prescan_voice_report_counts(payload)?;
    let clip = VoiceReportClip::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_voice_report_clip(&clip).map_err(CheckedDecodeError::Limit)?;
    Ok(clip)
}

/// Decode + post-check `AudioCheckpoint` after payload byte gate (x0149).
pub fn decode_audio_checkpoint_checked(
    payload: &[u8],
) -> Result<AudioCheckpoint, CheckedDecodeError> {
    check_payload_bytes(WireClass::AudioCheckpoint, payload.len())
        .map_err(CheckedDecodeError::Limit)?;
    let ckpt = AudioCheckpoint::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_audio_checkpoint(&ckpt).map_err(CheckedDecodeError::Limit)?;
    Ok(ckpt)
}
