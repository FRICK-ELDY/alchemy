//! Collaborative Undo / Redo stack with selective 32-byte CAS preconditions & structural ops (S9 / S13).
//!
//! Guarantees:
//! - Normal Inspector edits record [`UndoRecord::Field`] with precomputed 32-byte Blake3 hashes
//!   (`before_hash`, `after_hash`).
//! - Grab-release POS commits record [`UndoRecord::PosAxes`] (1..=3 dirty `POS_{X,Y,Z}` `f64`
//!   axes) as one atomic step with 32-byte `hash_f64` CAS preconditions.
//! - S13 structural / transform extensions:
//!   - [`UndoRecord::Rot`] (`ROT_QUAT` 32-byte `hash_quat_f64` CAS)
//!   - [`UndoRecord::ScaleAxes`] (`SCALE_{X,Y,Z}` 32-byte `hash_f64` CAS)
//!   - [`UndoRecord::Reparent`] (`expected_parent_entity_id` CAS)
//!   - [`UndoRecord::AttachComponent`] / [`UndoRecord::DetachComponent`] (re-attach with full
//!     enabled + property snapshot via 1-`scene_rev` atomic Batch)
//!   - [`UndoRecord::Despawn`] (Undo = `EditRestoreFromTrash`, Redo = `EditDespawn`)
//!   - [`UndoRecord::Duplicate`] (Undo = atomic Batch `EditDespawn` of duplicated subtree,
//!     Redo = `EditDuplicate` with ID remap refresh on commit)
//!   - [`UndoRecord::CreateNode`] (Undo = `EditDespawn` → Trash, Redo = `EditRestoreFromTrash`)
//! - Bounded stack depth (`DEFAULT_MAX_DEPTH = 64`); no unbounded growth.
//!
//! Non-guarantees:
//! - Cross-session persistent Undo history.
//! - Restoring a Despawned node after Trash TTL GC has expired on the host (host safely rejects
//!   with `NOT_FOUND`).

#![forbid(unsafe_code)]

mod dispatch;
mod flight;
mod record;
mod record_ops;
#[cfg(test)]
mod tests;

pub use record::{
    allocate_undo_component_id, UndoDispatchPlan, UndoFieldChange, UndoFlightKind, UndoPosAxis,
    UndoRecord, UndoStack, UndoStepOp, UndoStepValue, UndoTransformPair, DEFAULT_MAX_DEPTH,
};
