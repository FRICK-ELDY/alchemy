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
//! - [`AudioCheckpoint`](crate::AudioCheckpoint) signs `alchemy/audio-ckpt/v1|` + the same stream context +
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

mod canonical;
mod checkpoint;
#[doc(hidden)]
pub mod test_vector;
mod view;

#[cfg(test)]
mod tests;

pub use canonical::{
    audio_checkpoint_signing_bytes, audio_frame_signing_bytes, parse_session_pub,
    sign_audio_checkpoint, sign_audio_frame, verify_audio_checkpoint, verify_audio_frame,
    verify_audio_frame_view_with, verify_audio_frame_with, AudioStreamCtx, AudioWireError,
    AUDIO_AEAD_OVERHEAD, AUDIO_CHECKPOINT_SIGN_DOMAIN, AUDIO_FRAME_OVERHEAD_REALISTIC_MAX,
    AUDIO_FRAME_OVERHEAD_WORST_MAX, AUDIO_FRAME_SIGN_DOMAIN,
};
pub use checkpoint::{
    audit_checkpoint, classify_seq_step, AudioSpanDigest, CheckpointAudit, SeqStep,
};
pub use view::{
    open_audio_envelope_into, parse_audio_frame_view, AudioEnvelopeKind, AudioFrameView,
};

pub(crate) use view::{read_len_delimited, read_varint, skip_field};
