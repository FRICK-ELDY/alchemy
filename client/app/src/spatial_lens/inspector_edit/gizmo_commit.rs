//! 3D Gizmo & OpenXR two-hand volatile Transform scrub, CAS op building, chunking, and commit (S14).
//!
//! Guarantees: keeps all Transform ops for each entity atomic within a `MAX_EDIT_BATCH_OPS` chunk,
//! filters topmost selected ancestors, and records 1-step Undo batches on commit.
//! Non-guarantees: 3D Gizmo ray/mesh interaction (see `controller::gizmo`).

use alchemy_client_core::pending_edits::PendingEditOp;
use alchemy_protocol::hash_f64;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{scrub_key, Message};
use anyhow::{anyhow, Result};
use zenoh::Wait;

use super::signing::publish_edit_batch;
use crate::scene::SharedState;
use crate::spatial_lens::extract::pos_field_id_for_axis;

/// Sign + put volatile Transform (Pos / Rot / Scale) scrub preview on `…/scrub` (S14).
///
/// Used by 3D Gizmo drag (Desktop & OpenXR) and OpenXR two-hand manipulation.
pub fn publish_inspector_transform_volatile(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    xyz: [f64; 3],
    quat_xyzw: [f64; 4],
    scale: [f64; 3],
    dirty_mask: u32,
) -> Result<()> {
    if entity_id == 0 || dirty_mask == 0 {
        return Ok(());
    }
    if !xyz.iter().all(|v| v.is_finite())
        || !quat_xyzw.iter().all(|v| v.is_finite())
        || !scale.iter().all(|v| v.is_finite() && *v > 0.0)
    {
        return Ok(());
    }
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let msg = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        intent.sign_inspector_transform_scrub(
            room_id.as_ref(),
            entity_id,
            xyz,
            quat_xyzw,
            scale,
            dirty_mask,
        )
    };
    let plain = msg.encode_to_vec();
    let envelope = wire_aead::seal(
        room_key.as_ref(),
        room_id.as_ref(),
        room_key_epoch,
        AeadKind::InspectorScrub,
        &plain,
    )
    .map_err(|e| anyhow!("seal InspectorPosScrub: {e}"))?;
    let key = scrub_key(room_id.as_ref(), wire_cap.as_ref());
    zenoh
        .put(&key, envelope)
        .wait()
        .map_err(|e| anyhow!("scrub put: {e}"))?;
    Ok(())
}

/// Convert [`alchemy_client_core::gizmo::GizmoCommitEntry`] deltas into CAS-guarded `EditOp`s (S14).
pub fn build_gizmo_commit_ops(
    entries: &[alchemy_client_core::gizmo::GizmoCommitEntry],
) -> Vec<alchemy_protocol::EditOp> {
    use alchemy_protocol::{edit_field_id, edit_op::Op, EditOp, EditSetField};
    let mut ops = Vec::with_capacity(entries.len() * 3);
    for entry in entries {
        if entry.entity_id == 0 {
            continue;
        }
        if entry.pos_dirty {
            for axis in 0..3 {
                let before = entry.before.pos[axis];
                let after = entry.after.pos[axis];
                if !before.is_finite()
                    || !after.is_finite()
                    || (after - before).abs() <= alchemy_client_core::gizmo::GIZMO_POS_COMMIT_EPS
                {
                    continue;
                }
                if let Some(field_id) = pos_field_id_for_axis(axis) {
                    ops.push(EditOp {
                        op: Some(Op::SetField(EditSetField {
                            entity_id: entry.entity_id,
                            field_id,
                            value: alchemy_protocol::encode_f64(after).to_vec(),
                            expected_value_hash: hash_f64(before).to_vec(),
                            component_id: 0,
                        })),
                    });
                }
            }
        }
        if entry.rot_dirty {
            let bq = [
                entry.before.rot[0] as f64,
                entry.before.rot[1] as f64,
                entry.before.rot[2] as f64,
                entry.before.rot[3] as f64,
            ];
            let aq = [
                entry.after.rot[0] as f64,
                entry.after.rot[1] as f64,
                entry.after.rot[2] as f64,
                entry.after.rot[3] as f64,
            ];
            if bq.iter().all(|v| v.is_finite()) && aq.iter().all(|v| v.is_finite()) {
                ops.push(EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: entry.entity_id,
                        field_id: edit_field_id::ROT_QUAT,
                        value: alchemy_protocol::encode_quat_f64(aq).to_vec(),
                        expected_value_hash: alchemy_protocol::hash_quat_f64(bq).to_vec(),
                        component_id: 0,
                    })),
                });
            }
        }
        if entry.scale_dirty {
            let scale_fields = [
                edit_field_id::SCALE_X,
                edit_field_id::SCALE_Y,
                edit_field_id::SCALE_Z,
            ];
            for (axis, &field_id) in scale_fields.iter().enumerate() {
                let before = entry.before.scale[axis] as f64;
                let after = entry.after.scale[axis] as f64;
                if !before.is_finite()
                    || !after.is_finite()
                    || before <= 0.0
                    || after <= 0.0
                    || (after - before).abs()
                        <= alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS as f64
                {
                    continue;
                }
                ops.push(EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: entry.entity_id,
                        field_id,
                        value: alchemy_protocol::encode_f64(after).to_vec(),
                        expected_value_hash: hash_f64(before).to_vec(),
                        component_id: 0,
                    })),
                });
            }
        }
    }
    ops
}

/// Partition `(EditSetField, Option<PendingEditOp>)` items into batches of at most
/// `MAX_EDIT_BATCH_OPS` without splitting fields belonging to the same `entity_id` across
/// batches, keeping each chunk's pending overlays aligned with that chunk's Commit (S14).
pub(super) fn chunk_set_field_pairs_by_entity(
    entries: Vec<(alchemy_protocol::EditSetField, Option<PendingEditOp>)>,
) -> Vec<(Vec<alchemy_protocol::EditSetField>, Vec<PendingEditOp>)> {
    let max_ops = alchemy_protocol::MAX_EDIT_BATCH_OPS.max(1);
    let mut chunks: Vec<(Vec<alchemy_protocol::EditSetField>, Vec<PendingEditOp>)> = Vec::new();
    let mut cur_fields: Vec<alchemy_protocol::EditSetField> = Vec::new();
    let mut cur_pending: Vec<PendingEditOp> = Vec::new();
    let mut iter = entries.into_iter().peekable();
    while let Some(first) = iter.next() {
        let eid = first.0.entity_id;
        let mut group = vec![first];
        while let Some((next_f, _)) = iter.peek() {
            if next_f.entity_id != eid {
                break;
            }
            if let Some(next_item) = iter.next() {
                group.push(next_item);
            }
        }
        if group.len() > max_ops {
            if !cur_fields.is_empty() {
                chunks.push((
                    std::mem::take(&mut cur_fields),
                    std::mem::take(&mut cur_pending),
                ));
            }
            while !group.is_empty() {
                let take_n = group.len().min(max_ops);
                let mut sub_f = Vec::with_capacity(take_n);
                let mut sub_p = Vec::new();
                for (f, p) in group.drain(..take_n) {
                    sub_f.push(f);
                    if let Some(op) = p {
                        sub_p.push(op);
                    }
                }
                chunks.push((sub_f, sub_p));
            }
        } else {
            if !cur_fields.is_empty() && cur_fields.len() + group.len() > max_ops {
                chunks.push((
                    std::mem::take(&mut cur_fields),
                    std::mem::take(&mut cur_pending),
                ));
            }
            for (f, p) in group {
                cur_fields.push(f);
                if let Some(op) = p {
                    cur_pending.push(op);
                }
            }
        }
    }
    if !cur_fields.is_empty() {
        chunks.push((cur_fields, cur_pending));
    }
    chunks
}

/// Filter out selected descendants whose ancestor is already present in `entity_ids` (S14).
///
/// Prevents duplicate `NOT_FOUND` failures during batch Despawn and redundant subtree copies
/// during multi-Duplicate when both a parent and its child are selected simultaneously.
pub fn filter_topmost_selected(
    scene: &alchemy_shared_sim::SceneStore,
    entity_ids: &[u32],
) -> Vec<u32> {
    let mut unique: Vec<u32> = Vec::with_capacity(entity_ids.len());
    for &id in entity_ids {
        if id != 0 && !unique.contains(&id) {
            unique.push(id);
        }
    }
    unique
        .iter()
        .copied()
        .filter(|&id| {
            let mut cur = scene.parent(id).unwrap_or(0);
            let mut steps = 0usize;
            while cur != 0 && steps < alchemy_shared_sim::MAX_PARENT_HOPS + 1 {
                if unique.contains(&cur) {
                    return false;
                }
                cur = scene.parent(cur).unwrap_or(0);
                steps += 1;
            }
            true
        })
        .collect()
}

/// Partition Gizmo commit entries into batches of at most `MAX_EDIT_BATCH_OPS`
/// while keeping all Transform ops for each entity inside a single batch (S14).
pub fn chunk_gizmo_commit_ops(
    entries: &[alchemy_client_core::gizmo::GizmoCommitEntry],
) -> Vec<Vec<alchemy_protocol::EditOp>> {
    let max_ops = alchemy_protocol::MAX_EDIT_BATCH_OPS.max(1);
    let mut chunks: Vec<Vec<alchemy_protocol::EditOp>> = Vec::new();
    let mut current: Vec<alchemy_protocol::EditOp> = Vec::new();
    for entry in entries {
        let entity_ops = build_gizmo_commit_ops(std::slice::from_ref(entry));
        if entity_ops.is_empty() {
            continue;
        }
        if !current.is_empty() && current.len() + entity_ops.len() > max_ops {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend(entity_ops);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Sign + put Gizmo / VR two-hand transform commits on `…/edit` (atomic batches + 1-step Undo · S14).
pub fn publish_gizmo_commit(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entries: &[alchemy_client_core::gizmo::GizmoCommitEntry],
) -> Result<usize> {
    use alchemy_client_core::undo_stack::{UndoStepValue, UndoTransformPair};
    let chunks = chunk_gizmo_commit_ops(entries);
    if chunks.is_empty() {
        return Ok(0);
    }
    let total_ops: usize = chunks.iter().map(Vec::len).sum();
    for chunk in chunks {
        publish_edit_batch(shared, zenoh, chunk)?;
    }
    let mut undo_pairs = Vec::with_capacity(total_ops);
    for entry in entries {
        if entry.entity_id == 0 {
            continue;
        }
        if entry.pos_dirty {
            for axis in 0..3 {
                let b = entry.before.pos[axis];
                let a = entry.after.pos[axis];
                if !b.is_finite()
                    || !a.is_finite()
                    || (a - b).abs() <= alchemy_client_core::gizmo::GIZMO_POS_COMMIT_EPS
                {
                    continue;
                }
                if let Some(fid) = pos_field_id_for_axis(axis) {
                    undo_pairs.push(UndoTransformPair {
                        entity_id: entry.entity_id,
                        field_id: fid,
                        before: UndoStepValue::PosF64(b),
                        after: UndoStepValue::PosF64(a),
                        before_hash: hash_f64(b),
                        after_hash: hash_f64(a),
                    });
                }
            }
        }
        if entry.rot_dirty {
            let bq = [
                entry.before.rot[0] as f64,
                entry.before.rot[1] as f64,
                entry.before.rot[2] as f64,
                entry.before.rot[3] as f64,
            ];
            let aq = [
                entry.after.rot[0] as f64,
                entry.after.rot[1] as f64,
                entry.after.rot[2] as f64,
                entry.after.rot[3] as f64,
            ];
            if bq.iter().all(|v| v.is_finite()) && aq.iter().all(|v| v.is_finite()) {
                undo_pairs.push(UndoTransformPair {
                    entity_id: entry.entity_id,
                    field_id: alchemy_protocol::edit_field_id::ROT_QUAT,
                    before: UndoStepValue::RotQuatF64(bq),
                    after: UndoStepValue::RotQuatF64(aq),
                    before_hash: alchemy_protocol::hash_quat_f64(bq),
                    after_hash: alchemy_protocol::hash_quat_f64(aq),
                });
            }
        }
        if entry.scale_dirty {
            let scale_fields = [
                alchemy_protocol::edit_field_id::SCALE_X,
                alchemy_protocol::edit_field_id::SCALE_Y,
                alchemy_protocol::edit_field_id::SCALE_Z,
            ];
            for (axis, &fid) in scale_fields.iter().enumerate() {
                let b = entry.before.scale[axis] as f64;
                let a = entry.after.scale[axis] as f64;
                if !b.is_finite()
                    || !a.is_finite()
                    || b <= 0.0
                    || a <= 0.0
                    || (a - b).abs() <= alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS as f64
                {
                    continue;
                }
                undo_pairs.push(UndoTransformPair {
                    entity_id: entry.entity_id,
                    field_id: fid,
                    before: UndoStepValue::ScaleF64(b),
                    after: UndoStepValue::ScaleF64(a),
                    before_hash: hash_f64(b),
                    after_hash: hash_f64(a),
                });
            }
        }
    }
    if !undo_pairs.is_empty() {
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_transform_batch(undo_pairs);
        }
    }
    Ok(total_ops)
}
