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
    InputEvent, InspectorPosScrub, PresenceState, RenderFrame, SceneManifest, SimState,
    ROOM_ID_MAX_BYTES, USER_ROOT_SLOTS_MAX,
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
}

impl WireClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Frame => "frame",
            Self::Presence => "presence",
            Self::Input => "input",
            Self::SimState => "sim_state",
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

/// Post-decode repeated-field ceilings.
/// Keep in sync with `World.SceneBudget.max_entries/0` (x00a2).
pub const MAX_MANIFEST_ENTRIES: usize = 4096;
/// DoS bound — see module docs (not a host steady-state publish quota).
pub const MAX_FRAME_UPSERTS: usize = 4096;
pub const MAX_FRAME_REMOVES: usize = 4096;
pub const MAX_PRESENCE_ASSIGNMENTS: usize = USER_ROOT_SLOTS_MAX;
/// Same DoS bound as Manifest entries / Frame upserts (x00b0).
pub const MAX_SIM_STATE_ENTITIES: usize = MAX_MANIFEST_ENTRIES;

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

/// Post-decode Frame upserts / removes / ack-seq ceilings / holder range.
pub fn check_frame(frame: &RenderFrame) -> Result<(), DecodeLimitError> {
    check_count("upserts", frame.upserts.len(), MAX_FRAME_UPSERTS)?;
    check_count("removes", frame.removes.len(), MAX_FRAME_REMOVES)?;
    check_count(
        "acked_intent_seq",
        frame.acked_intent_seq.len(),
        USER_ROOT_SLOTS_MAX,
    )?;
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

/// Post-decode SimState entity / string / holder ceilings (x00b0).
pub fn check_sim_state(state: &SimState) -> Result<(), DecodeLimitError> {
    check_str("protocol_pin", &state.protocol_pin, MAX_PROTOCOL_PIN_BYTES)?;
    check_str("room_id", &state.room_id, ROOM_ID_MAX_BYTES)?;
    check_count("entities", state.entities.len(), MAX_SIM_STATE_ENTITIES)?;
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
}

impl std::fmt::Display for CheckedDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Limit(e) => write!(f, "{e}"),
            Self::Decode(e) => write!(f, "decode: {e}"),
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
}
