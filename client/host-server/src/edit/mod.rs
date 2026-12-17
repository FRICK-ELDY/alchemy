//! Deterministic edit lane (`…/edit`) — Spawn/Despawn + live Reparent/SetField + Save
//! (x00b2–x00b9 / x00e0 facade / x00e2 SoftLease / x00e3 TRASH).
//!
//! Guarantees: AEAD `EditProposal` → session Ed25519 → Dual-auth / shared control rate /
//! `control_seq`; **one structural op**, or **POS_* batch** (x00f4: 1..=3 same-entity
//! unique axes in one proposal).
//! Spawn/Despawn (#305): live **session overlay CAS** (SpawnTicket on append); canonical
//! despawn stays host-local hide until Save; inbox enqueue only here; **tip + accept Commit
//! after physics/local apply in HostLoop** (inbox closed / apply fail → reject `APPLY`, tip
//! unchanged; best-effort overlay DELETE compensate on spawn inbox fail).
//! Reparent/SetField: SoftLease gate (x00e2) then quarantine then optimistic
//! [`LiveEditLedger`] → `scene_store` apply; SoftLease conflict → reject `SOFT_LEASE`
//! with `lease_holder_actor_id` (x00f3); `TRASH_ENTITY_ID` as reparent parent →
//! `NOT_FOUND` (despawn path only; x00e3); **tip + accept Commit after** FrameBridge
//! queue **and** barrier — never rewind tip; queue/barrier/inbox fail → reject `APPLY`.
//! Save (x00b7–x00b9): world packed CAS merges overlay→canonical + optional
//! pending spawns/despawns + parent/SetField; install + `force_reseal` when revision advances;
//! **tip unchanged**; accept Commit with current tip.
//!
//! Non-guarantees: arbitrary multi-op mixes; Undo UI; old inventory key removal; Spatial VCS;
//! crash durability of unsaved overlay; SoftLease ↔ physical grab;
//! **`control_seq` is committed before physics/apply** — later HostLoop `APPLY` reject
//! still leaves seq advanced (same window as inventory HTTP-era; wider now that tip waits).

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{
    sign_edit_commit, verify_edit_proposal, SigningKey, PUBLIC_KEY_LENGTH,
};
use alchemy_protocol::{
    decode_f64, edit_reject, field_value_hash, is_pos_field_id, is_transform_field_id,
    is_valid_node_name, known_field_id, primitive_kind, scene_entry_is_user_root,
    DuplicateComponentMapping, DuplicateEntityMapping, EditAttachComponent, EditCommit,
    EditCreateNode, EditDetachComponent, EditDuplicate, EditOp, EditProposal, EditReparent,
    EditRestoreFromTrash, EditSetComponentEnabled, EditSetField, EditSpawn, EditSpawnPrefab,
    Message, MAX_EDIT_BATCH_OPS, UNSET_FIELD_HASH,
};
use anyhow::{anyhow, Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use zenoh::Wait;

use crate::control_rate::SharedControlRate;
use crate::inventory_despawn::{prepare_despawn, DespawnPrepareError, ReadyDespawn};
use crate::inventory_spawn::{compensate_overlay_spawn_delete, ReadySpawn};
use alchemy_shared_sim::PropValue;

use crate::live_edit::{
    edit_reject_for_apply, BatchPhysicsOp, LiveEditLedger, NoteLiveDespawn, ReadyLiveEdit,
    SharedLiveEdit,
};
use crate::room_aead::{self, SharedRoomAead};
use crate::room_token::{
    append_room_scene_entry, install_shared_scene_if_newer, save_overlay_to_canonical, RoomScene,
    SceneDuplicatePatch, SceneFieldPatch, SceneParentPatch, SceneSaveError, SceneSavePatches,
    SceneSpawnPatch, SharedHostHttpAuth,
};
use crate::session::SessionTable;
use alchemy_shared_sim::{actor_id_from_sub, lookup_field_spec};

mod acl;
mod ops;
mod prefab_batch;
mod save;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use acl::subtree_acl_allows;
#[cfg(test)]
use acl::{op_blocked_by_protection_lock, op_blocked_by_subtree_acl};
use acl::{op_blocked_by_protection_lock_locked, op_blocked_by_subtree_acl_locked};
use ops::{
    apply_attach_component, apply_create_node, apply_despawn, apply_detach_component,
    apply_duplicate, apply_reparent, apply_restore_from_trash, apply_set_component_enabled,
    apply_set_field, apply_set_fields_pos, apply_spawn, max_scene_entity_id, spawn_payload_ok,
    spawn_world_reject_reason, validate_and_decode_set_field, validate_create_node_payload,
    MAX_DUPLICATE_OFFSET_M,
};
use prefab_batch::{apply_batch, apply_spawn_prefab};
use save::apply_save;
#[cfg(test)]
use save::save_patches_from_ledger;

enum ReadyEdit {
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

/// Subscribes to the room edit proposal lane (`…/edit`), validates AEAD/Ed25519/ACL/SoftLease,
/// dispatches edit ops, and publishes signed `EditCommit` responses.
#[allow(clippy::too_many_arguments)]
pub fn edit_listener(
    session: zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: SharedRoomAead,
    world_url: String,
    sessions: Arc<Mutex<SessionTable>>,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    live_edit: SharedLiveEdit,
    spawn_tx: Sender<ReadySpawn>,
    despawn_tx: Sender<ReadyDespawn>,
    live_tx: Sender<ReadyLiveEdit>,
    host_key: SigningKey,
    control_rate: Arc<Mutex<SharedControlRate>>,
    force_reseal: Arc<AtomicBool>,
    snapshot_cache: Arc<Mutex<alchemy_protocol::RenderFrame>>,
) -> Result<()> {
    let key = alchemy_protocol::edit_key(room_id, wire_cap);
    let room_id = room_id.to_string();
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow!("declare_subscriber edit: {e}"))?;

    thread::Builder::new()
        .name("edit-lane".into())
        .spawn(move || {
            log::info!("subscribed to {key} (x00b3 edit lane)");
            while let Ok(sample) = subscriber.recv() {
                let bytes = sample.payload().to_bytes();
                if wire_aead::check_aead_envelope_bytes(AeadKind::EditProposal, bytes.len())
                    .is_err()
                {
                    continue;
                }
                let plain = match room_aead::open_shared(
                    &room_aead,
                    &room_id,
                    AeadKind::EditProposal,
                    bytes.as_ref(),
                ) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                match process_proposal(
                    &plain,
                    &room_id,
                    &world_url,
                    &sessions,
                    &http_auth,
                    &shared_scene,
                    &live_edit,
                    &control_rate,
                    &force_reseal,
                    &snapshot_cache,
                ) {
                    Ok((None, Some(ReadyEdit::Spawn { mut ready, proposal }))) => {
                        // Tip/Commit deferred to HostLoop after physics-ok.
                        let entity_id = ready.entry.entity_id;
                        ready.edit_proposal = Some(proposal.clone());
                        if spawn_tx.send(ready).is_err() {
                            compensate_overlay_spawn_delete(
                                &world_url,
                                &room_id,
                                &http_auth,
                                &shared_scene,
                                &live_edit,
                                None,
                                entity_id,
                            );
                            let tip = match live_edit.lock() {
                                Ok(g) => g.tip,
                                Err(_) => {
                                    log::error!(
                                        "LiveEditLedger poisoned on spawn inbox closed; aborting host"
                                    );
                                    std::process::exit(78);
                                }
                            };
                            publish_commit(
                                &session,
                                &key,
                                &room_aead,
                                &room_id,
                                &host_key,
                                reject_commit(&proposal, edit_reject::APPLY, tip),
                            );
                            log::warn!(
                                "edit spawn inbox closed (reject APPLY + overlay compensate DELETE; tip unchanged)"
                            );
                        }
                    }
                    Ok((None, Some(ReadyEdit::Despawn { mut ready, proposal }))) => {
                        // Tip/Commit deferred to HostLoop after apply-ok (#305 overlay/canonical).
                        ready.edit_proposal = Some(proposal.clone());
                        if despawn_tx.send(ready).is_err() {
                            let tip = match live_edit.lock() {
                                Ok(g) => g.tip,
                                Err(_) => {
                                    log::error!(
                                        "LiveEditLedger poisoned on despawn inbox closed; aborting host"
                                    );
                                    std::process::exit(78);
                                }
                            };
                            publish_commit(
                                &session,
                                &key,
                                &room_aead,
                                &room_id,
                                &host_key,
                                reject_commit(&proposal, edit_reject::APPLY, tip),
                            );
                            log::warn!(
                                "edit despawn inbox closed (reject APPLY; tip unchanged)"
                            );
                        }
                    }
                    Ok((None, Some(ReadyEdit::Live(ready)))) => {
                        // Accept Commit is published by HostLoop after barrier — tip stays put.
                        if live_tx.send(ready.clone()).is_err() {
                            if let ReadyLiveEdit::SpawnPrefab {
                                registered_world_ids,
                                ..
                            } = &ready
                            {
                                for &eid in registered_world_ids.iter().rev() {
                                    compensate_overlay_spawn_delete(
                                        &world_url,
                                        &room_id,
                                        &http_auth,
                                        &shared_scene,
                                        &live_edit,
                                        None,
                                        eid,
                                    );
                                }
                            }
                            let tip = match live_edit.lock() {
                                Ok(mut led) => {
                                    // Tip unchanged + reject APPLY even if compensating apply fails.
                                    if !led.rollback_mirrors(&ready) {
                                        log::warn!(
                                            "live inbox closed: rollback_mirrors failed op_id={}; tip unchanged, reject still published",
                                            ready.proposal().op_id
                                        );
                                    }
                                    led.tip
                                }
                                Err(_) => {
                                    log::error!(
                                        "LiveEditLedger poisoned on live inbox closed; aborting host"
                                    );
                                    std::process::exit(78);
                                }
                            };
                            publish_commit(
                                &session,
                                &key,
                                &room_aead,
                                &room_id,
                                &host_key,
                                reject_commit(ready.proposal(), edit_reject::APPLY, tip),
                            );
                            log::warn!(
                                "edit accept: live inbox closed (rolled back mirrors + reject APPLY)"
                            );
                        }
                    }
                    Ok((Some(commit), None)) => {
                        publish_commit(
                            &session,
                            &key,
                            &room_aead,
                            &room_id,
                            &host_key,
                            commit,
                        );
                    }
                    Ok((None, None)) => {
                        log::warn!("edit proposal produced empty outcome");
                    }
                    Ok((Some(_), Some(ReadyEdit::Live(_)))) => {
                        log::warn!("edit live accept must not carry Commit before barrier");
                    }
                    Ok((Some(_), Some(ReadyEdit::Spawn { .. } | ReadyEdit::Despawn { .. }))) => {
                        log::warn!(
                            "edit spawn/despawn must not pre-build Commit before HostLoop apply"
                        );
                    }
                    Err(err) => {
                        log::warn!("edit proposal dropped without EditCommit: {err:#}");
                    }
                }
            }
        })
        .context("spawn edit-lane thread")?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn process_proposal(
    plain: &[u8],
    room_id: &str,
    world_url: &str,
    sessions: &Arc<Mutex<SessionTable>>,
    http_auth: &SharedHostHttpAuth,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    control_rate: &Arc<Mutex<SharedControlRate>>,
    force_reseal: &AtomicBool,
    snapshot_cache: &Arc<Mutex<alchemy_protocol::RenderFrame>>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let proposal = EditProposal::decode(plain).context("EditProposal decode")?;
    let reject_rev = {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        led.tip
    };
    if proposal.room_id != room_id {
        return Ok((
            Some(reject_commit(&proposal, edit_reject::PAYLOAD, reject_rev)),
            None,
        ));
    }
    if proposal.session_pub.len() != PUBLIC_KEY_LENGTH {
        return Ok((
            Some(reject_commit(&proposal, edit_reject::PAYLOAD, reject_rev)),
            None,
        ));
    }
    if verify_edit_proposal(&proposal).is_err() {
        return Ok((
            Some(reject_commit(&proposal, edit_reject::SIG, reject_rev)),
            None,
        ));
    }
    let op = match classify_ops(&proposal) {
        Ok(op) => op,
        Err(reason) => {
            return Ok((Some(reject_commit(&proposal, reason, reject_rev)), None));
        }
    };

    let auth = match http_auth.snapshot() {
        Ok(a) => a,
        Err(_) => {
            return Ok((
                Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
                None,
            ));
        }
    };
    let owner_sub = shared_scene
        .read()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?
        .owner_sub
        .clone();
    {
        let table = sessions
            .lock()
            .map_err(|_| anyhow!("SessionTable poisoned"))?;
        if table
            .evaluate_edit_control(
                &proposal.session_pub,
                proposal.control_seq,
                &auth.sub,
                owner_sub.as_deref(),
            )
            .is_err()
        {
            return Ok((
                Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
                None,
            ));
        }
    }
    {
        let mut rate = control_rate
            .lock()
            .map_err(|_| anyhow!("SharedControlRate poisoned"))?;
        if !rate.allow() {
            return Ok((
                Some(reject_commit(&proposal, edit_reject::RATE, reject_rev)),
                None,
            ));
        }
    }
    let (actor_id, editor_sub, auth_level) = {
        let mut table = sessions
            .lock()
            .map_err(|_| anyhow!("SessionTable poisoned"))?;
        let Ok(level) = table.commit_edit_control(
            &proposal.session_pub,
            proposal.control_seq,
            &auth.sub,
            owner_sub.as_deref(),
        ) else {
            if let Ok(mut rate) = control_rate.lock() {
                rate.refund();
            }
            return Ok((
                Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
                None,
            ));
        };
        // SoftLease holder from Room Token `sub` (RBAC already bound this pub).
        let Some(sub) = table.sub_for_pub(&proposal.session_pub) else {
            return Ok((
                Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
                None,
            ));
        };
        (actor_id_from_sub(sub), sub.to_string(), level)
    };

    // S9 / S22: Enforce entity protection lock (`SCENE_FLAG_LOCKED`) and subtree partial ACL
    // (`EDIT_SCOPE_OWNER_SUB`) under a single ledger lock for non-privileged Co-Editors.
    if auth_level != crate::session::EditAuthLevel::Privileged {
        let blocked = {
            let led = live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
            op_blocked_by_protection_lock_locked(&op, &led)
                || op_blocked_by_subtree_acl_locked(&op, &led, &editor_sub)
        };
        if blocked {
            return Ok((
                Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
                None,
            ));
        }
    }

    match op {
        OpKind::Spawn(spawn) => apply_spawn(
            &proposal,
            &spawn,
            room_id,
            world_url,
            &auth.token,
            &auth.pop_key,
            shared_scene,
            live_edit,
        ),
        OpKind::Despawn(entity_id) => apply_despawn(
            &proposal,
            entity_id,
            room_id,
            world_url,
            &auth.token,
            &auth.pop_key,
            shared_scene,
            live_edit,
            actor_id,
        ),
        OpKind::Reparent(r) => apply_reparent(&proposal, r, live_edit, actor_id),
        OpKind::SetField(f) => apply_set_field(&proposal, f, live_edit, actor_id),
        OpKind::SetFieldsPos(fields) => {
            apply_set_fields_pos(&proposal, fields, live_edit, actor_id)
        }
        OpKind::Save => apply_save(
            &proposal,
            room_id,
            world_url,
            &auth.token,
            &auth.pop_key,
            shared_scene,
            live_edit,
            force_reseal,
            snapshot_cache,
        ),
        OpKind::AttachComponent(a) => apply_attach_component(&proposal, a, live_edit, actor_id),
        OpKind::DetachComponent(d) => apply_detach_component(&proposal, d, live_edit, actor_id),
        OpKind::SetComponentEnabled(e) => {
            apply_set_component_enabled(&proposal, e, live_edit, actor_id)
        }
        OpKind::Duplicate(d) => apply_duplicate(&proposal, d, shared_scene, live_edit, actor_id),
        OpKind::CreateNode(c) => apply_create_node(&proposal, c, shared_scene, live_edit, actor_id),
        OpKind::RestoreFromTrash(r) => apply_restore_from_trash(&proposal, r, live_edit, actor_id),
        OpKind::SpawnPrefab(p) => apply_spawn_prefab(
            &proposal,
            p,
            room_id,
            world_url,
            &auth.token,
            &auth.pop_key,
            http_auth,
            shared_scene,
            live_edit,
            actor_id,
        ),
        OpKind::Batch(items) => apply_batch(&proposal, items, shared_scene, live_edit, actor_id),
    }
}

enum BatchSubOp {
    SetField(EditSetField),
    Reparent(EditReparent),
    AttachComponent(EditAttachComponent),
    DetachComponent(EditDetachComponent),
    SetComponentEnabled(EditSetComponentEnabled),
    Despawn(u32),
    CreateNode(EditCreateNode),
}

enum OpKind {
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
fn classify_ops(proposal: &EditProposal) -> Result<OpKind, u32> {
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

fn reject_commit(proposal: &EditProposal, reason: u32, scene_rev: u64) -> EditCommit {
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
fn reject_soft_lease_with_holder(
    proposal: &EditProposal,
    scene_rev: u64,
    holder_actor_id: u64,
) -> EditCommit {
    let mut commit = reject_commit(proposal, edit_reject::SOFT_LEASE, scene_rev);
    commit.lease_holder_actor_id = holder_actor_id;
    commit
}

/// SoftLease conflict Commit with current holder (x00f3 / S14 ancestor-aware).
fn reject_soft_lease(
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

fn accept_commit(proposal: &EditProposal, scene_rev: u64) -> EditCommit {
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

fn publish_commit(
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
