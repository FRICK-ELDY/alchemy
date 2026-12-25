//! Atomic Prefab subtree spawn (`apply_spawn_prefab`).
//!
//! Guarantees: enforces SpawnTicket for every mesh node and StaticMesh URI provenance before
//! and after world overlay append; compensates registered world entries on failure.
//! Non-guarantees: Save persistence or cross-proposal transactions.

use super::acl::op_blocked_by_protection_lock_locked;
use super::commit::{reject_commit, reject_soft_lease, OpKind, ReadyEdit};
use super::ops::{max_scene_entity_id, spawn_world_reject_reason, MAX_DUPLICATE_OFFSET_M};
use super::prefab_assets::validate_prefab_asset_uris;
use crate::inventory_spawn::compensate_overlay_spawn_delete;
use crate::live_edit::{ReadyLiveEdit, SharedLiveEdit};
use crate::room_token::{append_room_scene_entry, RoomScene, SharedHostHttpAuth};
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{
    edit_reject, scene_entry_is_user_root, DuplicateComponentMapping, DuplicateEntityMapping,
    EditCommit, EditOp, EditProposal, EditSpawnPrefab,
};
use alchemy_shared_sim::PropValue;
use anyhow::{anyhow, Result};
use std::sync::{Arc, RwLock};

#[cfg(test)]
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
    apply_spawn_prefab_with_author(
        proposal,
        p,
        room_id,
        world_url,
        token,
        pop_key,
        http_auth,
        shared_scene,
        live_edit,
        actor_id,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_spawn_prefab_with_author(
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
    author: Option<&crate::live_edit::LogicAuthor>,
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

    // s-814 / s-1042 / s-1102 / s-1148: Prevent ownership laundering via StaticMesh / Texture2D /
    // AvatarRoot components embedded in SpawnPrefab. Standalone Texture2D / AvatarRoot blobs
    // require a matching SpawnTicket (for AvatarRoot, also bound to `editor_sub`).
    let editor_sub_for_uri = author.map(|a| a.editor_sub.as_str()).unwrap_or("");
    {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        if let Err(reason) = validate_prefab_asset_uris(
            &doc.prefab.components,
            &mesh_children,
            led.store(),
            &led.pending_asset_tickets,
            room_id,
            editor_sub_for_uri,
            &p.spawn_ticket,
        ) {
            return Ok((Some(reject_commit(proposal, reason, led.tip)), None));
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

    // s-814 / s-1042 / s-1102 / s-1148: Re-verify StaticMesh / Texture2D / AvatarRoot blake3
    // provenance under the final lock to close any TOCTOU window between pre-HTTP check and commit.
    let standalone_texture_blake3s = match validate_prefab_asset_uris(
        &doc.prefab.components,
        &mesh_children,
        led.store(),
        &led.pending_asset_tickets,
        room_id,
        editor_sub_for_uri,
        &p.spawn_ticket,
    ) {
        Ok(list) => list,
        Err(reason) => {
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
            return Ok((Some(reject_commit(proposal, reason, tip)), None));
        }
    };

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
    let parent_entity_id = p.parent_entity_id;
    let standalone_ticket = p.spawn_ticket.clone();
    let mut committed = p;
    committed.spawn_ticket.clear(); // Do not echo bearer/ticket JWT on broadcast EditCommit.
                                    // s-814 / s-1042 / s-1148: align broadcast EditSpawnPrefab StaticMesh / Texture2D / AvatarRoot
                                    // URI bytes with canonical SceneStore form.
    for comp in &mut committed.components {
        let expected_uri_field =
            if comp.component_kind == alchemy_shared_sim::ComponentKind::StaticMesh as u32 {
                alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI
            } else if comp.component_kind == alchemy_shared_sim::ComponentKind::Texture2D as u32 {
                alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI
            } else if comp.component_kind == alchemy_shared_sim::ComponentKind::AvatarRoot as u32 {
                alchemy_protocol::edit_field_id::AVATAR_ASSET_URI
            } else {
                continue;
            };
        for prop in &mut comp.props {
            if prop.prop_key == expected_uri_field {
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

    let logic_author_undo = super::acl::record_logic_author_for_remap(
        &mut led,
        parent_entity_id,
        &plan.remap.entity_map,
        author,
        true,
    );
    let mut asset_ticket_undo = Vec::with_capacity(standalone_texture_blake3s.len());
    for b3 in standalone_texture_blake3s {
        let prev = led.note_pending_asset_ticket(&b3, standalone_ticket.clone());
        asset_ticket_undo.push((b3, prev));
    }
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
            asset_ticket_undo,
            lease_holder_actor_id: actor_id,
            logic_author_undo,
        })),
    ))
}
