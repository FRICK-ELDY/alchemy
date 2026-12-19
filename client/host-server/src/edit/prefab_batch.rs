//! Compound edit operations: atomic Prefab subtree spawn (`apply_spawn_prefab`) and
//! multi-op atomic Batch (`apply_batch`).
//!
//! Guarantees: all-or-nothing SceneStore + physics staging with compensating rollback
//! on failure; SoftLease conflict reports conflicting holder actor ID.
//! Non-guarantees: Save persistence or cross-proposal transactions.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_spawn_prefab(
    proposal: &EditProposal,
    p: EditSpawnPrefab,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    http_auth: &SharedHostHttpAuth,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let offset = [p.offset_x, p.offset_y, p.offset_z];
    let bad_envelope = p.new_root_entity_id != 0
        || !p.entity_remap.is_empty()
        || !p.component_remap.is_empty()
        || !offset
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_DUPLICATE_OFFSET_M)
        || (p.parent_entity_id != 0
            && (scene_entry_is_user_root(p.parent_entity_id)
                || alchemy_shared_sim::is_trash_entity_id(p.parent_entity_id)));

    let Some(doc) = (!bad_envelope)
        .then(|| alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(&p))
        .flatten()
    else {
        let tip = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
            .tip;
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    };

    // Enforce SpawnTicket for every mesh node in the Prefab (fail-closed; never skip verification).
    let mesh_children = doc.mesh_children();
    if !mesh_children.is_empty()
        && (p.spawn_ticket.is_empty()
            || p.spawn_ticket.len() > alchemy_protocol::decode_limits::MAX_JWT_STRING_BYTES)
    {
        let tip = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
            .tip;
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    }

    // s-814: Prevent ownership laundering via StaticMesh components embedded in SpawnPrefab.
    // Every non-empty StaticMesh blake3 must either already exist in the room SceneStore or be
    // covered by a mesh child in the same Prefab (which undergoes SpawnTicket verification below).
    {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        let tip = led.tip;
        for comp in &doc.prefab.components {
            if comp.kind != alchemy_shared_sim::ComponentKind::StaticMesh {
                continue;
            }
            for (prop_key, value) in &comp.props {
                if *prop_key != alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI {
                    continue;
                }
                let PropValue::Bytes(raw) = value else {
                    return Ok((
                        Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
                        None,
                    ));
                };
                let Ok(uri) = core::str::from_utf8(raw.as_slice()) else {
                    return Ok((
                        Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
                        None,
                    ));
                };
                match alchemy_protocol::parse_asset_uri(uri) {
                    Ok(alchemy_protocol::AssetUriRef::Empty) => {}
                    Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) => {
                        let covered_by_prefab_ticket = mesh_children
                            .iter()
                            .any(|(_, b, _)| b.eq_ignore_ascii_case(blake3_hex));
                        if !covered_by_prefab_ticket
                            && !alchemy_shared_sim::scene_contains_blob_blake3(
                                led.store(),
                                blake3_hex,
                            )
                        {
                            return Ok((
                                Some(reject_commit(proposal, edit_reject::AUTH, tip)),
                                None,
                            ));
                        }
                    }
                    Err(_) => {
                        return Ok((
                            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
                            None,
                        ));
                    }
                }
            }
        }
    }

    // Pre-check target parent before any world HTTP call.
    if p.parent_entity_id != 0 {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        let tip = led.tip;
        if !led.contains_entity(p.parent_entity_id) {
            return Ok((
                Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
                None,
            ));
        }
        if led.soft_lease_allows(p.parent_entity_id, actor_id).is_err() {
            return Ok((
                Some(reject_soft_lease(proposal, tip, &led, p.parent_entity_id)),
                None,
            ));
        }
    }

    let mut fixed_mesh_ids: std::collections::HashMap<u32, u32> =
        std::collections::HashMap::with_capacity(mesh_children.len());
    let mut registered_world_ids: Vec<u32> = Vec::with_capacity(mesh_children.len());
    for (local_eid, blake3, trs) in &mesh_children {
        match append_room_scene_entry(
            world_url,
            room_id,
            token,
            pop_key,
            shared_scene,
            blake3,
            &p.spawn_ticket,
            trs.translation[0] + offset[0],
            trs.translation[1] + offset[1],
            trs.translation[2] + offset[2],
            trs.rotation[0],
            trs.rotation[1],
            trs.rotation[2],
            trs.rotation[3],
            trs.scale[0],
            trs.scale[1],
            trs.scale[2],
        ) {
            Ok((_scene, entry)) => {
                fixed_mesh_ids.insert(*local_eid, entry.entity_id);
                registered_world_ids.push(entry.entity_id);
            }
            Err(err) => {
                for eid in registered_world_ids.into_iter().rev() {
                    compensate_overlay_spawn_delete(
                        world_url,
                        room_id,
                        http_auth,
                        shared_scene,
                        live_edit,
                        None,
                        eid,
                    );
                }
                let tip = live_edit
                    .lock()
                    .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
                    .tip;
                return Ok((
                    Some(reject_commit(
                        proposal,
                        spawn_world_reject_reason(&err),
                        tip,
                    )),
                    None,
                ));
            }
        }
    }

    let max_eid = max_scene_entity_id(shared_scene)?;
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if p.parent_entity_id != 0 {
        let mut reject_commit_opt: Option<EditCommit> = None;
        if !led.contains_entity(p.parent_entity_id) {
            reject_commit_opt = Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip));
        } else if led.soft_lease_allows(p.parent_entity_id, actor_id).is_err() {
            reject_commit_opt = Some(reject_soft_lease(proposal, tip, &led, p.parent_entity_id));
        } else if op_blocked_by_protection_lock_locked(&OpKind::SpawnPrefab(p.clone()), &led) {
            reject_commit_opt = Some(reject_commit(proposal, edit_reject::AUTH, tip));
        }
        if let Some(rej) = reject_commit_opt {
            drop(led);
            for eid in registered_world_ids.into_iter().rev() {
                compensate_overlay_spawn_delete(
                    world_url,
                    room_id,
                    http_auth,
                    shared_scene,
                    live_edit,
                    None,
                    eid,
                );
            }
            return Ok((Some(rej), None));
        }
    }

    // s-814: Re-verify non-ticketed StaticMesh blake3 provenance under the final lock to close
    // any TOCTOU window between the pre-HTTP check and commit.
    let mut static_mesh_auth_failed = false;
    for comp in &doc.prefab.components {
        if comp.kind != alchemy_shared_sim::ComponentKind::StaticMesh {
            continue;
        }
        for (prop_key, value) in &comp.props {
            if *prop_key != alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI {
                continue;
            }
            if let PropValue::Bytes(raw) = value {
                if let Ok(uri) = core::str::from_utf8(raw.as_slice()) {
                    if let Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) =
                        alchemy_protocol::parse_asset_uri(uri)
                    {
                        let covered_by_prefab_ticket = mesh_children
                            .iter()
                            .any(|(_, b, _)| b.eq_ignore_ascii_case(blake3_hex));
                        if !covered_by_prefab_ticket
                            && !alchemy_shared_sim::scene_contains_blob_blake3(
                                led.store(),
                                blake3_hex,
                            )
                        {
                            static_mesh_auth_failed = true;
                            break;
                        }
                    }
                }
            }
        }
        if static_mesh_auth_failed {
            break;
        }
    }
    if static_mesh_auth_failed {
        drop(led);
        for eid in registered_world_ids.into_iter().rev() {
            compensate_overlay_spawn_delete(
                world_url,
                room_id,
                http_auth,
                shared_scene,
                live_edit,
                None,
                eid,
            );
        }
        return Ok((Some(reject_commit(proposal, edit_reject::AUTH, tip)), None));
    }

    let Some(plan) = led.prepare_spawn_prefab(&doc, p.parent_entity_id, &fixed_mesh_ids, max_eid)
    else {
        drop(led);
        for eid in registered_world_ids.into_iter().rev() {
            compensate_overlay_spawn_delete(
                world_url,
                room_id,
                http_auth,
                shared_scene,
                live_edit,
                None,
                eid,
            );
        }
        return Ok((Some(reject_commit(proposal, edit_reject::APPLY, tip)), None));
    };

    let old_to_new: std::collections::HashMap<u32, u32> =
        plan.remap.entity_map.iter().copied().collect();
    let poses: Vec<(u32, alchemy_shared_sim::PrefabNodeTrs)> = doc
        .poses
        .iter()
        .filter_map(|&(old_id, trs)| old_to_new.get(&old_id).map(|&new_id| (new_id, trs)))
        .collect();
    let metas: Vec<crate::live_edit::PrefabSpawnPhysicsMeta> = plan
        .nodes
        .iter()
        .map(|node| {
            let flags = node
                .props
                .iter()
                .find_map(|(k, v)| {
                    (*k == alchemy_protocol::edit_field_id::FLAGS)
                        .then_some(v)
                        .and_then(|v| match *v {
                            PropValue::U32(f) => Some(f),
                            _ => None,
                        })
                })
                .unwrap_or(0);
            let (half_extent, pk) =
                alchemy_shared_sim::legacy_compat::legacy_prefab_node_shape_from_props(&node.props);
            let is_mesh = node
                .props
                .iter()
                .any(|(k, _)| *k == alchemy_protocol::edit_field_id::BLAKE3);
            let default_color = if is_mesh {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.85, 0.85, 0.9, 1.0]
            };
            let color = node
                .props
                .iter()
                .find_map(|(k, v)| {
                    (*k == alchemy_protocol::edit_field_id::COLOR_RGBA)
                        .then_some(v)
                        .and_then(|v| match *v {
                            PropValue::F32x4(rgba) => Some(rgba),
                            _ => None,
                        })
                })
                .unwrap_or(default_color);
            crate::live_edit::PrefabSpawnPhysicsMeta {
                entity_id: node.entity_id,
                flags,
                half_extent,
                primitive_kind: pk,
                is_mesh,
                color,
            }
        })
        .collect();

    let mut commit_proposal = proposal.clone();
    let mut committed = p;
    committed.spawn_ticket.clear(); // Do not echo bearer/ticket JWT on broadcast EditCommit.
                                    // s-814: align broadcast EditSpawnPrefab StaticMesh URI bytes with canonical SceneStore form.
    for comp in &mut committed.components {
        if comp.component_kind == alchemy_shared_sim::ComponentKind::StaticMesh as u32 {
            for prop in &mut comp.props {
                if prop.prop_key == alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI {
                    if let Some(alchemy_protocol::prefab_spawn_prop::Value::BytesVal(ref mut raw)) =
                        prop.value
                    {
                        if let Some(canonical) = alchemy_protocol::decode_asset_uri(raw) {
                            *raw = canonical.into_bytes();
                        }
                    }
                }
            }
        }
    }
    committed.new_root_entity_id = plan.remap.root_entity_id;
    committed.entity_remap = plan
        .remap
        .entity_map
        .iter()
        .map(|&(old_entity_id, new_entity_id)| DuplicateEntityMapping {
            old_entity_id,
            new_entity_id,
        })
        .collect();
    committed.component_remap = plan
        .remap
        .component_map
        .iter()
        .map(
            |&(old_component_id, new_component_id)| DuplicateComponentMapping {
                old_component_id,
                new_component_id,
            },
        )
        .collect();
    commit_proposal.ops = vec![EditOp {
        op: Some(Op::SpawnPrefab(committed)),
    }];

    let _ = led.try_acquire_soft_lease(plan.remap.root_entity_id, actor_id);
    Ok((
        None,
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab {
            proposal: commit_proposal,
            plan,
            poses,
            offset,
            metas,
            registered_world_ids,
            lease_holder_actor_id: actor_id,
        })),
    ))
}

/// Apply an atomic multi-op transaction (`2..=MAX_EDIT_BATCH_OPS`) in one `scene_rev` (S13).
///
/// Any failure on any sub-op rolls back the entire ledger snapshot cleanly (`tip` unchanged).
pub(super) fn apply_batch(
    proposal: &EditProposal,
    items: Vec<BatchSubOp>,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let max_eid = max_scene_entity_id(shared_scene)?;
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let rollback = led.capture_batch_snapshot();

    let mut physics_ops: Vec<BatchPhysicsOp> = Vec::with_capacity(items.len());
    let mut committed_ops: Vec<EditOp> = Vec::with_capacity(items.len());
    let mut leased_entities: Vec<u32> = Vec::new();
    let mut reject_lease_holder: Option<u64> = None;

    let mut batch_err: Option<u32> = None;

    for item in items {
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
                        reject_lease_holder = Some(
                            led.soft_lease_of(owner)
                                .map(|l| l.holder_actor_id)
                                .unwrap_or(0),
                        );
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
                        reject_lease_holder = Some(
                            led.soft_lease_of(f.entity_id)
                                .map(|l| l.holder_actor_id)
                                .unwrap_or(0),
                        );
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
                    reject_lease_holder = Some(
                        led.soft_lease_of(r.new_parent_entity_id)
                            .map(|l| l.holder_actor_id)
                            .unwrap_or(0),
                    );
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let out = led.apply_reparent(r.child_entity_id, r.new_parent_entity_id);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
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
                    reject_lease_holder = Some(
                        led.soft_lease_of(a.entity_id)
                            .map(|l| l.holder_actor_id)
                            .unwrap_or(0),
                    );
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let out = led.apply_attach_component(a.entity_id, a.component_id, kind);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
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
                    reject_lease_holder = Some(
                        led.soft_lease_of(owner)
                            .map(|l| l.holder_actor_id)
                            .unwrap_or(0),
                    );
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let out = led.apply_detach_component(d.component_id);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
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
                    reject_lease_holder = Some(
                        led.soft_lease_of(owner)
                            .map(|l| l.holder_actor_id)
                            .unwrap_or(0),
                    );
                    batch_err = Some(edit_reject::SOFT_LEASE);
                    break;
                }
                let out = led.apply_set_component_enabled(e.component_id, e.enabled);
                if !out.is_success() {
                    batch_err = Some(edit_reject_for_apply(out));
                    break;
                }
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
                match led.note_live_despawn(eid) {
                    NoteLiveDespawn::Trashed { .. } => {
                        physics_ops.push(BatchPhysicsOp::Despawn {
                            entity_id: eid,
                            to_trash: true,
                            restore_parent,
                        });
                    }
                    NoteLiveDespawn::SessionRecycled => {
                        physics_ops.push(BatchPhysicsOp::Despawn {
                            entity_id: eid,
                            to_trash: false,
                            restore_parent,
                        });
                    }
                    NoteLiveDespawn::Failed => {
                        batch_err = Some(edit_reject::APPLY);
                        break;
                    }
                }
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
                        reject_lease_holder = Some(
                            led.soft_lease_of(c.parent_entity_id)
                                .map(|l| l.holder_actor_id)
                                .unwrap_or(0),
                        );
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
