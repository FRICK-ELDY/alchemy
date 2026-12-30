use crate::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use crate::USER_ROOT_SLOTS_MAX;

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
/// [`super::decode_voice_report_clip_checked`] (≤ 64 x 3100 frames) decode memory stays in the tens of MiB.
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
/// Post-decode Frame visual overrides / dual AST states ceilings.
pub const MAX_VISUAL_OVERRIDES: usize = 4096;
pub const MAX_DUAL_AST_STATES: usize = 4096;
/// Maximum valid `DualAstNodeState.formula_value_type` discriminant (`0=Bool..=6=ComponentRef`; s-910).
pub const MAX_FORMULA_VALUE_TYPE: u32 = 6;
/// Maximum pending `Delay` countdown entries persisted per `FormulaNode` in `DualAstNodeState` (s-1057).
pub const MAX_PENDING_DELAYS_PER_NODE: usize = 8;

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
    /// Pose / quat field is NaN, Inf, or a degenerate quaternion (s-1205 grab_correct).
    NonFinite { field: &'static str },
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
            Self::NonFinite { field } => write!(f, "{field} is not finite"),
        }
    }
}

impl std::error::Error for DecodeLimitError {}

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

pub(super) fn check_str(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), DecodeLimitError> {
    let len = value.len();
    if len > max {
        Err(DecodeLimitError::StringTooLong { field, len, max })
    } else {
        Ok(())
    }
}

pub(super) fn check_bytes(
    field: &'static str,
    value: &[u8],
    max: usize,
) -> Result<(), DecodeLimitError> {
    let len = value.len();
    if len > max {
        Err(DecodeLimitError::BytesTooLong { field, len, max })
    } else {
        Ok(())
    }
}

/// Reject any length other than `exactly` (signatures / digests are fixed-width; empty is invalid).
pub(super) fn check_exact_bytes(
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

pub(super) fn check_count(
    field: &'static str,
    count: usize,
    max: usize,
) -> Result<(), DecodeLimitError> {
    if count > max {
        Err(DecodeLimitError::TooManyEntries { field, count, max })
    } else {
        Ok(())
    }
}
