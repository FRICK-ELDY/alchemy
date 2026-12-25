//! Node/component `SetField`, transform/POS batch, CAS/LWW validation, and URI/BLAKE3 provenance guards.

use super::super::commit::{
    accept_commit, reject_commit, reject_soft_lease, reject_soft_lease_with_holder, ReadyEdit,
};
use crate::live_edit::{edit_reject_for_apply, LiveEditLedger, ReadyLiveEdit, SharedLiveEdit};
use alchemy_protocol::{
    decode_f64, edit_reject, field_value_hash, is_transform_field_id, known_field_id, EditCommit,
    EditProposal, EditSetField, UNSET_FIELD_HASH,
};
use alchemy_shared_sim::{lookup_field_spec, PropValue};
use anyhow::{anyhow, Result};

#[cfg(test)]
pub(in crate::edit) fn apply_set_field(
    proposal: &EditProposal,
    f: EditSetField,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_set_field_with_author(proposal, f, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_set_field_with_author(
    proposal: &EditProposal,
    f: EditSetField,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    if f.component_id > 0 {
        return apply_set_component_field(proposal, f, live_edit, actor_id, author);
    }
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if !known_field_id(f.field_id)
        || alchemy_protocol::is_logic_field_id(f.field_id)
        || !alchemy_protocol::edit_field_id::is_legacy_frozen(f.field_id)
    {
        return Ok((
            Some(reject_commit(proposal, edit_reject::OP_UNSUPPORTED, tip)),
            None,
        ));
    }
    if !led.contains_entity(f.entity_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    // POS_* / ROT_QUAT / SCALE_*: SoftLease here; Epoch hash at physics queue (no sparse write · x00f2/x00f4/S8).
    // (process_proposal routes POS batches here via SetFieldsPos; single ROT/SCALE arrives here.)
    if is_transform_field_id(f.field_id) {
        return apply_set_fields_pos_locked(proposal, vec![f], &mut led, actor_id, tip);
    }
    // Resolve FieldSpec once before CAS so unsupported fields always reject OP_UNSUPPORTED.
    let Some(spec) = lookup_field_spec(f.field_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::OP_UNSUPPORTED, tip)),
            None,
        ));
    };
    let (prev_value, prop) = match validate_and_decode_set_field(
        spec,
        led.property_of(f.entity_id, f.field_id),
        &f,
        true,
    ) {
        Ok(ok) => ok,
        Err(reason) => return Ok((Some(reject_commit(proposal, reason, tip)), None)),
    };
    if let Err(reason) = check_legacy_blake3_provenance(&led, f.field_id, &prop) {
        return Ok((Some(reject_commit(proposal, reason, tip)), None));
    }
    finish_set_field_ready(proposal, f, &mut led, actor_id, tip, prev_value, prop)
}

/// Validate hybrid LWW/CAS precondition and decode a `SetField` payload via `spec` (S1 / S6).
///
/// - empty `expected_value_hash` => LWW mode (skip CAS, validate payload only)
/// - 32-byte `expected_value_hash` => CAS mode (unset compares against `UNSET_FIELD_HASH`)
/// - any other length => fail-closed `PAYLOAD`
///
/// When `need_prev` is `false` and LWW mode is active, skips re-encoding `current_prop`
/// to avoid unnecessary heap allocation.
///
/// Returns `(prev_encoded_bytes, decoded_prop)` on success, or an `edit_reject::*` code.
pub(in crate::edit) fn validate_and_decode_set_field(
    spec: &alchemy_shared_sim::FieldSpec,
    current_prop: Option<&PropValue>,
    f: &EditSetField,
    need_prev: bool,
) -> std::result::Result<(Option<Vec<u8>>, PropValue), u32> {
    let cur = if need_prev || f.expected_value_hash.len() == 32 {
        match current_prop {
            None => None,
            Some(prop) => match spec.encode(prop) {
                Some(bytes) => Some(bytes),
                None => return Err(edit_reject::APPLY),
            },
        }
    } else {
        None
    };
    match f.expected_value_hash.len() {
        0 => {}
        32 => {
            let cur_hash = match cur.as_deref() {
                Some(bytes) => field_value_hash(bytes),
                None => UNSET_FIELD_HASH,
            };
            if f.expected_value_hash.as_slice() != cur_hash.as_slice() {
                return Err(edit_reject::STALE_PRECONDITION);
            }
        }
        _ => return Err(edit_reject::PAYLOAD),
    }
    // Decode + validate via single registry before SoftLease so invalid PAYLOAD cannot refresh TTL.
    let Some(prop) = spec.decode_and_validate(&f.value) else {
        return Err(edit_reject::PAYLOAD);
    };
    Ok((cur, prop))
}

/// True when `field_id` carries an `alch://` Asset URI subject to provenance checks & canonicalization
/// (`StaticMesh` s-814 / `Texture2D` s-1042 / `AvatarRoot` & `AvatarWearer` s-1148).
#[inline]
pub(in crate::edit) fn is_asset_uri_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI
            | alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI
            | alchemy_protocol::edit_field_id::AVATAR_ASSET_URI
            | alchemy_protocol::edit_field_id::AVATAR_WEARER_ASSET_URI
    )
}

/// Fail-closed ownership-laundering guard for `StaticMesh` / `Texture2D` / `AvatarRoot` /
/// `AvatarWearer` `asset_uri` live edits (s-814 / s-1042 / s-1148).
///
/// Permits clearing (`""`) or referencing a BLAKE3 digest already present in the live room
/// (`SceneStore` node `BLAKE3` or existing asset URI component); rejects unauthenticated foreign
/// digests with `edit_reject::AUTH`.
pub(in crate::edit) fn check_asset_uri_provenance(
    led: &LiveEditLedger,
    field_id: u32,
    prop: &PropValue,
) -> std::result::Result<(), u32> {
    if !is_asset_uri_field_id(field_id) {
        return Ok(());
    }
    let PropValue::Bytes(raw) = prop else {
        return Err(edit_reject::PAYLOAD);
    };
    let Ok(uri) = core::str::from_utf8(raw) else {
        return Err(edit_reject::PAYLOAD);
    };
    match alchemy_protocol::parse_asset_uri(uri) {
        Ok(alchemy_protocol::AssetUriRef::Empty) => Ok(()),
        Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) => {
            if alchemy_shared_sim::scene_contains_blob_blake3(led.store(), blake3_hex) {
                Ok(())
            } else {
                Err(edit_reject::AUTH)
            }
        }
        Err(_) => Err(edit_reject::PAYLOAD),
    }
}

/// Prevent ownership laundering via legacy node `SetField(component_id=0, field_id=BLAKE3)` (s-814).
///
/// Rejects writing any non-empty 64-hex `BLAKE3` not already present in the live room `SceneStore`,
/// closing the bypass where an attacker could inject an unauthorized hash via `NODE_PROP_BLAKE3`
/// (single `SetField` or earlier op in the same `Batch`) before referencing it in `StaticMesh`.
pub(in crate::edit) fn check_legacy_blake3_provenance(
    led: &LiveEditLedger,
    field_id: u32,
    prop: &PropValue,
) -> std::result::Result<(), u32> {
    if field_id != alchemy_protocol::edit_field_id::BLAKE3 {
        return Ok(());
    }
    let PropValue::Bytes(raw) = prop else {
        return Err(edit_reject::PAYLOAD);
    };
    let Ok(hex) = core::str::from_utf8(raw) else {
        return Err(edit_reject::PAYLOAD);
    };
    if alchemy_shared_sim::scene_contains_blob_blake3(led.store(), hex) {
        Ok(())
    } else {
        Err(edit_reject::AUTH)
    }
}

/// Inspector world-position SetField batch (x00f2 / x00f4). SoftLease once; Epoch hash at queue.
pub(in crate::edit) fn apply_set_fields_pos(
    proposal: &EditProposal,
    fields: Vec<EditSetField>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    apply_set_fields_pos_locked(proposal, fields, &mut led, actor_id, tip)
}

/// Does **not** write a sparse POS mirror (Epoch is pose SSoT). Avoids fabricating
/// `0.0` prev on rollback when the property was never set.
fn apply_set_fields_pos_locked(
    proposal: &EditProposal,
    fields: Vec<EditSetField>,
    led: &mut LiveEditLedger,
    actor_id: u64,
    tip: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    if fields.is_empty() || fields.len() > 3 {
        return Ok((
            Some(reject_commit(proposal, edit_reject::OPS_COUNT, tip)),
            None,
        ));
    }
    let entity_id = fields[0].entity_id;
    for f in &fields {
        if !led.contains_entity(f.entity_id) {
            return Ok((
                Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
                None,
            ));
        }
        let payload_ok = if alchemy_protocol::is_rot_field_id(f.field_id) {
            alchemy_protocol::decode_quat_f64(&f.value).is_some()
        } else if alchemy_protocol::is_scale_field_id(f.field_id) {
            decode_f64(&f.value).is_some_and(|v| v.is_finite() && v > 0.0 && v <= 1000.0)
        } else {
            decode_f64(&f.value).is_some()
        };
        if !payload_ok {
            return Ok((
                Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
                None,
            ));
        }
    }
    // S14: Transform edits move the entire subtree, so block if self, any ancestor,
    // OR any descendant is currently leased / physically grabbed by another peer.
    if let Some(holder) = led.soft_lease_conflict_in_subtree(entity_id, actor_id) {
        return Ok((
            Some(reject_soft_lease_with_holder(proposal, tip, holder)),
            None,
        ));
    }
    let prev_values = vec![None; fields.len()];
    let ready = ReadyLiveEdit::SetField {
        proposal: proposal.clone(),
        ops: fields,
        // Empty = no sparse POS row to restore on queue/barrier fail.
        prev_values,
        lease_holder_actor_id: actor_id,
    };
    if led.try_acquire_soft_lease(entity_id, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, led, entity_id)), None));
    }
    Ok((None, Some(ReadyEdit::Live(ready))))
}

fn finish_set_field_ready(
    proposal: &EditProposal,
    f: EditSetField,
    led: &mut LiveEditLedger,
    actor_id: u64,
    tip: u64,
    prev_value: Option<Vec<u8>>,
    prop: PropValue,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    if led.soft_lease_allows(f.entity_id, actor_id).is_err() {
        return Ok((
            Some(reject_soft_lease(proposal, tip, led, f.entity_id)),
            None,
        ));
    }
    let set_outcome = led.apply_set_field(f.entity_id, f.field_id, prop);
    if !set_outcome.is_success() {
        // SoftLease not refreshed on sparse failure.
        return Ok((
            Some(reject_commit(
                proposal,
                edit_reject_for_apply(set_outcome),
                tip,
            )),
            None,
        ));
    }
    // Same-lock: allows just passed, so Err is unreachable; still compensate if it fires.
    let entity_id = f.entity_id;
    let ready = ReadyLiveEdit::SetField {
        proposal: proposal.clone(),
        ops: vec![f],
        prev_values: vec![prev_value],
        lease_holder_actor_id: actor_id,
    };
    if led.try_acquire_soft_lease(entity_id, actor_id).is_err() {
        if !led.rollback_mirrors(&ready) {
            log::warn!(
                "SoftLease acquire failed after set_field: rollback_mirrors failed op_id={}; tip unchanged, reject still published",
                ready.proposal().op_id
            );
        }
        return Ok((Some(reject_soft_lease(proposal, tip, led, entity_id)), None));
    }
    // Tip + accept Commit deferred until HostLoop barrier succeeds.
    Ok((None, Some(ReadyEdit::Live(ready))))
}

fn apply_set_component_field(
    proposal: &EditProposal,
    f: EditSetField,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if !known_field_id(f.field_id) || is_transform_field_id(f.field_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::OP_UNSUPPORTED, tip)),
            None,
        ));
    }
    let Some((owner, kind)) = led.component_owner_and_kind(f.component_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    };
    // Require exact owner match (including rejecting entity_id == 0) so SoftLease hints
    // extracted from EditCommit.ops always target the real owning entity.
    if f.entity_id != owner {
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    }
    // Enforce ComponentKind <-> FieldSpec membership (fail-closed OP_UNSUPPORTED).
    let Some(spec) = alchemy_shared_sim::ComponentSpec::lookup(kind).field(f.field_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::OP_UNSUPPORTED, tip)),
            None,
        ));
    };
    // s-884: Reject direct edits to Canvas-driven BoxCollider Size/Offset fields fail-closed.
    if alchemy_shared_sim::is_box_collider_field_driven(led.store(), f.component_id, f.field_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::OP_UNSUPPORTED, tip)),
            None,
        ));
    }
    let (_, prop) = match validate_and_decode_set_field(
        spec,
        led.component_property_of(f.component_id, f.field_id),
        &f,
        false,
    ) {
        Ok(ok) => ok,
        Err(reason) => return Ok((Some(reject_commit(proposal, reason, tip)), None)),
    };
    if let Err(reason) = check_asset_uri_provenance(&led, f.field_id, &prop) {
        return Ok((Some(reject_commit(proposal, reason, tip)), None));
    }
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let canonical_asset_uri_bytes = if is_asset_uri_field_id(f.field_id) {
        if let PropValue::Bytes(ref b) = prop {
            Some(b.clone())
        } else {
            None
        }
    } else {
        None
    };
    let outcome = led.apply_set_component_field(f.component_id, f.field_id, prop);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    let author_target = super::super::acl::logic_author_target_for_component(&led, f.component_id);
    super::super::acl::record_logic_author_for_component_target(&mut led, author_target, author);
    let _ = led.try_acquire_soft_lease(owner, actor_id);
    let mut commit = accept_commit(proposal, 0);
    if let Some(bytes) = canonical_asset_uri_bytes {
        for op in &mut commit.ops {
            if let Some(alchemy_protocol::edit_op::Op::SetField(ref mut sf)) = op.op {
                if sf.component_id == f.component_id && sf.field_id == f.field_id {
                    sf.value = bytes.clone();
                }
            }
        }
    }
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}
