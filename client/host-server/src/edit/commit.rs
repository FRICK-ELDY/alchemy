//! Edit proposal classification (`OpKind`, `BatchSubOp`, `classify_ops`) and `EditCommit`
//! construction / AEAD-signed Zenoh publication.
//!
//! Guarantees: rejects invalid op counts, duplicate POS axes, and unsupported op combinations
//! before mutating ledger state; signs every published `EditCommit` with the host signing key.
//! Non-guarantees: session auth, ACL, SoftLease checks, or physics barrier confirmation.

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_edit_commit, SigningKey};
use alchemy_protocol::{
    edit_reject, is_pos_field_id, EditAttachComponent, EditCommit, EditCreateNode,
    EditDetachComponent, EditDuplicate, EditProposal, EditReparent, EditRestoreFromTrash,
    EditSetComponentEnabled, EditSetField, EditSpawn, EditSpawnPrefab, Message, MAX_EDIT_BATCH_OPS,
};
use zenoh::Wait;

use super::ops::spawn_payload_ok;
use crate::inventory_despawn::ReadyDespawn;
use crate::inventory_spawn::ReadySpawn;
use crate::live_edit::{LiveEditLedger, ReadyLiveEdit};
use crate::room_aead::{self, SharedRoomAead};

pub(super) enum ReadyEdit {
    /// Tip+Commit deferred until inbox `send` succeeds (avoids tip advance without Commit).
    Spawn {
        ready: ReadySpawn,
        proposal: EditProposal,
    },
    Despawn {
        ready: ReadyDespawn,
        proposal: EditProposal,
    },
    Live(ReadyLiveEdit),
}

pub(super) enum BatchSubOp {
    SetField(EditSetField),
    Reparent(EditReparent),
    AttachComponent(EditAttachComponent),
    DetachComponent(EditDetachComponent),
    SetComponentEnabled(EditSetComponentEnabled),
    Despawn(u32),
    CreateNode(EditCreateNode),
}

pub(super) enum OpKind {
    Spawn(EditSpawn),
    Despawn(u32),
    Reparent(EditReparent),
    SetField(EditSetField),
    /// Same-entity unique POS_* axes (x00f4); len 1..=3.
    SetFieldsPos(Vec<EditSetField>),
    Save,
    AttachComponent(EditAttachComponent),
    DetachComponent(EditDetachComponent),
    SetComponentEnabled(EditSetComponentEnabled),
    Duplicate(EditDuplicate),
    CreateNode(EditCreateNode),
    RestoreFromTrash(EditRestoreFromTrash),
    SpawnPrefab(EditSpawnPrefab),
    /// Atomic multi-op transaction (2..=MAX_EDIT_BATCH_OPS; S13).
    Batch(Vec<BatchSubOp>),
}

/// Classify proposal ops: single structural op, POS_* batch (x00f4), or atomic multi-op batch (S13).
pub(super) fn classify_ops(proposal: &EditProposal) -> Result<OpKind, u32> {
    let n = proposal.ops.len();
    if n == 0 || n > MAX_EDIT_BATCH_OPS {
        return Err(edit_reject::OPS_COUNT);
    }

    if n <= 3 {
        let mut pos_batch: Vec<EditSetField> = Vec::with_capacity(n);
        let mut all_pos = true;
        for edit_op in &proposal.ops {
            match edit_op.op.as_ref() {
                Some(Op::SetField(f)) if f.component_id == 0 && is_pos_field_id(f.field_id) => {
                    pos_batch.push(f.clone());
                }
                _ => {
                    all_pos = false;
                    break;
                }
            }
        }
        if all_pos && !pos_batch.is_empty() {
            let first_eid = pos_batch[0].entity_id;
            let same_entity = pos_batch.iter().all(|f| f.entity_id == first_eid);
            if same_entity {
                return validate_pos_batch(pos_batch);
            }
        }
    }

    if n == 1 {
        return match proposal.ops[0].op.as_ref() {
            Some(Op::Spawn(s)) => {
                if !spawn_payload_ok(s) {
                    return Err(edit_reject::PAYLOAD);
                }
                Ok(OpKind::Spawn(s.clone()))
            }
            Some(Op::Despawn(d)) => Ok(OpKind::Despawn(d.entity_id)),
            Some(Op::Reparent(r)) => Ok(OpKind::Reparent(*r)),
            Some(Op::SetField(f)) => Ok(OpKind::SetField(f.clone())),
            Some(Op::Save(_)) => Ok(OpKind::Save),
            Some(Op::AttachComponent(a)) => Ok(OpKind::AttachComponent(*a)),
            Some(Op::DetachComponent(d)) => Ok(OpKind::DetachComponent(*d)),
            Some(Op::SetComponentEnabled(e)) => Ok(OpKind::SetComponentEnabled(*e)),
            Some(Op::Duplicate(d)) => Ok(OpKind::Duplicate(d.clone())),
            Some(Op::CreateNode(c)) => Ok(OpKind::CreateNode(c.clone())),
            Some(Op::RestoreFromTrash(r)) => Ok(OpKind::RestoreFromTrash(*r)),
            Some(Op::SpawnPrefab(p)) => Ok(OpKind::SpawnPrefab(p.clone())),
            None => Err(edit_reject::OP_UNSUPPORTED),
        };
    }

    let mut batch = Vec::with_capacity(n);
    let mut seen_fields: std::collections::HashSet<(u32, u64, u32)> =
        std::collections::HashSet::with_capacity(n);
    for edit_op in &proposal.ops {
        match edit_op.op.as_ref() {
            Some(Op::SetField(f)) => {
                if !seen_fields.insert((f.entity_id, f.component_id, f.field_id)) {
                    return Err(edit_reject::OPS_COUNT);
                }
                batch.push(BatchSubOp::SetField(f.clone()));
            }
            Some(Op::Reparent(r)) => batch.push(BatchSubOp::Reparent(*r)),
            Some(Op::AttachComponent(a)) => batch.push(BatchSubOp::AttachComponent(*a)),
            Some(Op::DetachComponent(d)) => batch.push(BatchSubOp::DetachComponent(*d)),
            Some(Op::SetComponentEnabled(e)) => batch.push(BatchSubOp::SetComponentEnabled(*e)),
            Some(Op::Despawn(d)) => batch.push(BatchSubOp::Despawn(d.entity_id)),
            Some(Op::CreateNode(c)) => batch.push(BatchSubOp::CreateNode(c.clone())),
            Some(Op::Spawn(_))
            | Some(Op::Save(_))
            | Some(Op::Duplicate(_))
            | Some(Op::RestoreFromTrash(_))
            | Some(Op::SpawnPrefab(_)) => return Err(edit_reject::OPS_COUNT),
            None => return Err(edit_reject::OP_UNSUPPORTED),
        }
    }
    Ok(OpKind::Batch(batch))
}

fn validate_pos_batch(fields: Vec<EditSetField>) -> Result<OpKind, u32> {
    let entity_id = fields[0].entity_id;
    let mut seen_axis = [false; 3];
    for f in &fields {
        if f.entity_id != entity_id {
            return Err(edit_reject::OPS_COUNT);
        }
        let Some(axis) = alchemy_protocol::pos_field_axis(f.field_id) else {
            return Err(edit_reject::OP_UNSUPPORTED);
        };
        if seen_axis[axis] {
            return Err(edit_reject::OPS_COUNT);
        }
        seen_axis[axis] = true;
    }
    Ok(OpKind::SetFieldsPos(fields))
}

pub(super) fn reject_commit(proposal: &EditProposal, reason: u32, scene_rev: u64) -> EditCommit {
    EditCommit {
        scene_rev,
        op_id: proposal.op_id,
        author_session_pub: proposal.session_pub.clone(),
        accepted: false,
        reject_reason: reason,
        ops: proposal.ops.clone(),
        host_sig: vec![],
        lease_holder_actor_id: 0,
        op_chain_hash: vec![],
        host_epoch: 0,
    }
}

/// SoftLease conflict Commit with an explicit conflicting holder (S14 subtree conflicts).
pub(super) fn reject_soft_lease_with_holder(
    proposal: &EditProposal,
    scene_rev: u64,
    holder_actor_id: u64,
) -> EditCommit {
    let mut commit = reject_commit(proposal, edit_reject::SOFT_LEASE, scene_rev);
    commit.lease_holder_actor_id = holder_actor_id;
    commit
}

/// SoftLease conflict Commit with current holder (x00f3 / S14 ancestor-aware).
pub(super) fn reject_soft_lease(
    proposal: &EditProposal,
    scene_rev: u64,
    led: &LiveEditLedger,
    entity_id: u32,
) -> EditCommit {
    let holder = led
        .soft_lease_of(entity_id)
        .map(|l| l.holder_actor_id)
        .unwrap_or(0);
    reject_soft_lease_with_holder(proposal, scene_rev, holder)
}

pub(super) fn accept_commit(proposal: &EditProposal, scene_rev: u64) -> EditCommit {
    EditCommit {
        scene_rev,
        op_id: proposal.op_id,
        author_session_pub: proposal.session_pub.clone(),
        accepted: true,
        reject_reason: edit_reject::NONE,
        ops: proposal.ops.clone(),
        host_sig: vec![],
        lease_holder_actor_id: 0,
        op_chain_hash: vec![],
        host_epoch: 0,
    }
}

pub(super) fn publish_commit(
    session: &zenoh::Session,
    key: &str,
    room_aead: &SharedRoomAead,
    room_id: &str,
    host_key: &SigningKey,
    mut commit: EditCommit,
) {
    if commit.host_sig.is_empty() {
        sign_edit_commit(host_key, &mut commit);
    }
    let plain = commit.encode_to_vec();
    match room_aead::seal_shared(room_aead, room_id, AeadKind::EditCommit, &plain) {
        Ok(env) => {
            if let Err(e) = session.put(key, env).wait() {
                log::warn!("edit commit put failed after Ready enqueue: {e}");
            }
        }
        Err(e) => log::warn!("edit commit seal failed after Ready enqueue: {e}"),
    }
}
