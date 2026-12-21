//! Spawn, despawn, and reparent edit appliers + spawn payload and reject helpers.

use super::super::commit::{
    reject_commit, reject_soft_lease, reject_soft_lease_with_holder, ReadyEdit,
};
use crate::inventory_despawn::{prepare_despawn, DespawnPrepareError};
use crate::inventory_spawn::ReadySpawn;
use crate::live_edit::{edit_reject_for_apply, ReadyLiveEdit, SharedLiveEdit};
use crate::room_token::{append_room_scene_entry, RoomScene};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{edit_reject, EditCommit, EditProposal, EditReparent, EditSpawn};
use anyhow::{anyhow, Result};
use std::sync::{Arc, RwLock};

pub(super) fn is_blake3_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(in crate::edit) fn spawn_payload_ok(spawn: &EditSpawn) -> bool {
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
pub(in crate::edit) fn apply_spawn(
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
pub(in crate::edit) fn spawn_world_reject_reason(err: &anyhow::Error) -> u32 {
    let msg = format!("{err:#}");
    if msg.contains("scene_writer_forbidden") || msg.contains("status=403") {
        edit_reject::AUTH
    } else if msg.contains("CAS exhausted") || msg.contains("status=409") {
        edit_reject::STALE_PRECONDITION
    } else {
        edit_reject::WORLD
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(in crate::edit) fn apply_despawn(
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
    apply_despawn_with_author(
        proposal,
        entity_id,
        room_id,
        world_url,
        token,
        pop_key,
        shared_scene,
        live_edit,
        actor_id,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::edit) fn apply_despawn_with_author(
    proposal: &EditProposal,
    entity_id: u32,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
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
        Ok(mut ready) => {
            ready.despawn_author = author.cloned();
            Ok((
                None,
                Some(ReadyEdit::Despawn {
                    ready,
                    proposal: proposal.clone(),
                }),
            ))
        }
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

#[cfg(test)]
pub(in crate::edit) fn apply_reparent(
    proposal: &EditProposal,
    r: EditReparent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_reparent_with_author(proposal, r, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_reparent_with_author(
    proposal: &EditProposal,
    r: EditReparent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&crate::live_edit::LogicAuthor>,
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
    // Update logic_authors atomically under the same lock and isolate its undo log inside
    // ReadyLiveEdit so client-supplied `op_id` collisions cannot cross-contaminate rollback.
    let logic_author_undo = super::super::acl::record_logic_author_for_reparent(
        &mut led,
        r.child_entity_id,
        prev_parent,
        r.new_parent_entity_id,
        author,
        true,
    );
    // Sparse success → refresh SoftLease (barrier fail keeps it for same-actor retry).
    // Same-lock: allows just passed, so Err is unreachable; still compensate if it fires.
    let child = r.child_entity_id;
    let ready = ReadyLiveEdit::Reparent {
        proposal: proposal.clone(),
        op: r,
        prev_parent,
        lease_holder_actor_id: actor_id,
        logic_author_undo,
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
