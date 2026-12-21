//! Bidirectional Formula text DSL ⇄ `FormulaRoot` child-Slot AST Diff Apply planner (s-912).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero external dependencies beyond existing workspace crates).
//! - Deterministic child-Slot matching prioritizing unique valid `NODE_NAME` identifiers with
//!   ascending `ComponentId` tie-breaking for duplicate or unnamed slots, preserving existing
//!   `EntityId`/`ComponentId` and Unpacked 3D transforms.
//! - Two-path protocol-compatible planning without `protocol/` wire changes:
//!   1. Existing-node updates/deletes only -> single S13 `apply_batch` (`<= MAX_EDIT_BATCH_OPS`).
//!   2. Plans adding new nodes or creating a new `FormulaRoot` -> Phase A `EditSpawnPrefab`
//!      (atomic creation + internal reference remap) followed by optional Phase B S13 `apply_batch`
//!      resolved against host `entity_remap` / `component_remap`.
//! - Fail-closed rejection before emitting any Op on parse/type error, unknown `FormulaRoot`,
//!   or exceeding `MAX_EDIT_BATCH_OPS` / `MAX_PREFAB_SPAWN_*` limits.
//!
//! Non-guarantees:
//! - Single `scene_rev` atomicity across Phase A (`EditSpawnPrefab`) + Phase B (`apply_batch`)
//!   mixed edits (Phase A failure aborts cleanly with zero changes; Phase B failure is diagnosed
//!   for Undo / re-Apply recovery).
//! - Character-level text CRDT or 3D spatial node wire editing (see s-914).

#![forbid(unsafe_code)]

mod encode;
mod error;
mod matcher;
mod plan;
mod resolve;

pub use error::FormulaDiffError;
pub use matcher::{extract_formula_root_graph, format_formula_root_dsl};
pub use plan::{
    plan_formula_create_new_root, plan_formula_diff_for_existing_root, plan_formula_text_diff,
    FormulaDiffPlan,
};
