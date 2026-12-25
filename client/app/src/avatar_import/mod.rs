//! Desktop drag-and-drop avatar quarantine, `.gltf` self-contained GLB packing,
//! native `.fbx` decoding, isolated local Blender CLI `.blend` bridging,
//! `assets-server` registration, and in-front `AvatarRoot` summon pipeline (s-1153 / s-1157).
//!
//! # Guarantees
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Quarantines dropped `.vrm` / `.glb` / `.gltf` / `.fbx` / `.blend` files under
//!   [`crate::asset_decode_budget::AssetDecodeBudget`] fail-closed (extension, symlink rejection,
//!   size cap, magic bytes, `.gltf` / `.fbx` safe relative URIs).
//! - Normalizes `.gltf`, `.fbx`, and `.blend` into a single self-contained GLB 2.0 binary before
//!   `s-1149` decoding, BLAKE3 hashing, and `POST /api/v1/blobs` upload.
//! - Classifies decoded models deterministically via `s-1149` (`CpuSkinnedMesh`) and never
//!   summons `AvatarRoot` for non-avatar meshes.
//! - Enforces live room, auth, edit permission, `AssetsOperatorGate`, single-flight concurrency,
//!   and `(auth_work_epoch, room_generation, assets_gate_gen)` generation fencing.
//! - Never exposes Bearer JWTs or local filesystem full paths in logs, events, or UI messages.
//!
//! # Non-guarantees
//! - Trigger-based wear radial (`s-1154`) or automatic Drive persistence (`s-1155`).

#![forbid(unsafe_code)]

mod blend_bridge;
mod fbx;
mod gltf_pack;
mod pipeline;
mod pose;
mod quarantine;
#[cfg(test)]
mod tests;
mod worker;

pub use pose::compute_avatar_summon_pose;
pub use worker::{AvatarImportController, AvatarImportEvent, DropStartArgs, DropStartOutcome};
