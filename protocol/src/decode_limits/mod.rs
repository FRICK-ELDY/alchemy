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

mod audio;
mod ceilings;
mod scene;

#[cfg(test)]
mod tests;

pub use audio::{
    check_audio_checkpoint, check_audio_frame, check_audio_frame_fields, check_voice_report_clip,
    decode_audio_checkpoint_checked, decode_audio_frame_checked, decode_audio_frame_view_checked,
    decode_voice_report_clip_checked,
};
pub use ceilings::{
    check_payload_bytes, max_payload_bytes, CheckedDecodeError, DecodeLimitError,
    FrameDecodeLimitError, InputDecodeLimitError, ManifestDecodeLimitError,
    PresenceDecodeLimitError, WireClass, AUDIO_DIGEST_BYTES, MAX_AUDIO_CHECKPOINT_BYTES,
    MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_FRAME_BYTES, MAX_AUDIO_PAYLOAD_BYTES,
    MAX_BLAKE3_HEX_BYTES, MAX_DUAL_AST_STATES, MAX_FORMULA_VALUE_TYPE, MAX_FRAME_BYTES,
    MAX_FRAME_REMOVES, MAX_FRAME_UPSERTS, MAX_INPUT_BYTES, MAX_INTENT_SIG_BYTES,
    MAX_JWT_STRING_BYTES, MAX_MANIFEST_BYTES, MAX_MANIFEST_ENTRIES, MAX_PENDING_DELAYS_PER_NODE,
    MAX_PRESENCE_ASSIGNMENTS, MAX_PRESENCE_BYTES, MAX_PRESENCE_SUB_BYTES, MAX_PROTOCOL_PIN_BYTES,
    MAX_SCENE_SNAPSHOT_BLAKE3_BYTES, MAX_SCENE_SNAPSHOT_COMPONENTS, MAX_SCENE_SNAPSHOT_NODES,
    MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES, MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM,
    MAX_SCENE_SNAPSHOT_PROP_BYTES, MAX_SCENE_SNAPSHOT_TOTAL_PROPS, MAX_SESSION_PUB_BYTES,
    MAX_SIM_STATE_BYTES, MAX_SIM_STATE_ENTITIES, MAX_VISUAL_OVERRIDES, MAX_VOICE_REPORT_BYTES,
    MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM, MAX_VOICE_REPORT_FRAMES_PER_STREAM,
    MAX_VOICE_REPORT_STREAMS,
};
pub use scene::{
    check_frame, check_grab_correct, check_input, check_inspector_pos_scrub, check_manifest,
    check_presence, check_sim_state, check_visual_overrides_state, decode_frame_checked,
    decode_grab_correct_checked, decode_input_checked, decode_manifest_checked,
    decode_presence_checked, decode_sim_state_checked, decode_visual_overrides_checked,
};
