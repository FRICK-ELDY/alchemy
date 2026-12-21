//! Formula DSL two-phase Apply publishers (`EditSpawnPrefab` Phase A + S13 `apply_batch` Phase B · s-912).
//!
//! Guarantees:
//! - Delegates signing and pending-edit/transport rollback to [`super::signing`].
//! - Never bypasses `MAX_EDIT_BATCH_OPS` or room AEAD/IntentSession gates.
//!
//! Non-guarantees:
//! - Phase A -> Phase B commit tracking (owned by [`crate::spatial_lens::formula_text::FormulaTextSurfaceState`]).

#![forbid(unsafe_code)]

use alchemy_protocol::{EditOp, EditSpawnPrefab};
use anyhow::Result;

use super::signing::{publish_edit_batch, publish_signed_edit_inner};
use crate::scene::SharedState;

/// Sign and publish Phase A (`EditSpawnPrefab`) for a Formula AST diff apply (s-912).
pub fn publish_formula_spawn_prefab(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    spawn_prefab: EditSpawnPrefab,
) -> Result<u64> {
    publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_spawn_prefab(room_id, base_rev, spawn_prefab),
    )
}

/// Sign and publish Phase B (or existing-only single S13 `apply_batch`) for a Formula AST diff apply (s-912).
pub fn publish_formula_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    ops: Vec<EditOp>,
) -> Result<u64> {
    publish_edit_batch(shared, zenoh, ops)
}
