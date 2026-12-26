//! CPU-side per-entity / per-submesh-slot material table (`MaterialTableCpu` · S18 / S24 /
//! s-1040 / s-1041 / s-1043 / s-1046 / s-1093 / s-1103).
//!
//! # Guarantees
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Slot 0 of both `pbs_slots` and `toon_slots` is always the sanitized default material.
//! - Keeps `MAX_MATERIAL_SLOTS = 256` (unique scene materials) independent from
//!   `MAX_MESH_MATERIAL_SLOTS = 16` (submesh slots per `MeshRenderer`).
//! - Unresolved submesh slots fall back safely to the renderer's primary resolved material,
//!   or to `EntityMaterialSlot::Pbs(0)` inside the rendering layer when no material resolved.
//! - Dual-AST `DualAstShaderEntry` / `DualAstMaterialInstance` CPU slots are stored in
//!   `alchemy_pool::SlotPool` (`alloc_reused` / `remove_recycle`); stale generation handles
//!   fail closed after recycle.
//!
//! # Non-guarantees
//! - GPU buffer allocation or upload (see [`super::gpu`]).
//! - Immutable `wgpu` handle caches (Toon bind groups, texture cache, Dual-AST PSO).

mod dual_ast_slots;
mod sync;
mod table;

pub use table::{EntityMaterialSlot, MaterialTableCpu, MAX_MATERIAL_SLOTS};
