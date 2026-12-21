//! Generated FlatBuffers bindings for `alchemy-protocol`.
//!
//! # Guarantees
//! - Isolates `flatc --rust` generated `unsafe impl flatbuffers::Follow` / `Push` traits so
//!   `alchemy-protocol` keeps `#![forbid(unsafe_code)]` at its crate root.
//! - Re-exports only verified accessors (`root_as_frame_delta_with_opts`,
//!   `frame_delta_buffer_has_identifier`, `finish_frame_delta_buffer`) and fixed-layout structs;
//!   `*_unchecked` entrypoints are intentionally **not** re-exported.
//! - Generated files under `src/generated/` are byte-for-byte identical to `flatc` output for
//!   `protocol/fbs/frame_delta.fbs` (verified by CI).
//!
//! # Non-guarantees
//! - Domain separation, Ed25519 signature verification, `decode_limits` ceilings, and finite /
//!   non-zero quaternion validation (all enforced by `alchemy_protocol::frame_delta`).

#[rustfmt::skip]
#[allow(
    clippy::all,
    clippy::pedantic,
    unused_imports,
    dead_code,
    non_snake_case,
    unreachable_pub,
    mismatched_lifetime_syntaxes
)]
mod generated;

pub use generated::alchemy::frame::{
    finish_frame_delta_buffer, frame_delta_buffer_has_identifier, root_as_frame_delta_with_opts,
    EntityPose, FrameDelta, FrameDeltaArgs, Quatd, Rgba32, Vec3d, VisualOverride,
    FRAME_DELTA_IDENTIFIER,
};
