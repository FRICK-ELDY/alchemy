//! Zenoh subscriber (`edit_listener`) and proposal gate / dispatch (`process_proposal`).
//!
//! Guarantees: AEAD open → Ed25519 signature → op classification → Dual-auth / control rate /
//! `control_seq` commit → protection-lock + subtree partial ACL → op dispatch; inbox-closed
//! failures roll back mirrors / compensate overlay spawns and publish `APPLY` reject without
//! advancing `tip`.
//! Non-guarantees: physics barrier confirmation (deferred to HostLoop).

use super::acl::{
    edit_caps_allow_op_locked, op_blocked_by_avatar_acl_locked,
    op_blocked_by_context_radial_acl_locked, op_blocked_by_protection_lock_locked,
    op_blocked_by_subtree_acl_locked,
};
use super::batch::apply_batch_with_user_root;
use super::commit::{classify_ops, publish_commit, reject_commit, OpKind, ReadyEdit};
use super::ops::{
    apply_attach_component_with_author, apply_create_node_with_author, apply_despawn_with_author,
    apply_detach_component_with_author, apply_duplicate_with_author, apply_reparent_with_author,
    apply_restore_from_trash_with_author, apply_set_component_enabled_with_author,
    apply_set_field_with_author, apply_set_fields_pos, apply_spawn,
};
use super::prefab::apply_spawn_prefab_with_author;
use super::save::apply_save;
use crate::control_rate::SharedControlRate;
use crate::inventory_despawn::ReadyDespawn;
use crate::inventory_spawn::{compensate_overlay_spawn_delete, ReadySpawn};
use crate::live_edit::{ReadyLiveEdit, SharedLiveEdit};
use crate::presence::PresenceIntents;
use crate::room_aead::{self, SharedRoomAead};
use crate::room_token::{RoomScene, SharedHostHttpAuth};
use crate::session::SessionTable;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{verify_edit_proposal, SigningKey, PUBLIC_KEY_LENGTH};
use alchemy_protocol::{edit_reject, EditCommit, EditProposal, Message};
use alchemy_shared_sim::actor_id_from_sub;
use anyhow::{anyhow, Context, Result};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use zenoh::Wait;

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
    presence: Arc<Mutex<PresenceIntents>>,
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
                match process_proposal_with_presence(
                    &plain,
                    &room_id,
                    &world_url,
                    &sessions,
                    Some(&presence),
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

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn process_proposal(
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
    process_proposal_with_presence(
        plain,
        room_id,
        world_url,
        sessions,
        None,
        http_auth,
        shared_scene,
        live_edit,
        control_rate,
        force_reseal,
        snapshot_cache,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn process_proposal_with_presence(
    plain: &[u8],
    room_id: &str,
    world_url: &str,
    sessions: &Arc<Mutex<SessionTable>>,
    presence: Option<&Arc<Mutex<PresenceIntents>>>,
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
    let rej = |code| Ok((Some(reject_commit(&proposal, code, reject_rev)), None));
    if proposal.room_id != room_id || proposal.session_pub.len() != PUBLIC_KEY_LENGTH {
        return rej(edit_reject::PAYLOAD);
    }
    if verify_edit_proposal(&proposal).is_err() {
        return rej(edit_reject::SIG);
    }
    let op = match classify_ops(&proposal) {
        Ok(op) => op,
        Err(reason) => return rej(reason),
    };

    let Ok(auth) = http_auth.snapshot() else {
        return rej(edit_reject::AUTH);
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
            return rej(edit_reject::AUTH);
        }
    }
    {
        let mut rate = control_rate
            .lock()
            .map_err(|_| anyhow!("SharedControlRate poisoned"))?;
        if !rate.allow() {
            return rej(edit_reject::RATE);
        }
    }
    let (actor_id, editor_sub, auth_level, edit_caps) = {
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
            return rej(edit_reject::AUTH);
        };
        // SoftLease holder from Room Token `sub` (RBAC already bound this pub).
        let Some(sub) = table.sub_for_pub(&proposal.session_pub) else {
            return rej(edit_reject::AUTH);
        };
        let caps =
            table.edit_caps_for_session(&proposal.session_pub, &auth.sub, owner_sub.as_deref());
        (actor_id_from_sub(sub), sub.to_string(), level, caps)
    };

    // S9 / S22 / s-887 / s-888: Enforce room capability gate (`EDIT_SCENE` / `OPERATE_INSPECTOR`),
    // protection lock (`SCENE_FLAG_LOCKED`), subtree partial ACL (`EDIT_SCOPE_OWNER_SUB`), and
    // `ContextRadialRoot` owner-only ACL under a single ledger lock.
    // `Privileged` overrides regular S22 zones, but is fail-closed blocked from operating on
    // another user's `ContextRadialRoot` subtree (only `Despawn` is permitted for moderation).
    let actor_user_root = presence.and_then(|p| {
        p.lock()
            .ok()
            .and_then(|g| g.user_root_entity_for_sub(&editor_sub))
    });
    let is_privileged = auth_level == crate::session::EditAuthLevel::Privileged;
    let blocked = {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        if !edit_caps_allow_op_locked(edit_caps, &op, &led)
            || op_blocked_by_avatar_acl_locked(
                &op,
                &led,
                &editor_sub,
                is_privileged,
                actor_user_root,
            )
        {
            true
        } else if is_privileged {
            op_blocked_by_context_radial_acl_locked(&op, &led, &editor_sub, true)
        } else {
            op_blocked_by_protection_lock_locked(&op, &led)
                || op_blocked_by_subtree_acl_locked(&op, &led, &editor_sub)
                || op_blocked_by_context_radial_acl_locked(&op, &led, &editor_sub, false)
        }
    };
    if blocked {
        return Ok((
            Some(reject_commit(&proposal, edit_reject::AUTH, reject_rev)),
            None,
        ));
    }

    let logic_author = crate::live_edit::LogicAuthor {
        editor_sub: editor_sub.clone(),
        is_privileged,
    };
    let la = Some(&logic_author);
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
        OpKind::Despawn(entity_id) => apply_despawn_with_author(
            &proposal,
            entity_id,
            room_id,
            world_url,
            &auth.token,
            &auth.pop_key,
            shared_scene,
            live_edit,
            actor_id,
            la,
        ),
        OpKind::Reparent(r) => apply_reparent_with_author(&proposal, r, live_edit, actor_id, la),
        OpKind::SetField(f) => apply_set_field_with_author(&proposal, f, live_edit, actor_id, la),
        OpKind::SetFieldsPos(f) => apply_set_fields_pos(&proposal, f, live_edit, actor_id),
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
        OpKind::AttachComponent(a) => {
            apply_attach_component_with_author(&proposal, a, live_edit, actor_id, la)
        }
        OpKind::DetachComponent(d) => {
            apply_detach_component_with_author(&proposal, d, live_edit, actor_id, la)
        }
        OpKind::SetComponentEnabled(e) => {
            apply_set_component_enabled_with_author(&proposal, e, live_edit, actor_id, la)
        }
        OpKind::Duplicate(d) => {
            apply_duplicate_with_author(&proposal, d, shared_scene, live_edit, actor_id, la)
        }
        OpKind::CreateNode(c) => {
            apply_create_node_with_author(&proposal, c, shared_scene, live_edit, actor_id, la)
        }
        OpKind::RestoreFromTrash(r) => {
            apply_restore_from_trash_with_author(&proposal, r, live_edit, actor_id, la)
        }
        OpKind::SpawnPrefab(p) => apply_spawn_prefab_with_author(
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
            la,
        ),
        OpKind::Batch(items) => apply_batch_with_user_root(
            &proposal,
            items,
            shared_scene,
            live_edit,
            actor_id,
            &editor_sub,
            is_privileged,
            actor_user_root,
        ),
    }
}
