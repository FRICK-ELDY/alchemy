//! Single-operation edit appliers: spawn, despawn, reparent, set-field, component ops,
//! duplicate, create-node, and restore-from-trash.
//!
//! Guarantees: validates payloads and enforces SoftLease and SceneStore invariants; ops that
//! require HostLoop/physics barrier application defer tip advance + accept Commit until the
//! barrier succeeds, while sparse component ops commit immediately after ledger application.
//! Non-guarantees: compound Prefab/Batch orchestration (`super::prefab_batch`) or Save (`super::save`).

use super::*;

pub(super) fn is_blake3_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn spawn_payload_ok(spawn: &EditSpawn) -> bool {
    if !is_blake3_hex(&spawn.blake3) {
        return false;
    }
    if spawn.spawn_ticket.is_empty()
        || spawn.spawn_ticket.len() > alchemy_protocol::decode_limits::MAX_JWT_STRING_BYTES
    {
        return false;
    }
    let pose = [
        spawn.x, spawn.y, spawn.z, spawn.qx, spawn.qy, spawn.qz, spawn.qw, spawn.sx, spawn.sy,
        spawn.sz,
    ];
    pose.iter().all(|v| v.is_finite()) && spawn.sx > 0.0 && spawn.sy > 0.0 && spawn.sz > 0.0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_spawn(
    proposal: &EditProposal,
    spawn: &EditSpawn,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let blake3 = spawn.blake3.to_ascii_lowercase();
    match append_room_scene_entry(
        world_url,
        room_id,
        token,
        pop_key,
        shared_scene,
        &blake3,
        &spawn.spawn_ticket,
        spawn.x,
        spawn.y,
        spawn.z,
        spawn.qx,
        spawn.qy,
        spawn.qz,
        spawn.qw,
        spawn.sx,
        spawn.sy,
        spawn.sz,
    ) {
        Ok((scene, entry)) => {
            // Overlay CAS done — register before physics so despawn uses DELETE path.
            {
                let mut led = live_edit
                    .lock()
                    .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
                led.note_overlay_spawn(entry.entity_id);
            }
            Ok((
                None,
                Some(ReadyEdit::Spawn {
                    ready: ReadySpawn {
                        entry,
                        scene,
                        edit_proposal: None,
                    },
                    proposal: proposal.clone(),
                }),
            ))
        }
        Err(err) => {
            // Keep world HTTP status / body in host logs (#355); wire still carries a code only.
            log::warn!("EditSpawn world append failed: {err:#}");
            let tip = live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
                .tip;
            // Payload already validated by spawn_payload_ok; remaining failures are world/CAS.
            let reason = spawn_world_reject_reason(&err);
            Ok((Some(reject_commit(proposal, reason, tip)), None))
        }
    }
}

/// Map world overlay-append failures to EditReject codes clients can phrase (#355).
///
/// Guarantees: `scene_writer_forbidden` / `status=403` → AUTH; CAS exhausted /
/// `status=409` → STALE_PRECONDITION; else WORLD. Non-guarantees: exact world error
/// string on the wire (Commit has no detail field).
pub(super) fn spawn_world_reject_reason(err: &anyhow::Error) -> u32 {
    let msg = format!("{err:#}");
    if msg.contains("scene_writer_forbidden") || msg.contains("status=403") {
        edit_reject::AUTH
    } else if msg.contains("CAS exhausted") || msg.contains("status=409") {
        edit_reject::STALE_PRECONDITION
    } else {
        edit_reject::WORLD
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_despawn(
    proposal: &EditProposal,
    entity_id: u32,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    // S14: refuse Despawn with SOFT_LEASE if self, any ancestor, or any descendant is
    // currently leased / physically grabbed by another peer, and immediately acquire our
    // own SoftLease under the same lock so no peer can start a Grab or Edit while
    // `prepare_despawn` performs overlay HTTP delete (prevents TOCTOU).
    let acquired_despawn_lease = {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        if let Some(holder) = led.soft_lease_conflict_in_subtree(entity_id, actor_id) {
            return Ok((
                Some(reject_soft_lease_with_holder(proposal, led.tip, holder)),
                None,
            ));
        }
        let had_own_lease = led.has_active_own_soft_lease(entity_id, actor_id);
        if led.contains_entity(entity_id) {
            let acquired = led.try_acquire_soft_lease(entity_id, actor_id).is_ok();
            // Only roll back on failure if we newly created the lease (always refresh TTL if owned).
            !had_own_lease && acquired
        } else {
            false
        }
    };
    match prepare_despawn(
        entity_id,
        room_id,
        world_url,
        token,
        pop_key,
        shared_scene,
        live_edit,
    ) {
        Ok(ready) => Ok((
            None,
            Some(ReadyEdit::Despawn {
                ready,
                proposal: proposal.clone(),
            }),
        )),
        Err(DespawnPrepareError::NotPresent) => {
            let mut led = live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
            if acquired_despawn_lease {
                led.release_own_soft_lease(entity_id, actor_id);
            }
            let tip = led.tip;
            Ok((
                Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
                None,
            ))
        }
        Err(DespawnPrepareError::Other(err)) => {
            log::warn!("EditDespawn world delete failed: {err:#}");
            let mut led = live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
            if acquired_despawn_lease {
                led.release_own_soft_lease(entity_id, actor_id);
            }
            let tip = led.tip;
            Ok((Some(reject_commit(proposal, edit_reject::WORLD, tip)), None))
        }
    }
}

pub(super) fn apply_reparent(
    proposal: &EditProposal,
    r: EditReparent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if !led.contains_entity(r.child_entity_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    // TRASH_ENTITY_ID is despawn-only (x00e3); not a reparent target.
    if alchemy_shared_sim::is_trash_entity_id(r.new_parent_entity_id)
        || alchemy_shared_sim::is_trash_entity_id(r.child_entity_id)
    {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    if r.new_parent_entity_id != 0 && !led.contains_entity(r.new_parent_entity_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    if led.parent_of(r.child_entity_id) != r.expected_parent_entity_id {
        return Ok((
            Some(reject_commit(
                proposal,
                edit_reject::STALE_PRECONDITION,
                tip,
            )),
            None,
        ));
    }
    if let Some(holder) = led.soft_lease_conflict_in_subtree(r.child_entity_id, actor_id) {
        return Ok((
            Some(reject_soft_lease_with_holder(proposal, tip, holder)),
            None,
        ));
    }
    if r.new_parent_entity_id != 0
        && led
            .soft_lease_allows(r.new_parent_entity_id, actor_id)
            .is_err()
    {
        return Ok((
            Some(reject_soft_lease(
                proposal,
                tip,
                &led,
                r.new_parent_entity_id,
            )),
            None,
        ));
    }
    let prev_parent = led.parent_of(r.child_entity_id);
    let outcome = led.apply_reparent(r.child_entity_id, r.new_parent_entity_id);
    if !outcome.is_success() {
        // Store is SSoT for cycle / depth / residual stale-missing after quarantine.
        // SoftLease not refreshed (allows-only above).
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    // Sparse success → refresh SoftLease (barrier fail keeps it for same-actor retry).
    // Same-lock: allows just passed, so Err is unreachable; still compensate if it fires.
    let child = r.child_entity_id;
    let ready = ReadyLiveEdit::Reparent {
        proposal: proposal.clone(),
        op: r,
        prev_parent,
        lease_holder_actor_id: actor_id,
    };
    if led.try_acquire_soft_lease(child, actor_id).is_err() {
        if !led.rollback_mirrors(&ready) {
            log::warn!(
                "SoftLease acquire failed after reparent: rollback_mirrors failed op_id={}; tip unchanged, reject still published",
                ready.proposal().op_id
            );
        }
        return Ok((Some(reject_soft_lease(proposal, tip, &led, child)), None));
    }
    // Tip + accept Commit deferred until HostLoop barrier succeeds.
    Ok((None, Some(ReadyEdit::Live(ready))))
}

pub(super) fn apply_set_field(
    proposal: &EditProposal,
    f: EditSetField,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    if f.component_id > 0 {
        return apply_set_component_field(proposal, f, live_edit, actor_id);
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
pub(super) fn validate_and_decode_set_field(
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

/// Fail-closed ownership-laundering guard for `StaticMesh.asset_uri` live edits (s-814).
///
/// Permits clearing (`""`) or referencing a BLAKE3 digest already present in the live room
/// (`SceneStore` node `BLAKE3` or existing `StaticMesh` component); rejects unauthenticated
/// foreign digests with `edit_reject::AUTH`.
pub(super) fn check_static_mesh_uri_provenance(
    led: &LiveEditLedger,
    field_id: u32,
    prop: &PropValue,
) -> std::result::Result<(), u32> {
    if field_id != alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI {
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
pub(super) fn check_legacy_blake3_provenance(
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
pub(super) fn apply_set_fields_pos(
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
pub(super) fn apply_set_fields_pos_locked(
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

pub(super) fn finish_set_field_ready(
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

pub(super) fn apply_attach_component(
    proposal: &EditProposal,
    a: EditAttachComponent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let Ok(kind_u16) = u16::try_from(a.component_kind) else {
        let tip = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
            .tip;
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    };
    let Some(kind) = alchemy_shared_sim::ComponentKind::from_u16(kind_u16) else {
        let tip = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
            .tip;
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    };
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if !led.contains_entity(a.entity_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    if led.soft_lease_allows(a.entity_id, actor_id).is_err() {
        return Ok((
            Some(reject_soft_lease(proposal, tip, &led, a.entity_id)),
            None,
        ));
    }
    let outcome = led.apply_attach_component(a.entity_id, a.component_id, kind);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    let _ = led.try_acquire_soft_lease(a.entity_id, actor_id);
    let mut commit = accept_commit(proposal, 0);
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}

pub(super) fn apply_detach_component(
    proposal: &EditProposal,
    d: EditDetachComponent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let Some(owner) = led.component_owner(d.component_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    };
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let outcome = led.apply_detach_component(d.component_id);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    let _ = led.try_acquire_soft_lease(owner, actor_id);
    let mut commit = accept_commit(proposal, 0);
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}

pub(super) fn apply_set_component_enabled(
    proposal: &EditProposal,
    e: EditSetComponentEnabled,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let Some(owner) = led.component_owner(e.component_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    };
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let outcome = led.apply_set_component_enabled(e.component_id, e.enabled);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    let _ = led.try_acquire_soft_lease(owner, actor_id);
    let mut commit = accept_commit(proposal, 0);
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}

pub(super) const MAX_DUPLICATE_OFFSET_M: f64 = 100.0;

pub(super) fn apply_duplicate(
    proposal: &EditProposal,
    d: EditDuplicate,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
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

    let _ = led.try_acquire_soft_lease(plan.remap.root_entity_id, actor_id);
    let ready = ReadyLiveEdit::Duplicate {
        proposal: commit_proposal,
        offset,
        plan,
        lease_holder_actor_id: actor_id,
    };
    Ok((None, Some(ReadyEdit::Live(ready))))
}

pub(super) fn apply_set_component_field(
    proposal: &EditProposal,
    f: EditSetField,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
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
    let (_, prop) = match validate_and_decode_set_field(
        spec,
        led.component_property_of(f.component_id, f.field_id),
        &f,
        false,
    ) {
        Ok(ok) => ok,
        Err(reason) => return Ok((Some(reject_commit(proposal, reason, tip)), None)),
    };
    if let Err(reason) = check_static_mesh_uri_provenance(&led, f.field_id, &prop) {
        return Ok((Some(reject_commit(proposal, reason, tip)), None));
    }
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let canonical_asset_uri_bytes =
        if f.field_id == alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI {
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

pub(super) fn validate_create_node_payload(c: &EditCreateNode) -> Option<[f64; 10]> {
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

pub(super) fn max_scene_entity_id(shared_scene: &Arc<RwLock<RoomScene>>) -> Result<u32> {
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

pub(super) fn apply_create_node(
    proposal: &EditProposal,
    c: EditCreateNode,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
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
        })),
    ))
}

pub(super) fn apply_restore_from_trash(
    proposal: &EditProposal,
    r: EditRestoreFromTrash,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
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
    let _ = led.try_acquire_soft_lease(r.entity_id, actor_id);
    Ok((
        None,
        Some(ReadyEdit::Live(ReadyLiveEdit::RestoreFromTrash {
            proposal: proposal.clone(),
            entity_id: r.entity_id,
            restore_parent: r.restore_parent_entity_id,
            was_canonical,
            lease_holder_actor_id: actor_id,
        })),
    ))
}
