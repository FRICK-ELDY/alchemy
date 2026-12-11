//! Pre-decode byte limits and post-decode count/string limits (x003b).
//!
//! Guarantees: class-specific ceilings reject oversized Zenoh samples before / just
//! after prost decode so host and client do not allocate unbounded from peer payloads.
//! Callers should use [`ZBytes::len`](https://docs.rs/zenoh/latest/zenoh/bytes/struct.ZBytes.html)
//! (or equivalent) **before** `to_bytes()` / contiguous copy when the transport exposes a length.
//!
//! Non-guarantees: router max-payload / per-peer QoS.
//! Fuzz: `protocol/fuzz` (x004c / P3-9) runs class decode + these checks.
//!
//! # Frame upsert / remove ceilings
//! [`MAX_FRAME_UPSERTS`] / [`MAX_FRAME_REMOVES`] are **DoS bounds**, not the host's steady
//! publish size. Demo host scenes stay far below. If host publish budgets grow toward these
//! limits, raise the constants and host-side guards together so clients do not silently
//! drop every frame.

use prost::Message;

use crate::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use crate::{
    audio_wire::{parse_audio_frame_view, AudioFrameView},
    AudioCheckpoint, AudioCodec, AudioFrame, InputEvent, InspectorPosScrub, PresenceState,
    RenderFrame, SceneManifest, SimState, VoiceReportClip, ROOM_ID_MAX_BYTES, USER_ROOT_SLOTS_MAX,
};

/// Ed25519 signature wire length ceiling (aligned with [`SIGNATURE_LENGTH`]).
pub const MAX_INTENT_SIG_BYTES: usize = SIGNATURE_LENGTH;

/// Wire message class for pre-decode sizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireClass {
    Manifest,
    Frame,
    Presence,
    Input,
    /// Planned handover full sim state (x00b0); larger than Frame (f64 + deltas).
    SimState,
    /// Sender-signed voice frame plaintext (protobuf `AudioFrame`; x0149).
    Audio,
    /// ~1 s sender-signed voice checkpoint plaintext (protobuf `AudioCheckpoint`; x0149).
    AudioCheckpoint,
    /// `VoiceReportClip` HTTP submission body (x0149 ceiling; intake lands in x0153). Not a Zenoh
    /// class and never produced by [`crate::wire_aead::AeadKind`].
    VoiceReport,
}

impl WireClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Frame => "frame",
            Self::Presence => "presence",
            Self::Input => "input",
            Self::SimState => "sim_state",
            Self::Audio => "audio",
            Self::AudioCheckpoint => "audio_checkpoint",
            Self::VoiceReport => "voice_report",
        }
    }
}

/// Pre-decode payload byte ceilings (inclusive).
/// World SceneBudget (`World.SceneBudget` / x00a2) mirrors `MAX_MANIFEST_BYTES` for JSON scene CAS.
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = 256 * 1024;
pub const MAX_PRESENCE_BYTES: usize = 64 * 1024;
pub const MAX_INPUT_BYTES: usize = 32 * 1024;
/// Full-scene quantum-free state (x00b0); aligned with Manifest ceiling.
pub const MAX_SIM_STATE_BYTES: usize = 1024 * 1024;
/// Opus single-frame ceiling (RFC 6716 §3.2.1: 1275 bytes).
pub const MAX_AUDIO_PAYLOAD_BYTES: usize = 1275;
/// `AudioFrame` protobuf plaintext ceiling (payload + tags/varints + 64-byte sig; x0149).
pub const MAX_AUDIO_FRAME_BYTES: usize = 2048;
/// `AudioCheckpoint` protobuf plaintext ceiling (x0149).
pub const MAX_AUDIO_CHECKPOINT_BYTES: usize = 256;
/// BLAKE3 digest length for `AudioCheckpoint.frames_digest`.
pub const AUDIO_DIGEST_BYTES: usize = 32;
/// `AudioCheckpoint.frame_count` ceiling: ~1 s @ 20 ms = 50 frames; 3x margin for timer jitter.
pub const MAX_AUDIO_CHECKPOINT_FRAMES: u32 = 150;
/// `VoiceReportClip` body ceiling (DoS bound, not a promise to accept full clips; x0153 may tighten
/// per request). Together with the allocation-free count pre-scan in
/// [`decode_voice_report_clip_checked`] (≤ 64 x 3100 frames) decode memory stays in the tens of MiB.
pub const MAX_VOICE_REPORT_BYTES: usize = 8 * 1024 * 1024;

/// Post-decode repeated-field ceilings.
/// Keep in sync with `World.SceneBudget.max_entries/0` (x00a2).
pub const MAX_MANIFEST_ENTRIES: usize = 4096;
/// DoS bound — see module docs (not a host steady-state publish quota).
pub const MAX_FRAME_UPSERTS: usize = 4096;
pub const MAX_FRAME_REMOVES: usize = 4096;
pub const MAX_PRESENCE_ASSIGNMENTS: usize = USER_ROOT_SLOTS_MAX;
/// Same DoS bound as Manifest entries / Frame upserts (x00b0).
pub const MAX_SIM_STATE_ENTITIES: usize = MAX_MANIFEST_ENTRIES;
/// Sparse `SceneSnapshot` node ceiling (same DoS bound as Manifest entries; S12).
pub const MAX_SCENE_SNAPSHOT_NODES: usize = MAX_MANIFEST_ENTRIES;
/// Sparse `SceneSnapshot` component ceiling (up to 8 components per node average; S12).
pub const MAX_SCENE_SNAPSHOT_COMPONENTS: usize = MAX_MANIFEST_ENTRIES * 8;
/// Sparse `SceneSnapshot` property ceilings (DoS amplification guard; S12).
pub const MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM: usize = 64;
pub const MAX_SCENE_SNAPSHOT_TOTAL_PROPS: usize = 65_536;
pub const MAX_SCENE_SNAPSHOT_PROP_BYTES: usize = 1_024;
pub const MAX_SCENE_SNAPSHOT_BLAKE3_BYTES: usize = 32;
pub const MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES: usize = 32;
/// `VoiceReportClip` ceilings (x0149): 60 s ring @ 20 ms = 3000 frames + margin per stream.
pub const MAX_VOICE_REPORT_STREAMS: usize = 64;
pub const MAX_VOICE_REPORT_FRAMES_PER_STREAM: usize = 3_100;
pub const MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM: usize = 70;

/// Post-decode string / JWT / key ceilings (bytes).
pub const MAX_PROTOCOL_PIN_BYTES: usize = 128;
pub const MAX_BLAKE3_HEX_BYTES: usize = 64;
pub const MAX_JWT_STRING_BYTES: usize = 16 * 1024;
pub const MAX_PRESENCE_SUB_BYTES: usize = 128;
/// `session_pub` must be empty (pre-bind omit) or ≤ Ed25519 pub length.
pub const MAX_SESSION_PUB_BYTES: usize = PUBLIC_KEY_LENGTH;

/// Why a sample was rejected by decode limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeLimitError {
    PayloadTooLarge {
        class: WireClass,
        len: usize,
        max: usize,
    },
    TooManyEntries {
        field: &'static str,
        count: usize,
        max: usize,
    },
    StringTooLong {
        field: &'static str,
        len: usize,
        max: usize,
    },
    BytesTooLong {
        field: &'static str,
        len: usize,
        max: usize,
    },
    /// A key-segment field is empty or has characters outside `[A-Za-z0-9_-]` (x0149).
    InvalidKeySegment { field: &'static str },
    /// Fixed-width bytes field shorter than required (x0149 signatures / digests).
    BytesTooShort {
        field: &'static str,
        len: usize,
        min: usize,
    },
    /// Numeric field outside the documented wire range (x00af `Entity.holder`).
    ValueOutOfRange {
        field: &'static str,
        value: u64,
        max: u64,
    },
}

impl std::fmt::Display for DecodeLimitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PayloadTooLarge { class, len, max } => {
                write!(
                    f,
                    "{} payload too large: {len} > {max} bytes",
                    class.as_str()
                )
            }
            Self::TooManyEntries { field, count, max } => {
                write!(f, "too many {field}: {count} > {max}")
            }
            Self::StringTooLong { field, len, max } => {
                write!(f, "{field} too long: {len} > {max} bytes")
            }
            Self::BytesTooLong { field, len, max } => {
                write!(f, "{field} too long: {len} > {max} bytes")
            }
            Self::InvalidKeySegment { field } => write!(f, "{field} is not a valid key segment"),
            Self::BytesTooShort { field, len, min } => {
                write!(f, "{field} too short: {len} < {min} bytes")
            }
            Self::ValueOutOfRange { field, value, max } => {
                write!(f, "{field} out of range: {value} > {max}")
            }
        }
    }
}

impl std::error::Error for DecodeLimitError {}

/// Max payload bytes for `class` (inclusive).
pub const fn max_payload_bytes(class: WireClass) -> usize {
    match class {
        WireClass::Manifest => MAX_MANIFEST_BYTES,
        WireClass::Frame => MAX_FRAME_BYTES,
        WireClass::Presence => MAX_PRESENCE_BYTES,
        WireClass::Input => MAX_INPUT_BYTES,
        WireClass::SimState => MAX_SIM_STATE_BYTES,
        WireClass::Audio => MAX_AUDIO_FRAME_BYTES,
        WireClass::AudioCheckpoint => MAX_AUDIO_CHECKPOINT_BYTES,
        WireClass::VoiceReport => MAX_VOICE_REPORT_BYTES,
    }
}

/// Reject before contiguous copy / `Message::decode` when the sample length exceeds the ceiling.
pub fn check_payload_bytes(class: WireClass, len: usize) -> Result<(), DecodeLimitError> {
    let max = max_payload_bytes(class);
    if len > max {
        Err(DecodeLimitError::PayloadTooLarge { class, len, max })
    } else {
        Ok(())
    }
}

fn check_str(field: &'static str, value: &str, max: usize) -> Result<(), DecodeLimitError> {
    let len = value.len();
    if len > max {
        Err(DecodeLimitError::StringTooLong { field, len, max })
    } else {
        Ok(())
    }
}

fn check_bytes(field: &'static str, value: &[u8], max: usize) -> Result<(), DecodeLimitError> {
    let len = value.len();
    if len > max {
        Err(DecodeLimitError::BytesTooLong { field, len, max })
    } else {
        Ok(())
    }
}

/// Reject any length other than `exactly` (signatures / digests are fixed-width; empty is invalid).
fn check_exact_bytes(
    field: &'static str,
    value: &[u8],
    exactly: usize,
) -> Result<(), DecodeLimitError> {
    let len = value.len();
    if len == exactly {
        Ok(())
    } else if len > exactly {
        Err(DecodeLimitError::BytesTooLong {
            field,
            len,
            max: exactly,
        })
    } else {
        Err(DecodeLimitError::BytesTooShort {
            field,
            len,
            min: exactly,
        })
    }
}

fn check_count(field: &'static str, count: usize, max: usize) -> Result<(), DecodeLimitError> {
    if count > max {
        Err(DecodeLimitError::TooManyEntries { field, count, max })
    } else {
        Ok(())
    }
}

/// Post-decode Manifest structural limits (entries + strings).
pub fn check_manifest(manifest: &SceneManifest) -> Result<(), DecodeLimitError> {
    check_str("room_id", &manifest.room_id, ROOM_ID_MAX_BYTES)?;
    check_str(
        "protocol_pin",
        &manifest.protocol_pin,
        MAX_PROTOCOL_PIN_BYTES,
    )?;
    check_str(
        "host_attestation",
        &manifest.host_attestation,
        MAX_JWT_STRING_BYTES,
    )?;
    check_str("world_seal", &manifest.world_seal, MAX_JWT_STRING_BYTES)?;
    check_count("entries", manifest.entries.len(), MAX_MANIFEST_ENTRIES)?;
    for entry in &manifest.entries {
        check_str("entry.blake3", &entry.blake3, MAX_BLAKE3_HEX_BYTES)?;
    }
    Ok(())
}

fn check_scene_snapshot_props(
    props: &[crate::SceneSnapshotProp],
    total_props: &mut usize,
) -> Result<(), DecodeLimitError> {
    check_count(
        "scene_snapshot.item.props",
        props.len(),
        MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM,
    )?;
    *total_props = total_props.saturating_add(props.len());
    check_count(
        "scene_snapshot.total_props",
        *total_props,
        MAX_SCENE_SNAPSHOT_TOTAL_PROPS,
    )?;
    for prop in props {
        if let Some(ref v) = prop.value {
            match v {
                crate::scene_snapshot_prop::Value::BytesVal(b) => {
                    check_bytes(
                        "scene_snapshot.prop.bytes_val",
                        b,
                        MAX_SCENE_SNAPSHOT_PROP_BYTES,
                    )?;
                }
                crate::scene_snapshot_prop::Value::Blake3Val(b) => {
                    check_bytes(
                        "scene_snapshot.prop.blake3_val",
                        b,
                        MAX_SCENE_SNAPSHOT_BLAKE3_BYTES,
                    )?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn check_scene_snapshot(snap: &crate::SceneSnapshot) -> Result<(), DecodeLimitError> {
    if !snap.op_chain_hash.is_empty()
        && snap.op_chain_hash.len() != MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES
    {
        if snap.op_chain_hash.len() > MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES {
            return Err(DecodeLimitError::BytesTooLong {
                field: "scene_snapshot.op_chain_hash",
                len: snap.op_chain_hash.len(),
                max: MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES,
            });
        }
        return Err(DecodeLimitError::BytesTooShort {
            field: "scene_snapshot.op_chain_hash",
            len: snap.op_chain_hash.len(),
            min: MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES,
        });
    }
    check_count(
        "scene_snapshot.nodes",
        snap.nodes.len(),
        MAX_SCENE_SNAPSHOT_NODES,
    )?;
    check_count(
        "scene_snapshot.components",
        snap.components.len(),
        MAX_SCENE_SNAPSHOT_COMPONENTS,
    )?;
    check_count(
        "scene_snapshot.duplicate_origins",
        snap.duplicate_origins.len(),
        MAX_SCENE_SNAPSHOT_NODES,
    )?;
    let mut total_props: usize = 0;
    for node in &snap.nodes {
        check_scene_snapshot_props(&node.props, &mut total_props)?;
    }
    for comp in &snap.components {
        check_scene_snapshot_props(&comp.props, &mut total_props)?;
    }
    Ok(())
}

/// Post-decode Frame upserts / removes / ack-seq ceilings / holder range.
pub const MAX_VISUAL_OVERRIDES: usize = 4096;
pub const MAX_DUAL_AST_STATES: usize = 4096;

pub fn check_frame(frame: &RenderFrame) -> Result<(), DecodeLimitError> {
    check_count("upserts", frame.upserts.len(), MAX_FRAME_UPSERTS)?;
    check_count("removes", frame.removes.len(), MAX_FRAME_REMOVES)?;
    check_count(
        "acked_intent_seq",
        frame.acked_intent_seq.len(),
        USER_ROOT_SLOTS_MAX,
    )?;
    check_count(
        "visual_overrides",
        frame.visual_overrides.len(),
        MAX_VISUAL_OVERRIDES,
    )?;
    if let Some(ref snap) = frame.scene_snapshot {
        check_scene_snapshot(snap)?;
    }
    let holder_max = USER_ROOT_SLOTS_MAX as u64;
    for e in &frame.upserts {
        if u64::from(e.holder) > holder_max {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "entity.holder",
                value: u64::from(e.holder),
                max: holder_max,
            });
        }
    }
    Ok(())
}

/// Post-decode SimState entity / string / holder ceilings (x00b0 / S12).
pub fn check_sim_state(state: &SimState) -> Result<(), DecodeLimitError> {
    check_str("protocol_pin", &state.protocol_pin, MAX_PROTOCOL_PIN_BYTES)?;
    check_str("room_id", &state.room_id, ROOM_ID_MAX_BYTES)?;
    check_count("entities", state.entities.len(), MAX_SIM_STATE_ENTITIES)?;
    check_count(
        "dual_ast_states",
        state.dual_ast_states.len(),
        MAX_DUAL_AST_STATES,
    )?;
    if let Some(ref snap) = state.scene_snapshot {
        check_scene_snapshot(snap)?;
    }
    check_bytes("host_sig", &state.host_sig, SIGNATURE_LENGTH)?;
    let holder_max = USER_ROOT_SLOTS_MAX as u64;
    for e in &state.entities {
        if u64::from(e.holder) > holder_max {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "sim_entity.holder",
                value: u64::from(e.holder),
                max: holder_max,
            });
        }
    }
    Ok(())
}

/// Post-decode Presence assignment / string ceilings.
pub fn check_presence(state: &PresenceState) -> Result<(), DecodeLimitError> {
    check_str("protocol_pin", &state.protocol_pin, MAX_PROTOCOL_PIN_BYTES)?;
    check_count(
        "assignments",
        state.assignments.len(),
        MAX_PRESENCE_ASSIGNMENTS,
    )?;
    for a in &state.assignments {
        check_str("assignment.sub", &a.sub, MAX_PRESENCE_SUB_BYTES)?;
        // Empty = not announced (x014d); otherwise exactly an Ed25519 public key.
        if !a.session_pub.is_empty() {
            check_exact_bytes("assignment.session_pub", &a.session_pub, PUBLIC_KEY_LENGTH)?;
        }
    }
    Ok(())
}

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

/// Post-decode Input token / session key ceilings (before host authorize).
pub fn check_input(event: &InputEvent) -> Result<(), DecodeLimitError> {
    check_str("room_token", &event.room_token, MAX_JWT_STRING_BYTES)?;
    check_bytes("session_pub", &event.session_pub, MAX_SESSION_PUB_BYTES)?;
    check_bytes("intent_sig", &event.intent_sig, MAX_INTENT_SIG_BYTES)?;
    Ok(())
}

/// Post-decode Inspector POS scrub ceilings (x012a; before host authorize).
pub fn check_inspector_pos_scrub(scrub: &InspectorPosScrub) -> Result<(), DecodeLimitError> {
    check_str("room_id", &scrub.room_id, ROOM_ID_MAX_BYTES)?;
    check_bytes("session_pub", &scrub.session_pub, MAX_SESSION_PUB_BYTES)?;
    check_bytes("sig", &scrub.sig, MAX_INTENT_SIG_BYTES)?;
    if scrub.entity_id == 0 {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "entity_id",
            value: 0,
            max: u64::from(u32::MAX),
        });
    }
    if scrub.dirty_mask & crate::scrub_dirty::ANY == 0 {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "dirty_mask",
            value: u64::from(scrub.dirty_mask),
            max: u64::from(crate::scrub_dirty::ANY),
        });
    }
    if scrub.dirty_mask & !crate::scrub_dirty::ANY != 0 {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "dirty_mask",
            value: u64::from(scrub.dirty_mask),
            max: u64::from(crate::scrub_dirty::ANY),
        });
    }
    Ok(())
}

/// Shared error for payload gate → prost decode → post-decode checks.
#[derive(Debug)]
pub enum CheckedDecodeError {
    Limit(DecodeLimitError),
    Decode(prost::DecodeError),
    /// Hand-written zero-copy view decode rejected the bytes (x0149).
    Malformed(&'static str),
}

impl std::fmt::Display for CheckedDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Limit(e) => write!(f, "{e}"),
            Self::Decode(e) => write!(f, "decode: {e}"),
            Self::Malformed(why) => write!(f, "malformed: {why}"),
        }
    }
}

impl std::error::Error for CheckedDecodeError {}

/// Alias kept for call sites / tests (x003b).
pub type FrameDecodeLimitError = CheckedDecodeError;
/// Alias kept for call sites / tests (x003b).
pub type InputDecodeLimitError = CheckedDecodeError;
/// Manifest checked-decode error (x004c).
pub type ManifestDecodeLimitError = CheckedDecodeError;
/// Presence checked-decode error (x004c).
pub type PresenceDecodeLimitError = CheckedDecodeError;

/// Payload byte gate → decode → post-decode count check (wiring / regression / fuzz).
pub fn decode_frame_checked(payload: &[u8]) -> Result<RenderFrame, CheckedDecodeError> {
    check_payload_bytes(WireClass::Frame, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let frame = RenderFrame::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_frame(&frame).map_err(CheckedDecodeError::Limit)?;
    Ok(frame)
}

/// Decode + post-check Input after payload byte gate.
pub fn decode_input_checked(payload: &[u8]) -> Result<InputEvent, CheckedDecodeError> {
    check_payload_bytes(WireClass::Input, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let event = InputEvent::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_input(&event).map_err(CheckedDecodeError::Limit)?;
    Ok(event)
}

/// Decode + post-check Manifest after payload byte gate (x004c).
pub fn decode_manifest_checked(payload: &[u8]) -> Result<SceneManifest, CheckedDecodeError> {
    check_payload_bytes(WireClass::Manifest, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let manifest = SceneManifest::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_manifest(&manifest).map_err(CheckedDecodeError::Limit)?;
    Ok(manifest)
}

/// Decode + post-check Presence after payload byte gate (x004c).
pub fn decode_presence_checked(payload: &[u8]) -> Result<PresenceState, CheckedDecodeError> {
    check_payload_bytes(WireClass::Presence, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let state = PresenceState::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_presence(&state).map_err(CheckedDecodeError::Limit)?;
    Ok(state)
}

/// Decode + post-check SimState after payload byte gate (x00b0).
pub fn decode_sim_state_checked(payload: &[u8]) -> Result<SimState, CheckedDecodeError> {
    check_payload_bytes(WireClass::SimState, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let state = SimState::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_sim_state(&state).map_err(CheckedDecodeError::Limit)?;
    Ok(state)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PresenceAssignment, SceneEntry, USER_ROOT_ENTITY_FIRST};

    #[test]
    fn payload_byte_gate() {
        assert!(check_payload_bytes(WireClass::Frame, MAX_FRAME_BYTES).is_ok());
        assert!(matches!(
            check_payload_bytes(WireClass::Frame, MAX_FRAME_BYTES + 1),
            Err(DecodeLimitError::PayloadTooLarge { .. })
        ));
        assert!(matches!(
            check_payload_bytes(WireClass::Manifest, MAX_MANIFEST_BYTES + 1),
            Err(DecodeLimitError::PayloadTooLarge { .. })
        ));
        assert!(matches!(
            check_payload_bytes(WireClass::Input, MAX_INPUT_BYTES + 1),
            Err(DecodeLimitError::PayloadTooLarge { .. })
        ));
        assert!(matches!(
            check_payload_bytes(WireClass::Presence, MAX_PRESENCE_BYTES + 1),
            Err(DecodeLimitError::PayloadTooLarge { .. })
        ));
        assert!(check_payload_bytes(WireClass::SimState, MAX_SIM_STATE_BYTES).is_ok());
        assert!(matches!(
            check_payload_bytes(WireClass::SimState, MAX_SIM_STATE_BYTES + 1),
            Err(DecodeLimitError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn decode_frame_checked_rejects_oversize_before_decode() {
        let junk = vec![0u8; MAX_FRAME_BYTES + 1];
        assert!(matches!(
            decode_frame_checked(&junk),
            Err(CheckedDecodeError::Limit(
                DecodeLimitError::PayloadTooLarge { .. }
            ))
        ));
    }

    #[test]
    fn decode_input_checked_rejects_oversize_session_pub() {
        let event = InputEvent {
            session_pub: vec![0u8; MAX_SESSION_PUB_BYTES + 1],
            ..Default::default()
        };
        let bytes = event.encode_to_vec();
        assert!(
            bytes.len() <= MAX_INPUT_BYTES,
            "test fixture must fit pre-decode byte gate"
        );
        assert!(matches!(
            decode_input_checked(&bytes),
            Err(CheckedDecodeError::Limit(DecodeLimitError::BytesTooLong {
                field: "session_pub",
                ..
            }))
        ));
    }

    #[test]
    fn decode_manifest_presence_checked_empty_ok() {
        assert!(decode_manifest_checked(&SceneManifest::default().encode_to_vec()).is_ok());
        assert!(decode_presence_checked(&PresenceState::default().encode_to_vec()).is_ok());
    }

    #[test]
    fn decode_manifest_checked_rejects_oversize_before_decode() {
        let junk = vec![0u8; MAX_MANIFEST_BYTES + 1];
        assert!(matches!(
            decode_manifest_checked(&junk),
            Err(CheckedDecodeError::Limit(
                DecodeLimitError::PayloadTooLarge { .. }
            ))
        ));
    }

    #[test]
    fn manifest_rejects_too_many_entries() {
        let manifest = SceneManifest {
            entries: (0..=MAX_MANIFEST_ENTRIES)
                .map(|i| SceneEntry {
                    entity_id: i as u32,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(matches!(
            check_manifest(&manifest),
            Err(DecodeLimitError::TooManyEntries {
                field: "entries",
                ..
            })
        ));
    }

    #[test]
    fn manifest_rejects_long_blake3() {
        let manifest = SceneManifest {
            entries: vec![SceneEntry {
                blake3: "a".repeat(MAX_BLAKE3_HEX_BYTES + 1),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(matches!(
            check_manifest(&manifest),
            Err(DecodeLimitError::StringTooLong {
                field: "entry.blake3",
                ..
            })
        ));
    }

    #[test]
    fn frame_rejects_too_many_upserts() {
        let frame = RenderFrame {
            upserts: (0..=MAX_FRAME_UPSERTS)
                .map(|i| crate::Entity {
                    id: i as u32,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(matches!(
            check_frame(&frame),
            Err(DecodeLimitError::TooManyEntries {
                field: "upserts",
                ..
            })
        ));
    }

    #[test]
    fn frame_rejects_too_many_removes() {
        let frame = RenderFrame {
            removes: (0..=MAX_FRAME_REMOVES as u32).collect(),
            ..Default::default()
        };
        assert!(matches!(
            check_frame(&frame),
            Err(DecodeLimitError::TooManyEntries {
                field: "removes",
                ..
            })
        ));
    }

    #[test]
    fn presence_rejects_too_many_assignments() {
        let state = PresenceState {
            assignments: (0..=MAX_PRESENCE_ASSIGNMENTS)
                .map(|i| PresenceAssignment {
                    sub: format!("user-{i}"),
                    entity_id: USER_ROOT_ENTITY_FIRST + i as u32,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(matches!(
            check_presence(&state),
            Err(DecodeLimitError::TooManyEntries {
                field: "assignments",
                ..
            })
        ));
    }

    #[test]
    fn input_rejects_long_room_token() {
        let event = InputEvent {
            room_token: "x".repeat(MAX_JWT_STRING_BYTES + 1),
            ..Default::default()
        };
        assert!(matches!(
            check_input(&event),
            Err(DecodeLimitError::StringTooLong {
                field: "room_token",
                ..
            })
        ));
    }

    #[test]
    fn input_rejects_long_intent_sig() {
        let event = InputEvent {
            intent_sig: vec![0u8; MAX_INTENT_SIG_BYTES + 1],
            ..Default::default()
        };
        assert!(matches!(
            check_input(&event),
            Err(DecodeLimitError::BytesTooLong {
                field: "intent_sig",
                ..
            })
        ));
    }

    #[test]
    fn empty_messages_ok() {
        assert!(check_manifest(&SceneManifest::default()).is_ok());
        assert!(check_frame(&RenderFrame::default()).is_ok());
        assert!(check_presence(&PresenceState::default()).is_ok());
        assert!(check_input(&InputEvent::default()).is_ok());
    }

    #[test]
    fn frame_rejects_too_many_acked_intent_seq() {
        let frame = RenderFrame {
            acked_intent_seq: vec![0; USER_ROOT_SLOTS_MAX + 1],
            ..Default::default()
        };
        assert!(matches!(
            check_frame(&frame),
            Err(DecodeLimitError::TooManyEntries {
                field: "acked_intent_seq",
                ..
            })
        ));
    }

    #[test]
    fn frame_rejects_holder_out_of_range() {
        let frame = RenderFrame {
            upserts: vec![crate::Entity {
                holder: USER_ROOT_SLOTS_MAX as u32 + 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(matches!(
            check_frame(&frame),
            Err(DecodeLimitError::ValueOutOfRange {
                field: "entity.holder",
                ..
            })
        ));
        let ok = RenderFrame {
            upserts: vec![crate::Entity {
                holder: USER_ROOT_SLOTS_MAX as u32,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(check_frame(&ok).is_ok());
    }

    #[test]
    fn scene_snapshot_enforces_op_chain_hash_and_prop_ceilings() {
        let bad_hash = RenderFrame {
            scene_snapshot: Some(crate::SceneSnapshot {
                op_chain_hash: vec![1u8; 16],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            check_frame(&bad_hash),
            Err(DecodeLimitError::BytesTooShort {
                field: "scene_snapshot.op_chain_hash",
                ..
            })
        ));

        let too_many_props = RenderFrame {
            scene_snapshot: Some(crate::SceneSnapshot {
                nodes: vec![crate::SceneSnapshotNode {
                    entity_id: 1,
                    parent_entity_id: 0,
                    props: (0..=MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM)
                        .map(|i| crate::SceneSnapshotProp {
                            prop_key: i as u32,
                            value: Some(crate::scene_snapshot_prop::Value::U32Val(1)),
                        })
                        .collect(),
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            check_frame(&too_many_props),
            Err(DecodeLimitError::TooManyEntries {
                field: "scene_snapshot.item.props",
                ..
            })
        ));

        let oversize_bytes = SimState {
            scene_snapshot: Some(crate::SceneSnapshot {
                nodes: vec![crate::SceneSnapshotNode {
                    entity_id: 1,
                    parent_entity_id: 0,
                    props: vec![crate::SceneSnapshotProp {
                        prop_key: 1,
                        value: Some(crate::scene_snapshot_prop::Value::BytesVal(vec![
                            0u8;
                            MAX_SCENE_SNAPSHOT_PROP_BYTES
                                + 1
                        ])),
                    }],
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            check_sim_state(&oversize_bytes),
            Err(DecodeLimitError::BytesTooLong {
                field: "scene_snapshot.prop.bytes_val",
                ..
            })
        ));
    }
}
