//! Spatial VCS Tree / Commit codec — deterministic CBOR Alchemy profile (x00c8).
//!
//! # Guarantees
//! - Same logical Tree/Commit → same canonical bytes → same blake3 id.
//! - Strict decode rejects non-canonical heads, unknown keys, trailing bytes, and
//!   semantic violations (unsorted/duplicate `local_id`, bad TRS, etc.).
//! - TRS v1 = IEEE754 f32 LE 40 bytes; NaN / Inf / -0.0 rejected on decode;
//!   encode normalizes -0.0 → +0.0.
//! - Alchemy CBOR profile: no negative ints (major 1), no float/tag/null; `created_at_ms`
//!   is a non-negative uint. Root commits require `generation == 1`.
//! - Hostile length args are bounded by remaining input bytes (no OOM on `with_capacity`).
//!
//! # Non-guarantees
//! - assets-server Port pool wiring; DB content-addressed migration; push/fork/PR.
//! - Parent→child generation consistency beyond root (`generation == 1`); → x00c9.
//! - World/Scene trees; f64 TRS; protobuf / JSON Prefab.Payload compatibility.

mod cbor;
mod codec;
mod model;

#[cfg(test)]
mod tests;

pub use codec::{encode_commit, encode_tree, strict_decode, verify};
pub use model::{
    hash_from_hex, hash_to_hex, object_id, object_id_hex, Commit, DecodedObject, ObjectHash,
    ObjectKind, ObjectSummary, Tree, TreeChild, VcsObjectError, HASH_LEN, KIND_COMMIT, KIND_TREE,
    MAX_CHILDREN, MAX_MESSAGE_BYTES, MAX_OBJECT_BYTES, TRS_BYTES,
};
