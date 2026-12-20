//! Node lifecycle `…/edit` publishers: Create, Despawn, Duplicate, and multi-select batch ops.
//!
//! Guarantees: registers Commit hooks (`pending_light_attach_ops`, `pending_parent_create_ops`,
//! `pending_procedural_box_macro_ops`) before Zenoh put with rollback on error, and filters
//! topmost selected entities before multi-Despawn / multi-Duplicate.
//! Non-guarantees: node field / reparent mutations (see `node_fields`).

use anyhow::{anyhow, Result};

use super::gizmo_commit::filter_topmost_selected;
use super::procedural_box::ProceduralBoxMacroAwait;
use super::signing::publish_signed_edit_inner;
use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

/// Sign + put `EditDuplicate` on `…/edit` for a grabbed entity subtree (S11 / S13 Undo tracking).
pub fn publish_duplicate_entity(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    source_entity_id: u32,
    offset_xyz: [f64; 3],
) -> Result<u64> {
    if source_entity_id == 0 {
        return Err(anyhow!("source_entity_id must be non-zero"));
    }
    if !offset_xyz.iter().all(|v| v.is_finite()) {
        return Err(anyhow!("duplicate offset must be finite"));
    }
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| {
            intent.sign_edit_duplicate(room_id, base_rev, source_entity_id, offset_xyz)
        },
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.note_pending_duplicate(op_id, source_entity_id, offset_xyz);
    }
    Ok(op_id)
}

/// Sign + put `EditCreateNode` on `…/edit` and register pending Undo tracking (S13).
pub fn publish_create_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    publish_create_node_inner(shared, zenoh, op, None, false, None)
}

/// CreateNode for s-717 parent create: register `reparent_child` **before** Zenoh put so the
/// Commit hook cannot race ahead of `pending_parent_create_ops` insertion.
pub fn publish_create_node_then_reparent(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
    reparent_child: u32,
    attach_light: bool,
) -> Result<u64> {
    if reparent_child == 0 {
        return Err(anyhow!("reparent_child must be non-zero"));
    }
    publish_create_node_inner(shared, zenoh, op, Some(reparent_child), attach_light, None)
}

/// CreateNode with optional Light auto-attach pending (S13 `+L`).
pub fn publish_create_node_with_light(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    publish_create_node_inner(shared, zenoh, op, None, true, None)
}

pub(super) fn publish_create_node_inner(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
    reparent_child: Option<u32>,
    attach_light: bool,
    procedural_box_await: Option<ProceduralBoxMacroAwait>,
) -> Result<u64> {
    if attach_light && procedural_box_await.is_some() {
        return Err(anyhow!(
            "attach_light and procedural_box_await are mutually exclusive"
        ));
    }
    let spec_clone = op.clone();
    let proposal = {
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
            intent.sign_edit_create_node(room_id.as_ref(), base_scene_rev, op)
        };
        let op_id = proposal.op_id;
        // Register Commit hooks before put so localhost Zenoh cannot deliver Accept first.
        if attach_light {
            shared
                .pending_light_attach_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id);
        }
        if let Some(await_step) = procedural_box_await.clone() {
            shared
                .pending_procedural_box_macro_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id, await_step);
        }
        if let Some(child) = reparent_child {
            shared
                .pending_parent_create_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id, child);
        }
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.note_pending_create_node(op_id, spec_clone);
        }
        if let Err(err) = publish_edit_proposal(
            zenoh,
            room_id.as_ref(),
            wire_cap.as_ref(),
            room_key.as_ref(),
            room_key_epoch,
            &proposal,
        ) {
            if attach_light {
                let _ = shared
                    .pending_light_attach_ops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&op_id);
            }
            if procedural_box_await.is_some() {
                let _ = shared
                    .pending_procedural_box_macro_ops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&op_id);
            }
            if reparent_child.is_some() {
                let _ = shared
                    .pending_parent_create_ops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&op_id);
            }
            if let Ok(mut stack) = shared.undo_stack.lock() {
                let _ = stack.discard_pending_origin(op_id);
            }
            return Err(err);
        }
        proposal
    };
    Ok(proposal.op_id)
}

/// Sign + put `EditDespawn` (Trash move) and record Undo step (S13).
pub fn publish_despawn_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
) -> Result<u64> {
    publish_despawn_node_inner(shared, zenoh, entity_id, true)
}

/// Despawn without recording Undo (parent-create orphan cleanup · s-717).
pub fn publish_despawn_node_no_undo(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
) -> Result<u64> {
    publish_despawn_node_inner(shared, zenoh, entity_id, false)
}

fn publish_despawn_node_inner(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    record_undo: bool,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    let prev_parent = shared.scene_store.load().parent(entity_id).unwrap_or(0);
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_despawn(room_id, base_rev, entity_id),
    )?;
    if record_undo {
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_despawn(entity_id, prev_parent);
        }
    }
    Ok(op_id)
}

/// Sign + put `EditDespawn` for multiple selected entities (S14).
///
/// Uses per-entity `EditDespawn` so mixed selections containing world-server overlay entities
/// (which reject inside `EditBatch`) or a peer-leased sibling do not fail the entire group.
pub fn publish_despawn_nodes_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_ids: &[u32],
) -> Result<usize> {
    let scene = shared.scene_store.load();
    let topmost = filter_topmost_selected(&scene, entity_ids);
    if topmost.is_empty() {
        return Ok(0);
    }
    if topmost.len() == 1 {
        publish_despawn_node(shared, zenoh, topmost[0])?;
        return Ok(1);
    }
    let mut dispatched: Vec<(u32, u32)> = Vec::with_capacity(topmost.len());
    for id in topmost {
        let prev_parent = scene.parent(id).unwrap_or(0);
        publish_signed_edit_inner(
            shared,
            zenoh,
            Vec::new(),
            None,
            |intent, room_id, base_rev| intent.sign_edit_despawn(room_id, base_rev, id),
        )?;
        dispatched.push((id, prev_parent));
    }
    let count = dispatched.len();
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_multi_despawn(dispatched);
    }
    Ok(count)
}

/// Duplicate multiple selected entities in deterministic order (S14).
pub fn publish_duplicate_nodes_multi(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_ids: &[u32],
) -> Result<usize> {
    let scene = shared.scene_store.load();
    let topmost = filter_topmost_selected(&scene, entity_ids);
    let mut count = 0usize;
    for id in topmost {
        publish_duplicate_entity(shared, zenoh, id, [0.35, 0.0, 0.0])?;
        count += 1;
    }
    Ok(count)
}
