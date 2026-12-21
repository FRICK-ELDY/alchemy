//! Multi-op atomic Batch transaction (`apply_batch`, S13).
//!
//! Guarantees: all-or-nothing SceneStore + physics staging with full snapshot rollback on
//! any sub-op failure (`tip` unchanged); SoftLease conflict reports conflicting holder actor ID.
//! Non-guarantees: Save persistence or overlay world-HTTP deletes inside a batch.

use super::acl::{
    batch_sub_op_blocked_by_context_radial_acl_locked, despawn_logic_author_root,
    logic_author_target_for_component, record_logic_author_for_component_target,
    record_logic_author_for_create_node, record_logic_author_for_reparent,
};
use super::commit::{
    accept_commit, reject_commit, reject_soft_lease_with_holder, BatchSubOp, ReadyEdit,
};
use super::ops::{
    max_scene_entity_id, validate_and_decode_set_field, validate_create_node_payload,
};
use crate::live_edit::{
    edit_reject_for_apply, BatchPhysicsOp, NoteLiveDespawn, ReadyLiveEdit, SharedLiveEdit,
};
use crate::room_token::RoomScene;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    decode_f64, edit_reject, is_transform_field_id, known_field_id, scene_entry_is_user_root,
    EditCommit, EditOp, EditProposal,
};
use alchemy_shared_sim::{is_box_collider_field_driven, lookup_field_spec, PropValue};
use anyhow::{anyhow, Result};
use std::sync::{Arc, RwLock};

/// Apply an atomic multi-op transaction (`2..=MAX_EDIT_BATCH_OPS`) in one `scene_rev` (S13).
///
/// Any failure on any sub-op rolls back the entire ledger snapshot cleanly (`tip` unchanged).
#[inline]
fn lease_holder_or_zero(led: &crate::live_edit::LiveEditLedger, eid: u32) -> u64 {
    led.soft_lease_of(eid)
        .map(|l| l.holder_actor_id)
        .unwrap_or(0)
}

pub(super) fn apply_batch(
    proposal: &EditProposal,
    items: Vec<BatchSubOp>,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    editor_sub: &str,
    is_privileged: bool,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let max_eid = max_scene_entity_id(shared_scene)?;
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let author_owned =
        (!editor_sub.is_empty() || is_privileged).then(|| crate::live_edit::LogicAuthor {
            editor_sub: editor_sub.to_string(),
            is_privileged,
        });
    let la = author_owned.as_ref();
    let rollback = led.capture_batch_snapshot();

    let mut physics_ops: Vec<BatchPhysicsOp> = Vec::with_capacity(items.len());
    let mut committed_ops: Vec<EditOp> = Vec::with_capacity(items.len());
    let mut leased_entities: Vec<u32> = Vec::new();
    let mut reject_lease_holder: Option<u64> = None;

    let mut batch_err: Option<u32> = None;

    for item in items {
        if batch_sub_op_blocked_by_context_radial_acl_locked(&item, &led, editor_sub, is_privileged)
        {
            batch_err = Some(edit_reject::AUTH);
            break;
        }
        match item {
            BatchSubOp::SetField(mut f) => {
                if !known_field_id(f.field_id) {
                    batch_err = Some(edit_reject::OP_UNSUPPORTED);
                    break;
                }
                if f.component_id > 0 {
                    if is_transform_field_id(f.field_id) {
                        batch_err = Some(edit_reject::OP_UNSUPPORTED);
                        break;
                    }
                    let Some((owner, kind)) = led.component_owner_and_kind(f.component_id) else {
                        batch_err = Some(edit_reject::NOT_FOUND);
                        break;
                    };
                    if f.entity_id != owner {
                        batch_err = Some(edit_reject::PAYLOAD);
                        break;
                    }
                    let Some(spec) =
                        alchemy_shared_sim::ComponentSpec::lookup(kind).field(f.field_id)
                    else {
                        batch_err = Some(edit_reject::OP_UNSUPPORTED);
                        break;
                    };
                    if is_box_collider_field_driven(led.store(), f.component_id, f.field_id) {
                        batch_err = Some(edit_reject::OP_UNSUPPORTED);
                        break;
                    }
                    let prop = match validate_and_decode_set_field(
                        spec,
                        led.component_property_of(f.component_id, f.field_id),
                        &f,
                        false,
                    ) {
                        Ok((_, p)) => p,
                        Err(reason) => {
                            batch_err = Some(reason);
                            break;
                        }
                    };
                    if let Err(reason) =
                        super::ops::check_static_mesh_uri_provenance(&led, f.field_id, &prop)
                    {
                        batch_err = Some(reason);
                        break;
                    }
                    if led.soft_lease_allows(owner, actor_id).is_err() {
                        reject_lease_holder = Some(lease_holder_or_zero(&led, owner));
                        batch_err = Some(edit_reject::SOFT_LEASE);
                        break;
                    }
                    if f.field_id == alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI {
                        if let PropValue::Bytes(ref b) = prop {
                            f.value = b.clone();
                        }
                    }
                    let out = led.apply_set_component_field(f.component_id, f.field_id, prop);
                    if !out.is_success() {
                        batch_err = Some(edit_reject_for_apply(out));
                        break;
                    }
                    let t = logic_author_target_for_component(&led, f.component_id);
                    record_logic_author_for_component_target(&mut led, t, la);
                    leased_entities.push(owner);
                    committed_ops.push(EditOp {
                        op: Some(Op::SetField(f)),
                    });
                } else {
                    if !led.contains_entity(f.entity_id) {
                        batch_err = Some(edit_reject::NOT_FOUND);
                        break;
                    }
                    if is_transform_field_id(f.field_id) {
                        // S14: Transform edits move the entire subtree; check descendants too.
                        if let Some(holder) =
                            led.soft_lease_conflict_in_subtree(f.entity_id, actor_id)
                        {
                            reject_lease_holder = Some(holder);
                            batch_err = Some(edit_reject::SOFT_LEASE);
                            break;
                        }
                    } else if led.soft_lease_allows(f.entity_id, actor_id).is_err() {
                        reject_lease_holder = Some(lease_holder_or_zero(&led, f.entity_id));
                        batch_err = Some(edit_reject::SOFT_LEASE);
                        break;
                    }
                    if is_transform_field_id(f.field_id) {
                        let payload_ok = if alchemy_protocol::is_rot_field_id(f.field_id) {
                            alchemy_protocol::decode_quat_f64(&f.value).is_some()
                        } else if alchemy_protocol::is_scale_field_id(f.field_id) {
                            decode_f64(&f.value)
                                .is_some_and(|v| v.is_finite() && v > 0.0 && v <= 1000.0)
                        } else {
                            decode_f64(&f.value).is_some()
                        };
                        if !payload_ok || !matches!(f.expected_value_hash.len(), 0 | 32) {
                            batch_err = Some(edit_reject::PAYLOAD);
                            break;
                        }
                        physics_ops.push(BatchPhysicsOp::SetField(f.clone()));
                    } else {
                        if alchemy_protocol::is_logic_field_id(f.field_id)
                            || !alchemy_protocol::edit_field_id::is_legacy_frozen(f.field_id)
                        {
                            batch_err = Some(edit_reject::OP_UNSUPPORTED);
                            break;
                        }
                        let Some(spec) = lookup_field_spec(f.field_id) else {
                            batch_err = Some(edit_reject::OP_UNSUPPORTED);
                            break;
                        };
                        let prop = match validate_and_decode_set_field(
                            spec,
                            led.property_of(f.entity_id, f.field_id),
                            &f,
                            false,
                        ) {
                            Ok((_, p)) => p,
                            Err(reason) => {
                                batch_err = Some(reason);
                                break;
                            }
                        };
                        if let Err(reason) =
                            super::ops::check_legacy_blake3_provenance(&led, f.field_id, &prop)
                        {
                            batch_err = Some(reason);
                            break;
                        }
                        let out = led.apply_set_field(f.entity_id, f.field_id, prop);
                        if !out.is_success() {
                            batch_err = Some(edit_reject_for_apply(out));
                            break;
                        }
                        if matches!(
                            f.field_id,
                            alchemy_protocol::edit_field_id::FLAGS
                                | alchemy_protocol::edit_field_id::COLOR_RGBA
                                | alchemy_protocol::edit_field_id::BLAKE3
                        ) {
                            physics_ops.push(BatchPhysicsOp::SetField(f.clone()));
                        }
                    }
                    leased_entities.push(f.entity_id);
                    committed_ops.push(EditOp {
                        op: Some(Op::SetField(f)),
                    });
                }
            }
            BatchSubOp::Reparent(r) => {
                if r.child_entity_id == 0
                    || scene_entry_is_user_root(r.child_entity_id)
                    || alchemy_shared_sim::is_trash_entity_id(r.child_entity_id)
                    || alchemy_shared_sim::is_trash_entity_id(r.new_parent_entity_id)
                    || (r.new_parent_entity_id != 0
                        && scene_entry_is_user_root(r.new_parent_entity_id))
                {
                    batch_err = Some(edit_reject::NOT_FOUND);
                    break;
                }
                if !led.contains_entity(r.child_entity_id)
                    || (r.new_parent_entity_id != 0 && !led.contains_entity(r.new_parent_entity_id))
                {
                    batch_err = Some(edit_reject::NOT_FOUND);
                    break;
                }
                if led.parent_of(r.child_entity_id) != r.expected_parent_entity_id {
                    batch_err = Some(edit_reject::STALE_PRECONDITION);
                    break;
                }
                if let Some(holder) =
                    led.soft_lease_conflict_in_subtree(r.child_entity_id, actor_id)
                {
                    reject_lease_holder = Some(holder);
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                if r.new_parent_entity_id != 0
                    && led
                        .soft_lease_allows(r.new_parent_entity_id, actor_id)
                        .is_err()
                {
                    reject_lease_holder = Some(lease_holder_or_zero(&led, r.new_parent_entity_id));
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let prev_parent = led.parent_of(r.child_entity_id);
                let out = led.apply_reparent(r.child_entity_id, r.new_parent_entity_id);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
                let _ = record_logic_author_for_reparent(
                    &mut led,
                    r.child_entity_id,
                    prev_parent,
                    r.new_parent_entity_id,
                    la,
                    false,
                );
                leased_entities.push(r.child_entity_id);
                physics_ops.push(BatchPhysicsOp::Reparent(r));
                committed_ops.push(EditOp {
                    op: Some(Op::Reparent(r)),
                });
            }
            BatchSubOp::AttachComponent(a) => {
                let Some(kind) = u16::try_from(a.component_kind)
                    .ok()
                    .and_then(alchemy_shared_sim::ComponentKind::from_u16)
                else {
                    batch_err = Some(edit_reject::PAYLOAD);
                    break;
                };
                if a.entity_id == 0 || a.component_id == 0 {
                    batch_err = Some(edit_reject::PAYLOAD);
                    break;
                }
                if !led.contains_entity(a.entity_id) {
                    batch_err = Some(edit_reject::NOT_FOUND);
                    break;
                }
                if led.soft_lease_allows(a.entity_id, actor_id).is_err() {
                    reject_lease_holder = Some(lease_holder_or_zero(&led, a.entity_id));
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let out = led.apply_attach_component(a.entity_id, a.component_id, kind);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
                let t = logic_author_target_for_component(&led, a.component_id);
                record_logic_author_for_component_target(&mut led, t, la);
                leased_entities.push(a.entity_id);
                committed_ops.push(EditOp {
                    op: Some(Op::AttachComponent(a)),
                });
            }
            BatchSubOp::DetachComponent(d) => {
                if d.component_id == 0 {
                    batch_err = Some(edit_reject::PAYLOAD);
                    break;
                }
                let Some(owner) = led.component_owner(d.component_id) else {
                    batch_err = Some(edit_reject::NOT_FOUND);
                    break;
                };
                if led.soft_lease_allows(owner, actor_id).is_err() {
                    reject_lease_holder = Some(lease_holder_or_zero(&led, owner));
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let t = logic_author_target_for_component(&led, d.component_id);
                let out = led.apply_detach_component(d.component_id);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
                record_logic_author_for_component_target(&mut led, t, la);
                leased_entities.push(owner);
                committed_ops.push(EditOp {
                    op: Some(Op::DetachComponent(d)),
                });
            }
            BatchSubOp::SetComponentEnabled(e) => {
                if e.component_id == 0 {
                    batch_err = Some(edit_reject::PAYLOAD);
                    break;
                }
                let Some(owner) = led.component_owner(e.component_id) else {
                    batch_err = Some(edit_reject::NOT_FOUND);
                    break;
                };
                if led.soft_lease_allows(owner, actor_id).is_err() {
                    reject_lease_holder = Some(lease_holder_or_zero(&led, owner));
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let t = logic_author_target_for_component(&led, e.component_id);
                let out = led.apply_set_component_enabled(e.component_id, e.enabled);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
                record_logic_author_for_component_target(&mut led, t, la);
                leased_entities.push(owner);
                committed_ops.push(EditOp {
                    op: Some(Op::SetComponentEnabled(e)),
                });
            }
            BatchSubOp::Despawn(eid) => {
                if eid == 0
                    || scene_entry_is_user_root(eid)
                    || alchemy_shared_sim::is_trash_entity_id(eid)
                {
                    batch_err = Some(edit_reject::PAYLOAD);
                    break;
                }
                if !led.contains_entity(eid) {
                    batch_err = Some(edit_reject::NOT_FOUND);
                    break;
                }
                // Overlay deletes require external world-server HTTP and cannot be rolled back atomically.
                if led.overlay_entity_ids.contains(&eid) {
                    batch_err = Some(edit_reject::OP_UNSUPPORTED);
                    break;
                }
                if let Some(holder) = led.soft_lease_conflict_in_subtree(eid, actor_id) {
                    reject_lease_holder = Some(holder);
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let restore_parent = led.parent_of(eid);
                let despawn_root = despawn_logic_author_root(&led, eid);
                let to_trash = match led.note_live_despawn(eid) {
                    NoteLiveDespawn::Trashed { .. } => true,
                    NoteLiveDespawn::SessionRecycled => false,
                    NoteLiveDespawn::Failed => {
                        batch_err = Some(edit_reject::APPLY);
                        break;
                    }
                };
                record_logic_author_for_component_target(&mut led, despawn_root, la);
                physics_ops.push(BatchPhysicsOp::Despawn {
                    entity_id: eid,
                    to_trash,
                    restore_parent,
                });
                committed_ops.push(EditOp {
                    op: Some(Op::Despawn(alchemy_protocol::EditDespawn {
                        entity_id: eid,
                    })),
                });
            }
            BatchSubOp::CreateNode(c) => {
                let Some(pose) = validate_create_node_payload(&c) else {
                    batch_err = Some(edit_reject::PAYLOAD);
                    break;
                };
                if c.parent_entity_id != 0 {
                    if !led.contains_entity(c.parent_entity_id) {
                        batch_err = Some(edit_reject::NOT_FOUND);
                        break;
                    }
                    if led.soft_lease_allows(c.parent_entity_id, actor_id).is_err() {
                        reject_lease_holder = Some(lease_holder_or_zero(&led, c.parent_entity_id));
                        batch_err = Some(edit_reject::SOFT_LEASE);
                        break;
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
                    batch_err = Some(edit_reject::APPLY);
                    break;
                };
                let _ =
                    record_logic_author_for_create_node(&mut led, c.parent_entity_id, la, false);
                leased_entities.push(new_eid);
                physics_ops.push(BatchPhysicsOp::CreateNode {
                    entity_id: new_eid,
                    parent_entity_id: c.parent_entity_id,
                    pose,
                    flags: c.flags,
                    half_extent: c.half_extent,
                    primitive_kind: c.primitive_kind,
                });
                let mut committed = c;
                committed.new_entity_id = new_eid;
                committed.qx = pose[3];
                committed.qy = pose[4];
                committed.qz = pose[5];
                committed.qw = pose[6];
                committed_ops.push(EditOp {
                    op: Some(Op::CreateNode(committed)),
                });
            }
        }
    }

    if let Some(reason) = batch_err {
        led.restore_batch_snapshot(&rollback);
        if reason == edit_reject::SOFT_LEASE {
            if let Some(holder) = reject_lease_holder {
                return Ok((
                    Some(reject_soft_lease_with_holder(proposal, tip, holder)),
                    None,
                ));
            }
        }
        return Ok((Some(reject_commit(proposal, reason, tip)), None));
    }

    for eid in leased_entities {
        let _ = led.try_acquire_soft_lease(eid, actor_id);
    }

    let mut commit_proposal = proposal.clone();
    commit_proposal.ops = committed_ops;

    if physics_ops.is_empty() {
        // Pure sparse batch (e.g. multiple component attach/enable/field edits): commit immediately in 1 scene_rev.
        let mut commit = accept_commit(&commit_proposal, 0);
        commit.lease_holder_actor_id = actor_id;
        let commit = led.bump_tip_sign_and_log(commit);
        return Ok((Some(commit), None));
    }

    Ok((
        None,
        Some(ReadyEdit::Live(ReadyLiveEdit::Batch {
            proposal: commit_proposal,
            physics_ops,
            rollback,
            lease_holder_actor_id: actor_id,
        })),
    ))
}
