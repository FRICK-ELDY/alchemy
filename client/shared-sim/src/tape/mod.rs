//! Epoch SoA tape (`Tape` / `EpochSheet`) — first-principles continuous memory.
//!
//! Guarantees: `row_id` never moves after alloc; `ReadinessMask` gates readiness;
//! hierarchical bitset skips empty 64-row blocks; `is_finite` rejects NaN/Inf writes;
//! `PendingPatch` applies field diffs without full-sheet copy;
//! [`EpochSheet::clone_columns_from`] reuses Vec capacity with [`EpochHotGrowCounter`] (x0106).
//! Non-guarantees: CRDT / Zenoh / Hydration wiring; Rapier interop.
//!
//! Safety: this module forbids `unsafe` (`#![forbid(unsafe_code)]`). Memory reinterpret
//! uses `bytemuck::Pod` / `Zeroable` only.

#![forbid(unsafe_code)]

mod columns;
mod patch;
mod sheet;

#[cfg(test)]
mod tests;

pub use columns::{
    vec_clone_from_tracked, ColliderShape, EpochHotGrowCounter, NodeHandle, ReadinessMask,
    TapeError, WorldTransformf64, XpbdConstraintRow,
};
pub use patch::PendingPatch;
pub use sheet::{ActiveRowIter, EpochSheet};
