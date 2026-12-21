//! Subtree duplicate, create-node, and restore-from-trash edit appliers.

use super::super::commit::{reject_commit, reject_soft_lease, ReadyEdit};
use crate::live_edit::{ReadyLiveEdit, SharedLiveEdit};
use crate::room_token::RoomScene;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_reject, is_valid_node_name, primitive_kind, scene_entry_is_user_root,
    DuplicateComponentMapping, DuplicateEntityMapping, EditCommit, EditCreateNode, EditDuplicate,
    EditOp, EditProposal, EditRestoreFromTrash,
};
use anyhow::{anyhow, Result};
use std::sync::{Arc, RwLock};

pub(in crate::edit) const MAX_DUPLICATE_OFFSET_M: f64 = 100.0;

#[cfg(test)]
pub(in crate::edit) fn apply_duplicate(
    proposal: &EditProposal,
    d: EditDuplicate,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_duplicate_with_author(proposal, d, shared_scene, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_duplicate_with_author(
    proposal: &EditProposal,
    d: EditDuplicate,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let offset = [d.offset_x, d.offset_y, d.offset_z];
    let payload_bad = d.source_entity_id == 0
        || scene_entry_is_user_root(d.source_entity_id)
        || alchemy_shared_sim::is_trash_entity_id(d.source_entity_id)
        || !offset
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_DUPLICATE_OFFSET_M)
        || d.new_root_entity_id != 0
        || !d.entity_remap.is_empty()
        || !d.component_remap.is_empty();

    let max_scene_entity_id = shared_scene
        .read()
        .map_err(|_| anyhow!("shared_scene poisoned"))?
        .entries
        .iter()
        .map(|e| e.entity_id)
        .filter(|&id| id < alchemy_protocol::USER_ROOT_ENTITY_FIRST)
        .max()
        .unwrap_or(0);

    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if payload_bad {
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    }
    if !led.contains_entity(d.source_entity_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    for subtree_eid in led.subtree_entity_ids(d.source_entity_id) {
        if led.soft_lease_allows(subtree_eid, actor_id).is_err() {
            return Ok((
                Some(reject_soft_lease(proposal, tip, &led, subtree_eid)),
                None,
            ));
        }
    }

    let Some(plan) = led.prepare_duplicate_subtree(d.source_entity_id, max_scene_entity_id) else {
        return Ok((Some(reject_commit(proposal, edit_reject::APPLY, tip)), None));
    };

    let mut commit_proposal = proposal.clone();
    commit_proposal.ops = vec![EditOp {
        op: Some(Op::Duplicate(EditDuplicate {
            source_entity_id: d.source_entity_id,
            offset_x: offset[0],
            offset_y: offset[1],
            offset_z: offset[2],
            new_root_entity_id: plan.remap.root_entity_id,
            entity_remap: plan
                .remap
                .entity_map
                .iter()
                .map(|&(old_entity_id, new_entity_id)| DuplicateEntityMapping {
                    old_entity_id,
                    new_entity_id,
                })
                .collect(),
            component_remap: plan
                .remap
                .component_map
                .iter()
                .map(
                    |&(old_component_id, new_component_id)| DuplicateComponentMapping {
                        old_component_id,
                        new_component_id,
                    },
                )
                .collect(),
        })),
    }];

    let logic_author_undo = super::super::acl::record_logic_author_for_remap(
        &mut led,
        0,
        &plan.remap.entity_map,
        author,
        true,
    );
    let _ = led.try_acquire_soft_lease(plan.remap.root_entity_id, actor_id);
    let ready = ReadyLiveEdit::Duplicate {
        proposal: commit_proposal,
        offset,
        plan,
        lease_holder_actor_id: actor_id,
        logic_author_undo,
    };
    Ok((None, Some(ReadyEdit::Live(ready))))
}

pub(in crate::edit) fn validate_create_node_payload(c: &EditCreateNode) -> Option<[f64; 10]> {
    if c.new_entity_id != 0
        || !primitive_kind::is_valid(c.primitive_kind)
        || !is_valid_node_name(&c.name)
        || (c.parent_entity_id != 0
            && (scene_entry_is_user_root(c.parent_entity_id)
                || alchemy_shared_sim::is_trash_entity_id(c.parent_entity_id)))
    {
        return None;
    }
    let he_ok = if c.primitive_kind == primitive_kind::EMPTY {
        c.half_extent == 0.0
    } else {
        c.half_extent.is_finite() && (0.05..=20.0).contains(&c.half_extent)
    };
    if !he_ok {
        return None;
    }
    let pose = [c.x, c.y, c.z, c.qx, c.qy, c.qz, c.qw, c.sx, c.sy, c.sz];
    if !pose.iter().all(|v| v.is_finite())
        || c.sx <= 0.0
        || c.sy <= 0.0
        || c.sz <= 0.0
        || c.sx > 1000.0
        || c.sy > 1000.0
        || c.sz > 1000.0
    {
        return None;
    }
    let q_len_sq = c.qx * c.qx + c.qy * c.qy + c.qz * c.qz + c.qw * c.qw;
    if !q_len_sq.is_finite() || q_len_sq < 1e-12 {
        return None;
    }
    let inv = q_len_sq.sqrt().recip();
    Some([
        c.x,
        c.y,
        c.z,
        c.qx * inv,
        c.qy * inv,
        c.qz * inv,
        c.qw * inv,
        c.sx,
        c.sy,
        c.sz,
    ])
}

pub(in crate::edit) fn max_scene_entity_id(shared_scene: &Arc<RwLock<RoomScene>>) -> Result<u32> {
    Ok(shared_scene
        .read()
        .map_err(|_| anyhow!("shared_scene poisoned"))?
        .entries
        .iter()
        .map(|e| e.entity_id)
        .filter(|&id| id < alchemy_protocol::USER_ROOT_ENTITY_FIRST)
        .max()
        .unwrap_or(0))
}

#[cfg(test)]
pub(in crate::edit) fn apply_create_node(
    proposal: &EditProposal,
    c: EditCreateNode,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_create_node_with_author(proposal, c, shared_scene, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_create_node_with_author(
    proposal: &EditProposal,
    c: EditCreateNode,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let max_eid = max_scene_entity_id(shared_scene)?;
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let Some(pose) = validate_create_node_payload(&c) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    };
    if c.parent_entity_id != 0 {
        if !led.contains_entity(c.parent_entity_id) {
            return Ok((
                Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
                None,
            ));
        }
        if led.soft_lease_allows(c.parent_entity_id, actor_id).is_err() {
            return Ok((
                Some(reject_soft_lease(proposal, tip, &led, c.parent_entity_id)),
                None,
            ));
        }
    }
    let Some(new_eid) = led.prepare_create_node(
        c.parent_entity_id,
        &c.name,
        c.flags,
        c.half_extent,
        c.primitive_kind,
        max_eid,
    ) else {
        return Ok((Some(reject_commit(proposal, edit_reject::APPLY, tip)), None));
    };
    let mut commit_proposal = proposal.clone();
    let mut committed = c.clone();
    committed.new_entity_id = new_eid;
    committed.qx = pose[3];
    committed.qy = pose[4];
    committed.qz = pose[5];
    committed.qw = pose[6];
    commit_proposal.ops = vec![EditOp {
        op: Some(Op::CreateNode(committed)),
    }];
    let logic_author_undo = super::super::acl::record_logic_author_for_create_node(
        &mut led,
        c.parent_entity_id,
        author,
        true,
    );
    let _ = led.try_acquire_soft_lease(new_eid, actor_id);
    Ok((
        None,
        Some(ReadyEdit::Live(ReadyLiveEdit::CreateNode {
            proposal: commit_proposal,
            entity_id: new_eid,
            parent_entity_id: c.parent_entity_id,
            pose,
            flags: c.flags,
            half_extent: c.half_extent,
            primitive_kind: c.primitive_kind,
            lease_holder_actor_id: actor_id,
            logic_author_undo,
        })),
    ))
}

#[cfg(test)]
pub(in crate::edit) fn apply_restore_from_trash(
    proposal: &EditProposal,
    r: EditRestoreFromTrash,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_restore_from_trash_with_author(proposal, r, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_restore_from_trash_with_author(
    proposal: &EditProposal,
    r: EditRestoreFromTrash,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if r.entity_id == 0
        || scene_entry_is_user_root(r.entity_id)
        || alchemy_shared_sim::is_trash_entity_id(r.entity_id)
        || (r.restore_parent_entity_id != 0
            && (scene_entry_is_user_root(r.restore_parent_entity_id)
                || alchemy_shared_sim::is_trash_entity_id(r.restore_parent_entity_id)
                || r.restore_parent_entity_id == r.entity_id))
    {
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    }
    if led.soft_lease_allows(r.entity_id, actor_id).is_err() {
        return Ok((
            Some(reject_soft_lease(proposal, tip, &led, r.entity_id)),
            None,
        ));
    }
    if r.restore_parent_entity_id != 0
        && led
            .soft_lease_allows(r.restore_parent_entity_id, actor_id)
            .is_err()
    {
        return Ok((
            Some(reject_soft_lease(
                proposal,
                tip,
                &led,
                r.restore_parent_entity_id,
            )),
            None,
        ));
    }
    let was_canonical = !led.session_created_nodes.contains(&r.entity_id);
    if let Err(reason) = led.prepare_restore_from_trash(r.entity_id, r.restore_parent_entity_id) {
        return Ok((Some(reject_commit(proposal, reason, tip)), None));
    }
    let logic_author_undo = super::super::acl::record_logic_author_for_restore(
        &mut led,
        r.entity_id,
        r.restore_parent_entity_id,
        author,
        true,
    );
    let _ = led.try_acquire_soft_lease(r.entity_id, actor_id);
    Ok((
        None,
        Some(ReadyEdit::Live(ReadyLiveEdit::RestoreFromTrash {
            proposal: proposal.clone(),
            entity_id: r.entity_id,
            restore_parent: r.restore_parent_entity_id,
            was_canonical,
            lease_holder_actor_id: actor_id,
            logic_author_undo,
        })),
    ))
}
