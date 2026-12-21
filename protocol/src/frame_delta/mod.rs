//! 30Hz `FrameDelta` FlatBuffers wire contract and domain-separated outer signature envelope (s-897 / s-941).
//!
//! # Guarantees
//! - Wire plaintext envelope (inside Room-key AEAD):
//!   `[host_sig(64B) || domain_hdr(8B = "ALCHFD01") || fb_payload]`.
//! - Zero-copy Ed25519 sign/verify over `&plain[64..]` (`domain_hdr || fb_payload`) with no
//!   re-serialization or `clone`.
//! - Fail-closed receiver order: length bounds (`72..=MAX_FRAME_BYTES`) → `domain_hdr` exact
//!   match → Ed25519 strict signature verification (before Verifier) → `file_identifier "ALFD"`
//!   pre-check (O(1) for `>= 8B`) → FlatBuffers Verifier (`root_as_frame_delta_with_opts` with
//!   explicit `VerifierOptions`) → `decode_limits` counts, `holder` range, finite floats, and
//!   non-zero quaternion.
//! - `root_unchecked` is never called (and not re-exported by `alchemy-protocol-fb`).
//! - Crate root `protocol/src/lib.rs` remains `#![forbid(unsafe_code)]`.
//! - After warm-up, reused `FlatBufferBuilder` and byte buffers perform zero heap allocations.
//!
//! # Non-guarantees
//! - Does not replace Protobuf `RenderFrame` on `…/snapshot` (`AeadKind::Snapshot`).
//! - Does not cover `SceneSnapshot`, `SceneManifest`, `InputEvent`, or `AudioFrame`.
//! - Does not eliminate allocations inside Zenoh `ZBytes` or client `WorldView`.

mod decode;
mod encode;
mod envelope;
pub mod test_vector;

#[cfg(test)]
mod tests;

pub use alchemy_protocol_fb::{
    EntityPose, FrameDelta, Quatd, Rgba32, Vec3d, VisualOverride, FRAME_DELTA_IDENTIFIER,
};
pub use decode::{
    check_frame_delta, decode_frame_delta_payload_checked, entity_pose_is_finite,
    entity_pose_quat_nonzero, parse_host_pub, verify_and_decode_frame_delta,
    verify_and_decode_frame_delta_with_key, verify_envelope, verify_envelope_with_key,
    visual_override_is_finite,
};
pub use encode::{
    build_frame_delta_payload, encode_signed_frame_delta_into, entity_to_pose,
    sign_frame_delta_into, visual_override_from_proto, FrameDeltaInput,
};
pub use envelope::{
    frame_delta_verifier_options, FrameDeltaError, FRAME_DELTA_DOMAIN, FRAME_DELTA_DOMAIN_LEN,
    FRAME_DELTA_HEADER_LEN, FRAME_DELTA_SIG_LEN,
};
pub use flatbuffers::FlatBufferBuilder;
