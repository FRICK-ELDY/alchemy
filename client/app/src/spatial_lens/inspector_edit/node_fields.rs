//! Node-level field and Reparent `…/edit` publishers (S6 / S13 / s-717).
//!
//! Guarantees: 32-byte CAS hashing for rotation/scale, `expected_parent` CAS + rollback for
//! Reparent, and fail-closed rejection of `POS_*` on `publish_set_node_field`.
//! Non-guarantees: POS axis scrub commits (see `pos_scrub`) or node Create/Despawn (`node_lifecycle`).

use alchemy_client_core::pending_edits::PendingEditOp;
use alchemy_shared_sim::PropValue;
use anyhow::{anyhow, Result};

use super::signing::{
    publish_signed_edit_inner, publish_signed_edit_with_pending, validate_and_encode_client_field,
};
use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

/// Sign + put `EditReparent` with `expected_parent` CAS and record Undo step (S13).
pub fn publish_reparent_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    child_entity_id: u32,
    new_parent_entity_id: u32,
) -> Result<u64> {
    publish_reparent_node_inner(shared, zenoh, child_entity_id, new_parent_entity_id, None)
}

/// Parent-create follow-up Reparent: register `pending_parent_reparent_ops` **before** put (s-717).
pub fn publish_reparent_node_for_parent_create(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    child_entity_id: u32,
    new_parent_entity_id: u32,
    already_retried: bool,
) -> Result<u64> {
    publish_reparent_node_inner(
        shared,
        zenoh,
        child_entity_id,
        new_parent_entity_id,
        Some(already_retried),
    )
}

fn publish_reparent_node_inner(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    child_entity_id: u32,
    new_parent_entity_id: u32,
    parent_create_track: Option<bool>,
) -> Result<u64> {
    if child_entity_id == 0 || child_entity_id == new_parent_entity_id {
        return Err(anyhow!("invalid reparent ids"));
    }
    let expected_parent = shared
        .scene_store
        .load()
        .parent(child_entity_id)
        .unwrap_or(0);
    if expected_parent == new_parent_entity_id {
        return Ok(0);
    }
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        // Named fields: positional swap used to send expected=new Empty → host STALE and
        // orphan Empty at the prior parent / root (s-717 parent-create).
        intent.sign_edit_reparent(
            room_id.as_ref(),
            base_scene_rev,
            crate::sync::intent_session::EditReparentSpec {
                child_entity_id,
                expected_parent_entity_id: expected_parent,
                new_parent_entity_id,
            },
        )
    };
    let op_id = proposal.op_id;
    if let Some(already_retried) = parent_create_track {
        shared
            .pending_parent_reparent_ops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                op_id,
                (new_parent_entity_id, child_entity_id, already_retried),
            );
    }
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_reparent(child_entity_id, expected_parent, new_parent_entity_id);
    }
    if let Err(err) = publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    ) {
        if parent_create_track.is_some() {
            let _ = shared
                .pending_parent_reparent_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&op_id);
        }
        if let Ok(mut stack) = shared.undo_stack.lock() {
            let _ = stack.discard_reparent_record(child_entity_id, new_parent_entity_id);
        }
        return Err(err);
    }
    Ok(op_id)
}

/// Sign + put `EditSetField(ROT_QUAT)` with 32-byte CAS and record Undo step (S13).
pub fn publish_set_node_rotation(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    before_quat: [f64; 4],
    after_quat: [f64; 4],
) -> Result<u64> {
    if entity_id == 0
        || !before_quat.iter().all(|v| v.is_finite())
        || !after_quat.iter().all(|v| v.is_finite())
    {
        return Err(anyhow!("invalid rotation commit arguments"));
    }
    let expected = alchemy_protocol::hash_quat_f64(before_quat).to_vec();
    let value = alchemy_protocol::encode_quat_f64(after_quat).to_vec();
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| {
            intent.sign_edit_set_field(
                room_id,
                base_rev,
                entity_id,
                alchemy_protocol::edit_field_id::ROT_QUAT,
                value,
                expected,
            )
        },
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_rot(entity_id, before_quat, after_quat);
    }
    Ok(op_id)
}

/// Sign + put `EditSetField(SCALE_{X,Y,Z})` with 32-byte CAS and record Undo step (S13).
pub fn publish_set_node_scale(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    entries: &[(u32, f64, f64)],
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    let mut fields = Vec::with_capacity(entries.len());
    for &(field_id, before, after) in entries {
        if !alchemy_protocol::is_scale_field_id(field_id)
            || !before.is_finite()
            || !after.is_finite()
            || before <= 0.0
            || after <= 0.0
            || before == after
        {
            continue;
        }
        fields.push(alchemy_protocol::EditSetField {
            entity_id,
            field_id,
            value: alchemy_protocol::encode_f64(after).to_vec(),
            expected_value_hash: alchemy_protocol::hash_f64(before).to_vec(),
            component_id: 0,
        });
    }
    if fields.is_empty() {
        return Ok(0);
    }
    // Pending overlay bridges draw/Inspector until EditCommit (Grab-release Scale · s-696).
    let pending_ops: Vec<PendingEditOp> = entries
        .iter()
        .filter(|&&(field_id, before, after)| {
            alchemy_protocol::is_scale_field_id(field_id)
                && before.is_finite()
                && after.is_finite()
                && before > 0.0
                && after > 0.0
                && before != after
        })
        .map(|&(field_id, _, after)| PendingEditOp::SetNodeField {
            entity_id,
            field_id,
            value: alchemy_shared_sim::PropValue::F32(after as f32),
        })
        .collect();
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        pending_ops,
        None,
        |intent, room_id, base_rev| intent.sign_edit_set_fields(room_id, base_rev, fields),
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_scale_axes(entity_id, entries);
    }
    Ok(op_id)
}

/// Sign + put node-level `EditSetField` (`component_id == 0`) on `…/edit` and record
/// [`PendingEditOp::SetNodeField`] (S6).
pub fn publish_set_node_field(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    field_id: u32,
    value: PropValue,
    expected_value_hash: Vec<u8>,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    if alchemy_protocol::is_pos_field_id(field_id) {
        return Err(anyhow!(
            "POS_* field_id {field_id} must use publish_pos_commit_axes"
        ));
    }
    let bytes = validate_and_encode_client_field(field_id, &value, &expected_value_hash)?;
    publish_signed_edit_with_pending(
        shared,
        zenoh,
        Some(PendingEditOp::SetNodeField {
            entity_id,
            field_id,
            value,
        }),
        |intent, room_id, base_rev| {
            intent.sign_edit_set_field(
                room_id,
                base_rev,
                entity_id,
                field_id,
                bytes,
                expected_value_hash,
            )
        },
    )
}
