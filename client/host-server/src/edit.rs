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
    known_field_id, scene_entry_is_user_root, DuplicateComponentMapping, DuplicateEntityMapping,
    EditAttachComponent, EditCommit, EditDetachComponent, EditDuplicate, EditOp, EditProposal,
    EditReparent, EditSetComponentEnabled, EditSetField, EditSpawn, Message, UNSET_FIELD_HASH,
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

use crate::live_edit::{edit_reject_for_apply, LiveEditLedger, ReadyLiveEdit, SharedLiveEdit};
use crate::room_aead::{self, SharedRoomAead};
use crate::room_token::{
    append_room_scene_entry, install_shared_scene_if_newer, save_overlay_to_canonical, RoomScene,
    SceneDuplicatePatch, SceneFieldPatch, SceneParentPatch, SceneSaveError, SceneSavePatches,
    SceneSpawnPatch, SharedHostHttpAuth,
};
use crate::session::SessionTable;
use alchemy_shared_sim::{actor_id_from_sub, lookup_field_spec};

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
    let (actor_id, auth_level) = {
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
        (actor_id_from_sub(sub), level)
    };

    // S9: Enforce entity protection lock (`SCENE_FLAG_LOCKED`) for non-privileged Co-Editors.
    if auth_level != crate::session::EditAuthLevel::Privileged
        && op_blocked_by_protection_lock(&op, live_edit)?
    {
        return Ok((
            Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
            None,
        ));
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
    }
}

/// True when a non-privileged Co-Editor op targets a `SCENE_FLAG_LOCKED` entity
/// or attempts a privileged-only action (Save / toggling `SCENE_FLAG_LOCKED` · S9).
fn op_blocked_by_protection_lock(op: &OpKind, live_edit: &SharedLiveEdit) -> Result<bool> {
    let led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let is_locked = |eid: u32| -> bool {
        led.flags_of(eid)
            .is_some_and(alchemy_protocol::scene_entry_locked)
    };
    let blocked = match op {
        OpKind::Spawn(_) => false,
        OpKind::Save => true,
        OpKind::Despawn(eid) => is_locked(*eid),
        OpKind::Reparent(r) => {
            let cur_parent = led.parent_of(r.child_entity_id);
            is_locked(r.child_entity_id)
                || (cur_parent != 0 && is_locked(cur_parent))
                || (r.new_parent_entity_id != 0 && is_locked(r.new_parent_entity_id))
        }
        OpKind::SetFieldsPos(fs) => fs.iter().any(|f| is_locked(f.entity_id)),
        OpKind::AttachComponent(a) => is_locked(a.entity_id),
        OpKind::DetachComponent(d) => led
            .component_owner_and_kind(d.component_id)
            .is_some_and(|(owner, _)| is_locked(owner)),
        OpKind::SetComponentEnabled(e) => led
            .component_owner_and_kind(e.component_id)
            .is_some_and(|(owner, _)| is_locked(owner)),
        OpKind::Duplicate(d) => {
            let parent = led.parent_of(d.source_entity_id);
            led.subtree_has_locked(d.source_entity_id) || (parent != 0 && is_locked(parent))
        }
        OpKind::SetField(f) => {
            let target_eid = if f.component_id > 0 {
                led.component_owner_and_kind(f.component_id)
                    .map(|(owner, _)| owner)
                    .unwrap_or(f.entity_id)
            } else {
                f.entity_id
            };
            if is_locked(target_eid) {
                true
            } else if f.component_id == 0 && f.field_id == alchemy_protocol::edit_field_id::FLAGS {
                alchemy_protocol::decode_flags(&f.value)
                    .is_some_and(alchemy_protocol::scene_entry_locked)
            } else {
                false
            }
        }
    };
    Ok(blocked)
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
}

/// Classify proposal ops: single structural op, or POS_* batch (x00f4).
fn classify_ops(proposal: &EditProposal) -> Result<OpKind, u32> {
    let n = proposal.ops.len();
    if n == 0 || n > 3 {
        return Err(edit_reject::OPS_COUNT);
    }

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
        return validate_pos_batch(pos_batch);
    }
    if n != 1 {
        return Err(edit_reject::OPS_COUNT);
    }
    match proposal.ops[0].op.as_ref() {
        Some(Op::Spawn(s)) => {
            if !spawn_payload_ok(s) {
                return Err(edit_reject::PAYLOAD);
            }
            Ok(OpKind::Spawn(s.clone()))
        }
        Some(Op::Despawn(d)) => Ok(OpKind::Despawn(d.entity_id)),
        Some(Op::Reparent(r)) => Ok(OpKind::Reparent(*r)),
        Some(Op::SetField(f)) => {
            // POS already handled above; remaining SetField is FLAGS/COLOR/BLAKE3.
            Ok(OpKind::SetField(f.clone()))
        }
        Some(Op::Save(_)) => Ok(OpKind::Save),
        Some(Op::AttachComponent(a)) => Ok(OpKind::AttachComponent(*a)),
        Some(Op::DetachComponent(d)) => Ok(OpKind::DetachComponent(*d)),
        Some(Op::SetComponentEnabled(e)) => Ok(OpKind::SetComponentEnabled(*e)),
        Some(Op::Duplicate(d)) => Ok(OpKind::Duplicate(d.clone())),
        None => Err(edit_reject::OP_UNSUPPORTED),
    }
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

fn is_blake3_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn spawn_payload_ok(spawn: &EditSpawn) -> bool {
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
fn apply_spawn(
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
fn spawn_world_reject_reason(err: &anyhow::Error) -> u32 {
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
fn apply_despawn(
    proposal: &EditProposal,
    entity_id: u32,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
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
            let tip = live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
                .tip;
            Ok((
                Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
                None,
            ))
        }
        Err(DespawnPrepareError::Other(err)) => {
            log::warn!("EditDespawn world delete failed: {err:#}");
            let tip = live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
                .tip;
            Ok((Some(reject_commit(proposal, edit_reject::WORLD, tip)), None))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_save(
    proposal: &EditProposal,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    force_reseal: &AtomicBool,
    snapshot_cache: &Arc<Mutex<alchemy_protocol::RenderFrame>>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let live_poses: std::collections::HashMap<u32, alchemy_protocol::Entity> = snapshot_cache
        .lock()
        .map_err(|_| anyhow!("snapshot_cache Mutex poisoned"))?
        .upserts
        .iter()
        .map(|e| (e.id, e.clone()))
        .collect();
    let (tip, patches, saved_overlays) = {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        // S12: refuse Save while an EditDuplicate is still awaiting HostLoop physics barrier
        // so we never persist rolled-back duplicates or stale source poses.
        if led.has_in_flight_duplicates() {
            return Ok((
                Some(reject_commit(proposal, edit_reject::SAVE_CONFLICT, led.tip)),
                None,
            ));
        }
        let scene = shared_scene
            .read()
            .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
        let overlays: Vec<u32> = led.overlay_entity_ids.iter().copied().collect();
        (
            led.tip,
            save_patches_from_ledger(&led, &scene, &live_poses),
            overlays,
        )
    };
    match save_overlay_to_canonical(world_url, room_id, token, pop_key, shared_scene, &patches) {
        Ok(scene) => {
            // Packed revision may advance while composed entries stay equal (overlay→canon).
            if install_shared_scene_if_newer(shared_scene, scene)? {
                force_reseal.store(true, Ordering::SeqCst);
            }
            if let Ok(mut led) = live_edit.lock() {
                led.clear_save_pending_matching(&patches, &saved_overlays);
            }
            // Live tip is independent of packed world revision (x00b7).
            Ok((Some(accept_commit(proposal, tip)), None))
        }
        Err(SceneSaveError::Forbidden) => Ok((
            Some(reject_commit(proposal, edit_reject::SAVE_FORBIDDEN, tip)),
            None,
        )),
        Err(SceneSaveError::Conflict) => Ok((
            Some(reject_commit(proposal, edit_reject::SAVE_CONFLICT, tip)),
            None,
        )),
        Err(SceneSaveError::ParentCycle) => {
            Ok((Some(reject_commit(proposal, edit_reject::CYCLE, tip)), None))
        }
        Err(SceneSaveError::InvalidEntry) | Err(SceneSaveError::DuplicateBlake3) => Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        )),
        Err(SceneSaveError::Other(_)) => {
            Ok((Some(reject_commit(proposal, edit_reject::WORLD, tip)), None))
        }
    }
}

/// Diff live ledger against shared scene so empty Save stays idempotent (x00b8 / x00b9 / S12).
/// Overlay CAS spawns are **not** listed in `spawns` (merged via overlay→canonical).
/// Session-local `EditDuplicate` clones are emitted in parent-before-child order under
/// `duplicates` with their canonical `source_entity_id` and latest physics poses.
fn save_patches_from_ledger(
    led: &crate::live_edit::LiveEditLedger,
    scene: &RoomScene,
    live_poses: &std::collections::HashMap<u32, alchemy_protocol::Entity>,
) -> SceneSavePatches {
    let mut by_id: std::collections::HashMap<u32, &alchemy_protocol::SceneEntry> =
        std::collections::HashMap::with_capacity(scene.entries.len());
    for e in &scene.entries {
        by_id.insert(e.entity_id, e);
    }

    let mut parents = Vec::new();
    let mut fields = Vec::new();
    let mut spawns = Vec::new();
    let mut duplicates = Vec::new();

    for pending in led.pending_spawns.values() {
        let eid = pending.entry.entity_id;
        let mut entry = pending.entry.clone();
        // S12: reflect latest physics pose/rot/scale on pending spawns (including promoted duplicates).
        if let Some(p) = live_poses.get(&eid) {
            entry.x = p.x;
            entry.y = p.y;
            entry.z = p.z;
            entry.qx = p.qx;
            entry.qy = p.qy;
            entry.qz = p.qz;
            entry.qw = p.qw;
            if p.sx > 0.0 && p.sx.is_finite() {
                entry.sx = p.sx;
            }
            if p.sy > 0.0 && p.sy.is_finite() {
                entry.sy = p.sy;
            }
            if p.sz > 0.0 && p.sz.is_finite() {
                entry.sz = p.sz;
            }
        }
        let live_parent = led.parent_of(eid);
        // `spawns` apply before `duplicates` on world-server; if a pending spawn is
        // parented under a session duplicate, set spawn parent=0 and defer link to `parents`.
        if led.is_session_duplicate(live_parent) {
            entry.parent_entity_id = 0;
            parents.push(SceneParentPatch {
                entity_id: eid,
                parent_entity_id: live_parent,
            });
        } else {
            entry.parent_entity_id = live_parent;
        }
        if let Some(flags) = led.flags_of(eid) {
            entry.flags = flags;
        }
        if let Some(color) = led.color_of(eid) {
            entry.r = color[0];
            entry.g = color[1];
            entry.b = color[2];
            entry.a = color[3];
        }
        if let Some(bytes) = led.blake3_bytes(eid) {
            if let Ok(hex) = std::str::from_utf8(bytes) {
                entry.blake3 = hex.to_owned();
            }
        }
        spawns.push(SceneSpawnPatch {
            entry,
            spawn_ticket: pending.spawn_ticket.clone(),
        });
    }

    // S12: emit live session duplicates in parent-before-child topological order.
    let mut dup_ids: Vec<u32> = led
        .session_duplicates
        .keys()
        .copied()
        .filter(|&eid| led.contains_entity(eid))
        .collect();
    dup_ids.sort_unstable();
    let dup_set: std::collections::HashSet<u32> = dup_ids.iter().copied().collect();
    let mut ordered_dups = Vec::with_capacity(dup_ids.len());
    let mut emitted = std::collections::HashSet::with_capacity(dup_ids.len());
    let mut remaining = dup_ids;
    while !remaining.is_empty() {
        let mut next_remaining = Vec::new();
        let mut progress = false;
        for eid in remaining {
            let parent = led.parent_of(eid);
            if parent == 0 || !dup_set.contains(&parent) || emitted.contains(&parent) {
                emitted.insert(eid);
                ordered_dups.push(eid);
                progress = true;
            } else {
                next_remaining.push(eid);
            }
        }
        if !progress {
            ordered_dups.extend(next_remaining);
            break;
        }
        remaining = next_remaining;
    }

    for eid in ordered_dups {
        let Some(source_entity_id) = led.duplicate_source_of(eid) else {
            continue;
        };
        let src_entry = by_id.get(&source_entity_id).copied();
        let live_pose = live_poses
            .get(&eid)
            .or_else(|| led.duplicate_committed_pose(eid));
        let (x, y, z, qx, qy, qz, qw, sx, sy, sz) = if let Some(p) = live_pose {
            (
                p.x,
                p.y,
                p.z,
                p.qx,
                p.qy,
                p.qz,
                p.qw,
                if p.sx > 0.0 && p.sx.is_finite() {
                    p.sx
                } else {
                    1.0
                },
                if p.sy > 0.0 && p.sy.is_finite() {
                    p.sy
                } else {
                    1.0
                },
                if p.sz > 0.0 && p.sz.is_finite() {
                    p.sz
                } else {
                    1.0
                },
            )
        } else if let Some(s) = src_entry {
            let [qx, qy, qz, qw] = alchemy_protocol::scene_entry_quat_xyzw(s);
            let [sx, sy, sz] = alchemy_protocol::scene_entry_scale(s);
            (s.x, s.y, s.z, qx, qy, qz, qw, sx, sy, sz)
        } else {
            (0.0, 1.5, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0)
        };
        let blake3 = led
            .blake3_bytes(eid)
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_owned)
            .unwrap_or_default();
        let half_extent = if !blake3.is_empty() {
            0.0
        } else {
            let store_he = led.half_extent_of(eid);
            if store_he > 0.0 {
                store_he
            } else {
                src_entry.map(|s| s.half_extent).unwrap_or(0.0)
            }
        };
        let color = led.color_of(eid).unwrap_or([0.85, 0.85, 0.9, 1.0]);
        let flags = led.flags_of(eid).unwrap_or(0);
        let parent_entity_id = led.parent_of(eid);
        duplicates.push(SceneDuplicatePatch {
            entry: alchemy_protocol::SceneEntry {
                entity_id: eid,
                blake3,
                x,
                y,
                z,
                half_extent,
                flags,
                r: color[0],
                g: color[1],
                b: color[2],
                a: color[3],
                qx,
                qy,
                qz,
                qw,
                sx,
                sy,
                sz,
                parent_entity_id,
            },
            source_entity_id,
        });
    }

    for &eid in led.entity_ids() {
        // Pending spawns and session duplicates carry full entries in `spawns` / `duplicates`.
        if led.pending_spawns.contains_key(&eid) || led.is_session_duplicate(eid) {
            continue;
        }
        // Trashed rows stay in sparse until GC/Save clear — not live Save diffs
        // (canonical delete is `pending_despawns` / x00e3).
        if !led.contains_entity(eid) {
            continue;
        }
        let canon = by_id.get(&eid);
        let live_parent = led.parent_of(eid);
        let canon_parent = canon.map(|e| e.parent_entity_id).unwrap_or(0);
        if live_parent != canon_parent {
            parents.push(SceneParentPatch {
                entity_id: eid,
                parent_entity_id: live_parent,
            });
        }

        let mut field = SceneFieldPatch {
            entity_id: eid,
            flags: None,
            r: None,
            g: None,
            b: None,
            a: None,
            blake3: None,
        };
        let mut dirty = false;

        if let Some(live_flags) = led.flags_of(eid) {
            let canon_flags = canon.map(|e| e.flags).unwrap_or(0);
            if live_flags != canon_flags {
                field.flags = Some(live_flags);
                dirty = true;
            }
        }
        if let Some(live_color) = led.color_of(eid) {
            let (cr, cg, cb, ca) = match canon {
                Some(e) => (e.r, e.g, e.b, if e.a == 0.0 { 1.0 } else { e.a }),
                None => (0.0, 0.0, 0.0, 1.0),
            };
            if live_color != [cr, cg, cb, ca] {
                field.r = Some(live_color[0]);
                field.g = Some(live_color[1]);
                field.b = Some(live_color[2]);
                field.a = Some(live_color[3]);
                dirty = true;
            }
        }
        if let Some(bytes) = led.blake3_bytes(eid) {
            if let Ok(live_blake3) = std::str::from_utf8(bytes) {
                let canon_blake3 = canon.map(|e| e.blake3.as_str()).unwrap_or("");
                if live_blake3 != canon_blake3 {
                    field.blake3 = Some(live_blake3.to_owned());
                    dirty = true;
                }
            }
        }

        if dirty {
            fields.push(field);
        }
    }

    let mut despawns: Vec<u32> = led.pending_despawns.iter().copied().collect();
    despawns.sort_unstable();

    // S12: include components owned by duplicated entities now that duplicates persist in Save.
    let live_components = led.export_component_records();
    let components = if live_components == scene.components {
        None
    } else {
        Some(live_components)
    };

    SceneSavePatches {
        parents,
        fields,
        spawns,
        duplicates,
        despawns,
        components,
    }
}

fn apply_reparent(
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
    if led.soft_lease_allows(r.child_entity_id, actor_id).is_err() {
        return Ok((
            Some(reject_soft_lease(proposal, tip, &led, r.child_entity_id)),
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

fn apply_set_field(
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
    if !known_field_id(f.field_id) {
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
fn validate_and_decode_set_field(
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

/// Inspector world-position SetField batch (x00f2 / x00f4). SoftLease once; Epoch hash at queue.
fn apply_set_fields_pos(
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
    if led.soft_lease_allows(entity_id, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, led, entity_id)), None));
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
    }
}

/// SoftLease conflict Commit with current holder (x00f3).
fn reject_soft_lease(
    proposal: &EditProposal,
    scene_rev: u64,
    led: &LiveEditLedger,
    entity_id: u32,
) -> EditCommit {
    let mut commit = reject_commit(proposal, edit_reject::SOFT_LEASE, scene_rev);
    commit.lease_holder_actor_id = led
        .soft_lease_of(entity_id)
        .map(|l| l.holder_actor_id)
        .unwrap_or(0);
    commit
}

fn apply_attach_component(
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
    led.tip = led.tip.saturating_add(1);
    let mut commit = accept_commit(proposal, led.tip);
    commit.lease_holder_actor_id = actor_id;
    Ok((Some(commit), None))
}

fn apply_detach_component(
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
    led.tip = led.tip.saturating_add(1);
    let mut commit = accept_commit(proposal, led.tip);
    commit.lease_holder_actor_id = actor_id;
    Ok((Some(commit), None))
}

fn apply_set_component_enabled(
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
    led.tip = led.tip.saturating_add(1);
    let mut commit = accept_commit(proposal, led.tip);
    commit.lease_holder_actor_id = actor_id;
    Ok((Some(commit), None))
}

const MAX_DUPLICATE_OFFSET_M: f64 = 100.0;

fn apply_duplicate(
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

fn apply_set_component_field(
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
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let outcome = led.apply_set_component_field(f.component_id, f.field_id, prop);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    let _ = led.try_acquire_soft_lease(owner, actor_id);
    led.tip = led.tip.saturating_add(1);
    let mut commit = accept_commit(proposal, led.tip);
    commit.lease_holder_actor_id = actor_id;
    Ok((Some(commit), None))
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
    sign_edit_commit(host_key, &mut commit);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_edit::new_shared_live_edit;
    use alchemy_protocol::wire_crypto::{
        generate_signing_key, public_key_bytes, sign_edit_proposal,
    };
    use alchemy_protocol::{edit_op::Op, EditDespawn, EditOp, EditSpawn};

    #[test]
    fn spawn_world_reject_reason_maps_403_409() {
        assert_eq!(
            spawn_world_reject_reason(&anyhow!(
                "overlay append failed status=403 body=spawn_ticket_invalid"
            )),
            edit_reject::AUTH
        );
        assert_eq!(
            spawn_world_reject_reason(&anyhow!("overlay append failed status=409 body=other")),
            edit_reject::STALE_PRECONDITION
        );
        assert_eq!(
            spawn_world_reject_reason(&anyhow!("scene_writer_forbidden")),
            edit_reject::AUTH
        );
        assert_eq!(
            spawn_world_reject_reason(&anyhow!("scene append CAS exhausted after 3 attempts")),
            edit_reject::STALE_PRECONDITION
        );
        assert_eq!(
            spawn_world_reject_reason(&anyhow!(
                "overlay append request failed: connection refused"
            )),
            edit_reject::WORLD
        );
    }

    #[test]
    fn reject_commit_preserves_op_id() {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&generate_signing_key()),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 99,
            ops: vec![EditOp {
                op: Some(Op::Despawn(EditDespawn { entity_id: 3 })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&generate_signing_key(), &mut p);
        let c = reject_commit(&p, edit_reject::OPS_COUNT, 5);
        assert!(!c.accepted);
        assert_eq!(c.op_id, 99);
        assert_eq!(c.scene_rev, 5);
        assert_eq!(c.reject_reason, edit_reject::OPS_COUNT);
    }

    #[test]
    fn accept_commit_uses_live_tip() {
        let key = generate_signing_key();
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 10,
            op_id: 1,
            ops: vec![],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        let c = accept_commit(&p, 42);
        assert!(c.accepted);
        assert_eq!(c.scene_rev, 42);
    }

    #[test]
    fn concurrent_reparent_same_child_one_wins() {
        let live = new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
            assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
            assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        }
        let key = generate_signing_key();
        let mut p1 = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![EditOp {
                op: Some(Op::Reparent(EditReparent {
                    child_entity_id: 10,
                    expected_parent_entity_id: 1,
                    new_parent_entity_id: 2,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p1);
        let r = EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 2,
        };
        let actor = actor_id_from_sub("alice");
        let (c1, ready) = apply_reparent(&p1, r, &live, actor).unwrap();
        assert!(c1.is_none(), "live accept Commit waits for barrier");
        assert!(ready.is_some());
        {
            let led = live.lock().unwrap();
            assert_eq!(led.tip, 0);
            assert_eq!(led.parent_of(10), 2);
        }

        let mut p2 = p1.clone();
        p2.op_id = 2;
        p2.ops = vec![EditOp {
            op: Some(Op::Reparent(EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 0,
            })),
        }];
        sign_edit_proposal(&key, &mut p2);
        let (c2, ready2) = apply_reparent(
            &p2,
            EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 0,
            },
            &live,
            actor,
        )
        .unwrap();
        let c2 = c2.expect("stale reject Commit");
        assert!(!c2.accepted);
        assert_eq!(c2.reject_reason, edit_reject::STALE_PRECONDITION);
        assert!(ready2.is_none());
    }

    #[test]
    fn non_overlapping_set_fields_both_commit() {
        use alchemy_protocol::{encode_flags, hash_flags};
        let live = new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
            assert!(led.note_spawn_with_parent(11, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        }
        let key = generate_signing_key();
        let mk = |entity: u32, op_id: u64| {
            let mut p = EditProposal {
                session_pub: public_key_bytes(&key),
                control_seq: op_id,
                base_scene_rev: 0,
                op_id,
                ops: vec![EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: entity,
                        field_id: alchemy_protocol::edit_field_id::FLAGS,
                        value: encode_flags(1).to_vec(),
                        expected_value_hash: hash_flags(0).to_vec(),
                        component_id: 0,
                    })),
                }],
                sig: vec![],
                room_id: "local".into(),
            };
            sign_edit_proposal(&key, &mut p);
            p
        };
        let p1 = mk(10, 1);
        let f1 = match p1.ops[0].op.as_ref().unwrap() {
            Op::SetField(f) => f.clone(),
            _ => unreachable!(),
        };
        let actor = actor_id_from_sub("alice");
        let (c1, r1) = apply_set_field(&p1, f1, &live, actor).unwrap();
        assert!(c1.is_none());
        assert!(r1.is_some());
        let p2 = mk(11, 2);
        let f2 = match p2.ops[0].op.as_ref().unwrap() {
            Op::SetField(f) => f.clone(),
            _ => unreachable!(),
        };
        let (c2, r2) = apply_set_field(&p2, f2, &live, actor).unwrap();
        assert!(c2.is_none());
        assert!(r2.is_some());
        let led = live.lock().unwrap();
        assert_eq!(led.tip, 0);
        assert_eq!(led.flags_of(10), Some(1));
        assert_eq!(led.flags_of(11), Some(1));
    }

    #[test]
    fn soft_lease_conflict_rejects_other_actor_reparent() {
        let live = new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
            assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
            assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        }
        let key = generate_signing_key();
        let mut p1 = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![EditOp {
                op: Some(Op::Reparent(EditReparent {
                    child_entity_id: 10,
                    expected_parent_entity_id: 1,
                    new_parent_entity_id: 2,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p1);
        let r = EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 2,
        };
        let alice = actor_id_from_sub("alice");
        let bob = actor_id_from_sub("bob");
        let (c1, ready) = apply_reparent(&p1, r, &live, alice).unwrap();
        assert!(c1.is_none());
        let ready = match ready.expect("SoftLease-gated Ready") {
            ReadyEdit::Live(r) => r,
            _ => panic!("expected live Ready"),
        };
        // DoD: Reparent Ready fixes acquiring actor (not table re-lookup · x00f3).
        assert_eq!(ready.lease_holder_actor_id(), alice);
        {
            let mut led = live.lock().unwrap();
            led.clear_soft_lease_for_test(10);
            assert!(led.soft_lease_of(10).is_none());
            assert_eq!(
                ready.lease_holder_actor_id(),
                alice,
                "Reparent Ready holder survives same-tick SoftLease clear"
            );
            // Restore lease so the conflict reject below still exercises SoftLease.
            assert!(led.try_acquire_soft_lease(10, alice).is_ok());
        }

        let mut p2 = p1.clone();
        p2.op_id = 2;
        // Parent already moved; use expected=2 so SoftLease is the reject reason.
        p2.ops = vec![EditOp {
            op: Some(Op::Reparent(EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 2,
                new_parent_entity_id: 0,
            })),
        }];
        sign_edit_proposal(&key, &mut p2);
        let (c2, ready2) = apply_reparent(
            &p2,
            EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 2,
                new_parent_entity_id: 0,
            },
            &live,
            bob,
        )
        .unwrap();
        let c2 = c2.expect("SoftLease reject Commit");
        assert!(!c2.accepted);
        assert_eq!(c2.reject_reason, edit_reject::SOFT_LEASE);
        assert_eq!(
            c2.lease_holder_actor_id, alice,
            "x00f3 holder on SoftLease reject"
        );
        assert!(ready2.is_none());
        let led = live.lock().unwrap();
        assert_eq!(led.parent_of(10), 2, "parent unchanged on SoftLease reject");
    }

    #[test]
    fn soft_lease_conflict_rejects_other_actor_set_field() {
        use alchemy_protocol::{encode_flags, hash_flags};
        let live = new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        }
        let key = generate_signing_key();
        let alice = actor_id_from_sub("alice");
        let bob = actor_id_from_sub("bob");
        let mut p1 = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: alchemy_protocol::edit_field_id::FLAGS,
                    value: encode_flags(1).to_vec(),
                    expected_value_hash: hash_flags(0).to_vec(),
                    component_id: 0,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p1);
        let f1 = match p1.ops[0].op.as_ref().unwrap() {
            Op::SetField(f) => f.clone(),
            _ => unreachable!(),
        };
        let (c1, ready) = apply_set_field(&p1, f1, &live, alice).unwrap();
        assert!(c1.is_none());
        let ready = match ready.expect("SoftLease-gated Ready") {
            ReadyEdit::Live(r) => r,
            _ => panic!("expected live Ready"),
        };
        // DoD: SetField Ready also fixes acquiring actor (not table re-lookup · x00f3).
        assert_eq!(ready.lease_holder_actor_id(), alice);
        {
            let mut led = live.lock().unwrap();
            led.clear_soft_lease_for_test(10);
            assert!(led.soft_lease_of(10).is_none());
            assert_eq!(
                ready.lease_holder_actor_id(),
                alice,
                "SetField Ready holder survives same-tick SoftLease clear"
            );
            assert!(led.try_acquire_soft_lease(10, alice).is_ok());
        }

        let mut p2 = p1.clone();
        p2.op_id = 2;
        p2.ops = vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: alchemy_protocol::edit_field_id::FLAGS,
                value: encode_flags(2).to_vec(),
                expected_value_hash: hash_flags(1).to_vec(),
                component_id: 0,
            })),
        }];
        sign_edit_proposal(&key, &mut p2);
        let f2 = match p2.ops[0].op.as_ref().unwrap() {
            Op::SetField(f) => f.clone(),
            _ => unreachable!(),
        };
        let (c2, ready2) = apply_set_field(&p2, f2, &live, bob).unwrap();
        let c2 = c2.expect("SoftLease reject Commit");
        assert!(!c2.accepted);
        assert_eq!(c2.reject_reason, edit_reject::SOFT_LEASE);
        assert_eq!(
            c2.lease_holder_actor_id, alice,
            "x00f3 holder on SoftLease reject"
        );
        assert!(ready2.is_none());
        let led = live.lock().unwrap();
        assert_eq!(
            led.flags_of(10),
            Some(1),
            "flags unchanged on SoftLease reject"
        );
    }

    #[test]
    fn soft_lease_not_refreshed_on_payload_reject() {
        use alchemy_protocol::hash_flags;
        let live = new_shared_live_edit();
        let alice = actor_id_from_sub("alice");
        let expires = {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
            assert!(led.try_acquire_soft_lease(10, alice).is_ok());
            led.soft_lease_of(10).unwrap().lease_expires_tick
        };
        let key = generate_signing_key();
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: alchemy_protocol::edit_field_id::FLAGS,
                    value: vec![0xff], // invalid flags encoding
                    expected_value_hash: hash_flags(0).to_vec(),
                    component_id: 0,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        let f = match p.ops[0].op.as_ref().unwrap() {
            Op::SetField(f) => f.clone(),
            _ => unreachable!(),
        };
        let (c, ready) = apply_set_field(&p, f, &live, alice).unwrap();
        let c = c.expect("PAYLOAD reject");
        assert!(!c.accepted);
        assert_eq!(c.reject_reason, edit_reject::PAYLOAD);
        assert!(ready.is_none());
        let led = live.lock().unwrap();
        assert_eq!(
            led.soft_lease_of(10).unwrap().lease_expires_tick,
            expires,
            "invalid PAYLOAD must not refresh SoftLease TTL"
        );
        assert_eq!(led.flags_of(10), Some(0));
    }

    #[test]
    fn spawn_payload_ok_rejects_bad_blake3_and_scale() {
        let good = EditSpawn {
            blake3: "ab".repeat(32),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            spawn_ticket: "test.spawn.ticket".into(),
        };
        assert!(spawn_payload_ok(&good));
        let mut short = good.clone();
        short.blake3 = "abcd".into();
        assert!(!spawn_payload_ok(&short));
        let mut bad_scale = good;
        bad_scale.sx = 0.0;
        assert!(!spawn_payload_ok(&bad_scale));
    }

    fn pos_field(entity_id: u32, field_id: u32, value: f64, expected: f64) -> EditSetField {
        EditSetField {
            entity_id,
            field_id,
            value: alchemy_protocol::encode_f64(value).to_vec(),
            expected_value_hash: alchemy_protocol::hash_f64(expected).to_vec(),
            component_id: 0,
        }
    }

    #[test]
    fn pos_batch_two_axes_one_soft_lease_ready() {
        let live = new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        }
        let key = generate_signing_key();
        let alice = actor_id_from_sub("alice");
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        10,
                        alchemy_protocol::edit_field_id::POS_X,
                        1.5,
                        0.0,
                    ))),
                },
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        10,
                        alchemy_protocol::edit_field_id::POS_Y,
                        2.5,
                        0.0,
                    ))),
                },
            ],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        assert!(matches!(
            classify_ops(&p).unwrap(),
            OpKind::SetFieldsPos(ref f) if f.len() == 2
        ));
        let fields = match classify_ops(&p).unwrap() {
            OpKind::SetFieldsPos(f) => f,
            _ => unreachable!(),
        };
        let (c, ready) = apply_set_fields_pos(&p, fields, &live, alice).unwrap();
        assert!(c.is_none());
        let ready = match ready.expect("POS batch Ready") {
            ReadyEdit::Live(r) => r,
            _ => panic!("expected live Ready"),
        };
        match &ready {
            ReadyLiveEdit::SetField {
                ops, prev_values, ..
            } => {
                assert_eq!(ops.len(), 2);
                assert_eq!(prev_values.len(), 2);
                assert!(prev_values.iter().all(|v| v.is_none()));
            }
            _ => panic!("expected SetField"),
        }
        assert_eq!(ready.lease_holder_actor_id(), alice);
        let led = live.lock().unwrap();
        assert_eq!(
            led.soft_lease_of(10).map(|l| l.holder_actor_id),
            Some(alice),
            "one SoftLease for multi-axis POS"
        );
    }

    #[test]
    fn pos_batch_rejects_duplicate_axis_and_mixed_ops() {
        let key = generate_signing_key();
        let mut dup = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        10,
                        alchemy_protocol::edit_field_id::POS_X,
                        1.0,
                        0.0,
                    ))),
                },
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        10,
                        alchemy_protocol::edit_field_id::POS_X,
                        2.0,
                        0.0,
                    ))),
                },
            ],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut dup);
        assert_eq!(classify_ops(&dup).err(), Some(edit_reject::OPS_COUNT));

        let mut mixed = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 2,
            base_scene_rev: 0,
            op_id: 2,
            ops: vec![
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        10,
                        alchemy_protocol::edit_field_id::POS_X,
                        1.0,
                        0.0,
                    ))),
                },
                EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: 10,
                        field_id: alchemy_protocol::edit_field_id::FLAGS,
                        value: alchemy_protocol::encode_flags(1).to_vec(),
                        expected_value_hash: alchemy_protocol::hash_flags(0).to_vec(),
                        component_id: 0,
                    })),
                },
            ],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut mixed);
        assert_eq!(classify_ops(&mixed).err(), Some(edit_reject::OPS_COUNT));

        let mut other_entity = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 3,
            base_scene_rev: 0,
            op_id: 3,
            ops: vec![
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        10,
                        alchemy_protocol::edit_field_id::POS_X,
                        1.0,
                        0.0,
                    ))),
                },
                EditOp {
                    op: Some(Op::SetField(pos_field(
                        11,
                        alchemy_protocol::edit_field_id::POS_Y,
                        2.0,
                        0.0,
                    ))),
                },
            ],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut other_entity);
        assert_eq!(
            classify_ops(&other_entity).err(),
            Some(edit_reject::OPS_COUNT)
        );
    }

    #[test]
    fn material_and_light_set_field_apply_and_validate() {
        use alchemy_protocol::{
            edit_field_id, encode_f32, encode_flags, hash_f32, hash_flags, EditSetField,
        };
        let key = generate_signing_key();
        let live = crate::live_edit::new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        }
        let mk_proposal = |op_id: u64, op: EditSetField| {
            let mut p = EditProposal {
                session_pub: public_key_bytes(&key),
                control_seq: op_id,
                base_scene_rev: 0,
                op_id,
                ops: vec![EditOp {
                    op: Some(Op::SetField(op)),
                }],
                sig: vec![],
                room_id: "local".into(),
            };
            sign_edit_proposal(&key, &mut p);
            p
        };

        // 1) LWW mode (empty expected_value_hash): apply MATERIAL_METALLIC unset -> 0.85.
        let p_metal = mk_proposal(
            1,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_METALLIC,
                value: encode_f32(0.85).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_metal,
            match &p_metal.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert!(rej.is_none());
        assert!(ready.is_some());
        {
            let led = live.lock().unwrap();
            assert_eq!(
                led.property_of(10, edit_field_id::MATERIAL_METALLIC),
                Some(&alchemy_shared_sim::scene_store::PropValue::F32(0.85))
            );
        }

        // 2) CAS mode on already-set field: wrong 32B hash rejects STALE_PRECONDITION;
        //    matching hash_f32(0.85) updates to 0.25.
        let p_cas_stale = mk_proposal(
            2,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_METALLIC,
                value: encode_f32(0.25).to_vec(),
                expected_value_hash: UNSET_FIELD_HASH.to_vec(),
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_cas_stale,
            match &p_cas_stale.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert_eq!(rej.unwrap().reject_reason, edit_reject::STALE_PRECONDITION);
        assert!(ready.is_none());

        let p_cas_ok = mk_proposal(
            3,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_METALLIC,
                value: encode_f32(0.25).to_vec(),
                expected_value_hash: hash_f32(0.85).to_vec(),
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_cas_ok,
            match &p_cas_ok.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert!(rej.is_none());
        assert!(ready.is_some());

        // 3) CAS mode on unset field: UNSET_FIELD_HASH succeeds; implicit default hash fails.
        let p_unset_default_hash = mk_proposal(
            4,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_SHADER,
                value: encode_flags(1).to_vec(),
                expected_value_hash: hash_flags(0).to_vec(),
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_unset_default_hash,
            match &p_unset_default_hash.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert_eq!(rej.unwrap().reject_reason, edit_reject::STALE_PRECONDITION);
        assert!(ready.is_none());

        let p_unset_sentinel = mk_proposal(
            5,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_SHADER,
                value: encode_flags(1).to_vec(),
                expected_value_hash: UNSET_FIELD_HASH.to_vec(),
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_unset_sentinel,
            match &p_unset_sentinel.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert!(rej.is_none());
        assert!(ready.is_some());

        // 4) Non-empty, non-32B expected_value_hash rejects fail-closed with PAYLOAD.
        let p_bad_hash_len = mk_proposal(
            6,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_SHADER,
                value: encode_flags(0).to_vec(),
                expected_value_hash: vec![0xAA; 16],
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_bad_hash_len,
            match &p_bad_hash_len.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
        assert!(ready.is_none());

        // 5) Reject out-of-range MATERIAL_SHADER (> 1) with PAYLOAD.
        let p_bad_shader = mk_proposal(
            7,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_SHADER,
                value: encode_flags(99).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_bad_shader,
            match &p_bad_shader.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
        assert!(ready.is_none());

        // 6) Reject non-positive LIGHT_RANGE (<= 0.0) with PAYLOAD.
        let p_bad_range = mk_proposal(
            8,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::LIGHT_RANGE,
                value: encode_f32(0.0).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_bad_range,
            match &p_bad_range.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
        assert!(ready.is_none());

        // 7) Reject out-of-range MATERIAL_ROUGHNESS (< 0.04) with PAYLOAD (no silent clamp).
        let p_bad_rough = mk_proposal(
            9,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_ROUGHNESS,
                value: encode_f32(0.0).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_bad_rough,
            match &p_bad_rough.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
        assert!(ready.is_none());

        // 8) Rollback of an unset field's first optimistic write restores unset state.
        let p_first_range = mk_proposal(
            10,
            EditSetField {
                entity_id: 10,
                field_id: edit_field_id::LIGHT_RANGE,
                value: encode_f32(15.0).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            },
        );
        let (rej, ready) = apply_set_field(
            &p_first_range,
            match &p_first_range.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert!(rej.is_none());
        let Some(ReadyEdit::Live(ready_live)) = ready else {
            panic!("expected ReadyEdit::Live");
        };
        {
            let mut led = live.lock().unwrap();
            assert_eq!(
                led.property_of(10, edit_field_id::LIGHT_RANGE),
                Some(&alchemy_shared_sim::scene_store::PropValue::F32(15.0))
            );
            assert!(led.rollback_mirrors(&ready_live));
            assert_eq!(led.property_of(10, edit_field_id::LIGHT_RANGE), None);
        }
    }

    #[test]
    fn attach_set_enabled_detach_component_wire_roundtrip() {
        let live = crate::live_edit::new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        }

        // 1. Attach Light component 5001 to entity 10.
        let attach = EditAttachComponent {
            entity_id: 10,
            component_id: 5001,
            component_kind: u32::from(alchemy_shared_sim::ComponentKind::Light.as_u16()),
        };
        let p_attach = EditProposal {
            session_pub: vec![1; 32],
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 100,
            ops: vec![EditOp {
                op: Some(Op::AttachComponent(attach)),
            }],
            sig: vec![],
            room_id: "r".into(),
        };
        let (c_attach, ready) = apply_attach_component(&p_attach, attach, &live, 7).unwrap();
        assert!(ready.is_none());
        let c_attach = c_attach.expect("commit");
        assert!(c_attach.accepted);
        assert_eq!(c_attach.scene_rev, 1);
        assert_eq!(live.lock().unwrap().component_owner(5001), Some(10));

        // 2. Disable component 5001.
        let disable = EditSetComponentEnabled {
            component_id: 5001,
            enabled: false,
        };
        let p_disable = EditProposal {
            session_pub: vec![1; 32],
            control_seq: 2,
            base_scene_rev: 1,
            op_id: 101,
            ops: vec![EditOp {
                op: Some(Op::SetComponentEnabled(disable)),
            }],
            sig: vec![],
            room_id: "r".into(),
        };
        let (c_dis, _) = apply_set_component_enabled(&p_disable, disable, &live, 7).unwrap();
        let c_dis = c_dis.expect("commit");
        assert!(c_dis.accepted);
        assert_eq!(c_dis.scene_rev, 2);

        // 3. Detach component 5001 -> second detach rejects NOT_FOUND.
        let detach = EditDetachComponent { component_id: 5001 };
        let p_detach = EditProposal {
            session_pub: vec![1; 32],
            control_seq: 3,
            base_scene_rev: 2,
            op_id: 102,
            ops: vec![EditOp {
                op: Some(Op::DetachComponent(detach)),
            }],
            sig: vec![],
            room_id: "r".into(),
        };
        let (c_det, _) = apply_detach_component(&p_detach, detach, &live, 7).unwrap();
        let c_det = c_det.expect("commit");
        assert!(c_det.accepted);
        assert_eq!(c_det.scene_rev, 3);
        assert_eq!(live.lock().unwrap().component_owner(5001), None);

        let (c_det2, _) = apply_detach_component(&p_detach, detach, &live, 7).unwrap();
        let c_det2 = c_det2.expect("commit");
        assert!(!c_det2.accepted);
        assert_eq!(c_det2.reject_reason, edit_reject::NOT_FOUND);
    }

    #[test]
    fn two_same_kind_lights_set_field_independently_with_cas_and_lease() {
        use alchemy_protocol::{edit_field_id, encode_f32, hash_f32};
        use alchemy_shared_sim::{ComponentKind, PropValue};

        let live = new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
            assert!(led
                .apply_attach_component(10, 1001, ComponentKind::Light)
                .is_success());
            assert!(led
                .apply_attach_component(10, 1002, ComponentKind::Light)
                .is_success());
        }

        let mk_set = |op_id: u64, f: EditSetField| EditProposal {
            session_pub: vec![1; 32],
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::SetField(f)),
            }],
            sig: vec![],
            room_id: "r".into(),
        };

        // 1) LWW update LIGHT_RANGE on Light A (1001) only; Light B (1002) stays untouched.
        let f_a = EditSetField {
            entity_id: 10,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(25.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 1001,
        };
        let p_a = mk_set(1, f_a.clone());
        let (c_a, ready) = apply_set_field(&p_a, f_a, &live, 7).unwrap();
        assert!(ready.is_none());
        let c_a = c_a.expect("commit");
        assert!(c_a.accepted);
        assert_eq!(c_a.scene_rev, 1);
        assert_eq!(c_a.lease_holder_actor_id, 7);
        {
            let led = live.lock().unwrap();
            assert_eq!(
                led.component_property_of(1001, edit_field_id::LIGHT_RANGE),
                Some(&PropValue::F32(25.0))
            );
            assert_eq!(
                led.component_property_of(1002, edit_field_id::LIGHT_RANGE),
                None
            );
        }

        // 2) 32B CAS mode on Light A: stale hash rejects; matching hash updates.
        let f_stale = EditSetField {
            entity_id: 10,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(30.0).to_vec(),
            expected_value_hash: UNSET_FIELD_HASH.to_vec(),
            component_id: 1001,
        };
        let p_stale = mk_set(2, f_stale.clone());
        let (c_stale, _) = apply_set_field(&p_stale, f_stale, &live, 7).unwrap();
        assert_eq!(
            c_stale.unwrap().reject_reason,
            edit_reject::STALE_PRECONDITION
        );

        let f_cas_ok = EditSetField {
            entity_id: 10,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(30.0).to_vec(),
            expected_value_hash: hash_f32(25.0).to_vec(),
            component_id: 1001,
        };
        let p_cas_ok = mk_set(3, f_cas_ok.clone());
        let (c_cas_ok, _) = apply_set_field(&p_cas_ok, f_cas_ok, &live, 7).unwrap();
        assert!(c_cas_ok.unwrap().accepted);

        // 3) SoftLease conflict from another actor on same owner entity rejects SOFT_LEASE.
        let f_other = EditSetField {
            entity_id: 10,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(12.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 1002,
        };
        let p_other = mk_set(4, f_other.clone());
        let (c_other, _) = apply_set_field(&p_other, f_other, &live, 99).unwrap();
        let c_other = c_other.unwrap();
        assert!(!c_other.accepted);
        assert_eq!(c_other.reject_reason, edit_reject::SOFT_LEASE);
        assert_eq!(c_other.lease_holder_actor_id, 7);

        // 4) Mismatched entity_id rejects fail-closed PAYLOAD; POS_X on component rejects OP_UNSUPPORTED.
        let f_bad_owner = EditSetField {
            entity_id: 999,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(12.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 1001,
        };
        let p_bad_owner = mk_set(5, f_bad_owner.clone());
        let (c_bad_owner, _) = apply_set_field(&p_bad_owner, f_bad_owner, &live, 7).unwrap();
        assert_eq!(c_bad_owner.unwrap().reject_reason, edit_reject::PAYLOAD);

        let f_pos = EditSetField {
            entity_id: 10,
            field_id: edit_field_id::POS_X,
            value: alchemy_protocol::encode_f64(1.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 1001,
        };
        let p_pos = mk_set(6, f_pos.clone());
        let (c_pos, _) = apply_set_field(&p_pos, f_pos, &live, 7).unwrap();
        assert_eq!(c_pos.unwrap().reject_reason, edit_reject::OP_UNSUPPORTED);

        // 5) entity_id == 0 rejects PAYLOAD; wrong ComponentKind field (Material field on Light) rejects OP_UNSUPPORTED.
        let f_zero_entity = EditSetField {
            entity_id: 0,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(12.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 1001,
        };
        let p_zero_entity = mk_set(7, f_zero_entity.clone());
        let (c_zero, _) = apply_set_field(&p_zero_entity, f_zero_entity, &live, 7).unwrap();
        assert_eq!(c_zero.unwrap().reject_reason, edit_reject::PAYLOAD);

        let f_wrong_kind = EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_ROUGHNESS,
            value: encode_f32(0.5).to_vec(),
            expected_value_hash: vec![],
            component_id: 1001,
        };
        let p_wrong_kind = mk_set(8, f_wrong_kind.clone());
        let (c_wrong_kind, _) = apply_set_field(&p_wrong_kind, f_wrong_kind, &live, 7).unwrap();
        assert_eq!(
            c_wrong_kind.unwrap().reject_reason,
            edit_reject::OP_UNSUPPORTED
        );
    }

    #[test]
    fn rbac_and_protection_lock_gate_co_editor_vs_view_only_guest() {
        use alchemy_protocol::{edit_field_id, encode_flags, SCENE_FLAG_LOCKED};

        // Protection lock check on entity 10 (unlocked) vs entity 20 (SCENE_FLAG_LOCKED).
        let live = crate::live_edit::new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
            assert!(led.note_spawn_with_parent(20, 0, SCENE_FLAG_LOCKED, [1.0; 4], String::new()));
        }
        let op_unlocked = OpKind::SetField(EditSetField {
            entity_id: 10,
            field_id: edit_field_id::FLAGS,
            value: encode_flags(1).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        });
        assert!(!op_blocked_by_protection_lock(&op_unlocked, &live).unwrap());

        let op_locked = OpKind::SetField(EditSetField {
            entity_id: 20,
            field_id: edit_field_id::FLAGS,
            value: encode_flags(0).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        });
        assert!(op_blocked_by_protection_lock(&op_locked, &live).unwrap());

        // Co-Editor cannot set SCENE_FLAG_LOCKED on an unlocked entity or trigger canonical Save.
        let op_try_lock = OpKind::SetField(EditSetField {
            entity_id: 10,
            field_id: edit_field_id::FLAGS,
            value: encode_flags(SCENE_FLAG_LOCKED).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        });
        assert!(op_blocked_by_protection_lock(&op_try_lock, &live).unwrap());
        assert!(op_blocked_by_protection_lock(&OpKind::Save, &live).unwrap());

        // S11: Duplicate of a locked entity or an unlocked child under a locked parent is blocked for Co-Editor.
        let dup_locked = OpKind::Duplicate(EditDuplicate {
            source_entity_id: 20,
            offset_x: 0.5,
            offset_y: 0.0,
            offset_z: 0.0,
            new_root_entity_id: 0,
            entity_remap: vec![],
            component_remap: vec![],
        });
        assert!(op_blocked_by_protection_lock(&dup_locked, &live).unwrap());

        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(21, 20, 0, [1.0; 4], String::new()));
        }
        let dup_child_under_locked_parent = OpKind::Duplicate(EditDuplicate {
            source_entity_id: 21,
            offset_x: 0.5,
            offset_y: 0.0,
            offset_z: 0.0,
            new_root_entity_id: 0,
            entity_remap: vec![],
            component_remap: vec![],
        });
        assert!(op_blocked_by_protection_lock(&dup_child_under_locked_parent, &live).unwrap());
    }

    #[test]
    fn duplicate_subtree_allocates_remap_and_rolls_back_cleanly() {
        use alchemy_protocol::edit_field_id;

        let live = crate::live_edit::new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
            assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], String::new()));
            assert!(led
                .apply_attach_component(10, 100, alchemy_shared_sim::ComponentKind::Light)
                .is_success());
            assert!(led
                .apply_set_component_field(100, edit_field_id::LIGHT_RANGE, PropValue::F32(14.0),)
                .is_success());
            assert!(led
                .apply_set_field(10, 9001, PropValue::EntityRef(11))
                .is_success());
            assert!(led
                .apply_set_field(11, 9002, PropValue::ComponentRef(100))
                .is_success());
        }

        let shared_scene = Arc::new(RwLock::new(RoomScene {
            revision: 1,
            entries: vec![],
            components: vec![],
            owner_sub: None,
            locomotion: None,
        }));

        let dup_op = EditDuplicate {
            source_entity_id: 10,
            offset_x: 0.6,
            offset_y: 0.0,
            offset_z: 0.0,
            new_root_entity_id: 0,
            entity_remap: vec![],
            component_remap: vec![],
        };
        let proposal = EditProposal {
            room_id: "r1".to_string(),
            op_id: 42,
            base_scene_rev: 0,
            session_pub: vec![1u8; 32],
            control_seq: 1,
            ops: vec![EditOp {
                op: Some(Op::Duplicate(dup_op.clone())),
            }],
            sig: vec![],
        };

        let (commit_opt, ready_opt) =
            apply_duplicate(&proposal, dup_op, &shared_scene, &live, 7).expect("apply_duplicate");
        assert!(commit_opt.is_none(), "duplicate waits for tick barrier");
        let Some(ReadyEdit::Live(ready)) = ready_opt else {
            panic!("expected ReadyEdit::Live");
        };
        let ReadyLiveEdit::Duplicate {
            proposal: commit_prop,
            plan,
            ..
        } = &ready
        else {
            panic!("expected ReadyLiveEdit::Duplicate");
        };
        assert_eq!(plan.remap.entity_map.len(), 2);
        assert_eq!(plan.remap.component_map.len(), 1);
        let new_root = plan.remap.root_entity_id;
        let new_child = plan.remap.entity_map[1].1;
        let new_comp = plan.remap.component_map[0].1;
        assert_ne!(new_root, 10);
        assert_ne!(new_child, 11);
        assert_ne!(new_comp, 100);

        // Commit proposal carries host-assigned remap tables.
        match commit_prop.ops[0].op.as_ref() {
            Some(Op::Duplicate(d)) => {
                assert_eq!(d.new_root_entity_id, new_root);
                assert_eq!(d.entity_remap.len(), 2);
                assert_eq!(d.component_remap.len(), 1);
            }
            other => panic!("unexpected commit op: {other:?}"),
        }

        // Remapped internal refs in ledger point to new IDs; source untouched.
        {
            let mut led = live.lock().unwrap();
            assert_eq!(led.parent_of(new_child), new_root);
            assert_eq!(
                led.property_of(new_root, 9001),
                Some(&PropValue::EntityRef(new_child))
            );
            assert_eq!(
                led.property_of(new_child, 9002),
                Some(&PropValue::ComponentRef(new_comp))
            );
            assert_eq!(led.property_of(10, 9001), Some(&PropValue::EntityRef(11)));
            // Save patches must exclude session-local duplicate entities & their components.
            let scene_for_save = RoomScene {
                revision: 1,
                entries: vec![
                    alchemy_protocol::SceneEntry {
                        entity_id: 10,
                        half_extent: 0.25,
                        flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
                        ..Default::default()
                    },
                    alchemy_protocol::SceneEntry {
                        entity_id: 11,
                        parent_entity_id: 10,
                        half_extent: 0.15,
                        ..Default::default()
                    },
                ],
                components: vec![],
                owner_sub: None,
                locomotion: None,
            };
            let mut live_poses = std::collections::HashMap::new();
            live_poses.insert(
                new_root,
                alchemy_protocol::Entity {
                    id: new_root,
                    x: 4.5,
                    y: 1.25,
                    z: -2.0,
                    qx: 0.0,
                    qy: 0.0,
                    qz: 0.0,
                    qw: 1.0,
                    sx: 1.5,
                    sy: 1.5,
                    sz: 1.5,
                    ..Default::default()
                },
            );
            let patches = save_patches_from_ledger(&led, &scene_for_save, &live_poses);
            // S12: session duplicates fold into Save `duplicates` in parent-before-child order,
            // along with their live poses, half_extents, provenance source_entity_id, and components.
            assert_eq!(patches.duplicates.len(), 2);
            assert_eq!(patches.duplicates[0].entry.entity_id, new_root);
            assert_eq!(patches.duplicates[0].source_entity_id, 10);
            assert_eq!(patches.duplicates[0].entry.parent_entity_id, 0);
            assert!((patches.duplicates[0].entry.x - 4.5).abs() < 1e-6);
            assert!((patches.duplicates[0].entry.sx - 1.5).abs() < 1e-6);
            assert!((patches.duplicates[0].entry.half_extent - 0.25).abs() < 1e-6);
            assert_eq!(patches.duplicates[1].entry.entity_id, new_child);
            assert_eq!(patches.duplicates[1].source_entity_id, 11);
            assert_eq!(patches.duplicates[1].entry.parent_entity_id, new_root);
            assert!((patches.duplicates[1].entry.half_extent - 0.15).abs() < 1e-6);
            assert!(patches
                .parents
                .iter()
                .all(|p| p.entity_id != new_root && p.entity_id != new_child));
            assert!(patches
                .fields
                .iter()
                .all(|f| f.entity_id != new_root && f.entity_id != new_child));
            let comps = patches
                .components
                .as_ref()
                .expect("duplicated components persisted");
            assert!(comps
                .iter()
                .any(|c| c.component_id == new_comp && c.owner_entity_id == new_root));
            // Rollback removes duplicated entities, detaches components, and clears SoftLease.
            assert!(led.rollback_mirrors(&ready));
            assert!(!led.contains_entity(new_root));
            assert!(!led.contains_entity(new_child));
            assert!(led.soft_lease_of(new_root).is_none());
            assert!(led.contains_entity(10));
            assert!(led.contains_entity(11));
        }

        // Subtree descendant SoftLease held by another actor rejects Duplicate with SOFT_LEASE.
        {
            let mut led = live.lock().unwrap();
            assert!(led.try_acquire_soft_lease(11, 99).is_ok());
        }
        let dup_leased_child = EditDuplicate {
            source_entity_id: 10,
            offset_x: 0.6,
            offset_y: 0.0,
            offset_z: 0.0,
            new_root_entity_id: 0,
            entity_remap: vec![],
            component_remap: vec![],
        };
        let (lease_rej, lease_ready_none) =
            apply_duplicate(&proposal, dup_leased_child, &shared_scene, &live, 7)
                .expect("leased child");
        assert!(lease_ready_none.is_none());
        let lease_rej = lease_rej.unwrap();
        assert_eq!(lease_rej.reject_reason, edit_reject::SOFT_LEASE);
        assert_eq!(lease_rej.lease_holder_actor_id, 99);

        // Reject client-supplied remap fields (fail-closed PAYLOAD).
        let forged = EditDuplicate {
            source_entity_id: 10,
            offset_x: 0.6,
            offset_y: 0.0,
            offset_z: 0.0,
            new_root_entity_id: 999,
            entity_remap: vec![],
            component_remap: vec![],
        };
        let (rej, ready_none) =
            apply_duplicate(&proposal, forged, &shared_scene, &live, 7).expect("forged");
        assert!(ready_none.is_none());
        assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
    }
}
