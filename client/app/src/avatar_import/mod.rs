//! Desktop drag-and-drop avatar quarantine, `.gltf` self-contained GLB packing,
//! `assets-server` registration, and in-front `AvatarRoot` summon pipeline (s-1153).
//!
//! # Guarantees
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Quarantines dropped `.vrm` / `.glb` / `.gltf` files under [`crate::asset_decode_budget::AssetDecodeBudget`]
//!   fail-closed (extension, symlink rejection, size cap, magic bytes, `.gltf` safe relative URIs).
//! - Packs `.gltf` + safe relative `.bin`/image files into a single self-contained GLB before
//!   BLAKE3 hashing and `POST /api/v1/blobs` upload.
//! - Classifies decoded models deterministically via `s-1149` (`CpuSkinnedMesh`) and never
//!   summons `AvatarRoot` for non-avatar meshes.
//! - Enforces live room, auth, edit permission, `AssetsOperatorGate`, single-flight concurrency,
//!   and `(auth_work_epoch, room_generation, assets_gate_gen)` generation fencing.
//! - Never exposes Bearer JWTs or local filesystem full paths in logs, events, or UI messages.
//!
//! # Non-guarantees
//! - `.fbx` / `.blend` import (`s-1157`), trigger-based wear radial (`s-1154`), or automatic
//!   Drive persistence (`s-1155`).

#![forbid(unsafe_code)]

mod gltf_pack;
mod pipeline;
mod pose;
mod quarantine;
#[cfg(test)]
mod tests;
mod worker;

pub use pose::compute_avatar_summon_pose;
pub use worker::{AvatarImportController, AvatarImportEvent, DropStartArgs, DropStartOutcome};
