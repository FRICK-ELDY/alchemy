//! Shared edit proposal signing, pending-overlay / undo-flight rollback, and client field encoding.
//!
//! Guarantees: rolls back `PendingEditOverlay` and `UndoStack` in-flight entries if Zenoh put
//! fails, and validates field values + expected hash length before encoding.
//! Non-guarantees: domain-specific Undo recording or multi-op chunking.

use alchemy_client_core::pending_edits::PendingEditOp;
use alchemy_protocol::hash_f64;
use alchemy_shared_sim::{lookup_field_spec, PropValue};
use anyhow::{anyhow, Result};

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

#[cfg(test)]
use super::pos_scrub::dirty_pos_commits;
#[cfg(test)]
use crate::spatial_lens::extract::InspectorScrub;
#[cfg(test)]
use crate::sync::intent_session::IntentSession;
#[cfg(test)]
use alchemy_protocol::EditProposal;

/// Hash helper for scrub begin (mirrors host Epoch check).
#[inline]
pub fn expected_hash_for_axis(value: f64) -> [u8; 32] {
    hash_f64(value)
}

/// Helper: sign a proposal via `shared.intent_session`, optionally push a [`PendingEditOp`]
/// before publishing to `…/edit`, and roll back the pending entry if the Zenoh put fails (S6).
pub(super) fn publish_signed_edit_with_pending<F>(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pending_op: Option<PendingEditOp>,
    build_proposal: F,
) -> Result<u64>
where
    F: FnOnce(
        &mut crate::sync::intent_session::IntentSession,
        &str,
        u64,
    ) -> alchemy_protocol::EditProposal,
{
    let pending_ops = pending_op.into_iter().collect();
    publish_signed_edit_inner(shared, zenoh, pending_ops, None, build_proposal)
}

pub(super) fn publish_signed_edit_inner<F>(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pending_ops: Vec<PendingEditOp>,
    undo_flight: Option<(
        alchemy_client_core::undo_stack::UndoFlightKind,
        alchemy_client_core::undo_stack::UndoRecord,
    )>,
    build_proposal: F,
) -> Result<u64>
where
    F: FnOnce(
        &mut crate::sync::intent_session::IntentSession,
        &str,
        u64,
    ) -> alchemy_protocol::EditProposal,
{
    let rollback_flight = |flight: Option<(
        alchemy_client_core::undo_stack::UndoFlightKind,
        alchemy_client_core::undo_stack::UndoRecord,
    )>| {
        if let Some((kind, rec)) = flight {
            let mut stack = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
            match kind {
                alchemy_client_core::undo_stack::UndoFlightKind::Undo => stack.push_undo(rec),
                alchemy_client_core::undo_stack::UndoFlightKind::Redo => stack.push_redo(rec),
            }
        }
    };
    let Some(wire_cap) = shared.wire_cap() else {
        rollback_flight(undo_flight);
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        rollback_flight(undo_flight);
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            rollback_flight(undo_flight);
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            rollback_flight(undo_flight);
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        build_proposal(intent, room_id.as_ref(), base_scene_rev)
    };
    let op_id = proposal.op_id;
    let has_pending = !pending_ops.is_empty();
    if has_pending {
        let mut pending = shared
            .pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for op in pending_ops {
            pending.push(op_id, op);
        }
    }
    let has_undo_flight = undo_flight.is_some();
    if let Some((kind, rec)) = undo_flight {
        shared
            .undo_stack
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_in_flight(op_id, kind, rec);
    }
    if let Err(err) = publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    ) {
        if has_pending {
            shared
                .pending_edits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(op_id);
        }
        if has_undo_flight {
            shared
                .undo_stack
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .rollback_in_flight(op_id);
        }
        return Err(err);
    }
    Ok(op_id)
}

pub(super) fn validate_and_encode_client_field(
    field_id: u32,
    value: &PropValue,
    expected_value_hash: &[u8],
) -> Result<Vec<u8>> {
    if !matches!(expected_value_hash.len(), 0 | 32) {
        return Err(anyhow!(
            "expected_value_hash must be 0 or 32 bytes (got {})",
            expected_value_hash.len()
        ));
    }
    let spec =
        lookup_field_spec(field_id).ok_or_else(|| anyhow!("unsupported field_id {field_id}"))?;
    if !(spec.validate)(value) {
        return Err(anyhow!("invalid value for field_id {field_id}"));
    }
    spec.encode(value)
        .ok_or_else(|| anyhow!("failed to encode field_id {field_id}"))
}

/// Sign + put an atomic multi-op `EditProposal` batch on `…/edit` (S13 / S14).
pub(super) fn publish_edit_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    ops: Vec<alchemy_protocol::EditOp>,
) -> Result<u64> {
    if ops.is_empty() || ops.len() > alchemy_protocol::MAX_EDIT_BATCH_OPS {
        return Err(anyhow!("invalid batch op count"));
    }
    publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_batch(room_id, base_rev, ops),
    )
}

/// Test-only: build proposal without Zenoh (hash / field wiring).
///
/// Mirrors [`super::pos_scrub::publish_inspector_pos_commit`]: empty dirty → `None` (no sign / no ops).
#[cfg(test)]
pub fn sign_inspector_pos_for_test(
    intent: &mut IntentSession,
    room_id: &str,
    scrub: &InspectorScrub,
) -> Option<EditProposal> {
    let axes = dirty_pos_commits(scrub);
    if axes.is_empty() {
        return None;
    }
    Some(intent.sign_edit_set_fields_pos(room_id, 0, scrub.entity_id, &axes))
}
