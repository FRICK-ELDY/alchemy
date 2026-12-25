//! Room-entry auto-restore of the account's equipped avatar (`GET` → optional blob decode →
//! temporary `EditSpawnPrefab` → non-persisting wear `EditBatch` → cleanup `Despawn`) (s-1155).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::EditCommit;
use alchemy_shared_sim::{EntityId, SubtreePrefabDocument};

use crate::api::equipped_avatar::{
    fetch_avatar_blob_and_decode_checked, get_equipped_avatar_checked, EquippedAvatarRecord,
};
use crate::inventory::publish_edit_proposal;
use crate::scene::{SharedState, LOCAL_USER_ROOT_UNSET};
use crate::spatial_lens::inspector_edit::publish_despawn_node_no_undo;

use super::super::publish::publish_avatar_wear_proposal_with_persist;
use super::state::{
    persistence_fence_is_current, AccountScopeKey, PendingRestoreSpawn, RestoreSessionKey,
};

/// Pure helper evaluating a fetched [`EquippedAvatarRecord`] under generation fences and preparing
/// the stamped [`SubtreePrefabDocument`] + `spawn_ticket` + `avatar_blake3` for restore spawn.
///
/// Returns `None` fail-closed (keeping the default avatar) if stale, missing subtree/ticket,
/// or lacking a valid `AvatarRoot`.
pub fn prepare_restore_spawn_doc(
    shared: &SharedState,
    scope: &AccountScopeKey,
    auth_work_epoch: u64,
    persistence_gen: u64,
    assets_gate_gen: u64,
    record: EquippedAvatarRecord,
) -> Option<(SubtreePrefabDocument, String, String, String)> {
    if !persistence_fence_is_current(
        shared,
        scope,
        auth_work_epoch,
        persistence_gen,
        assets_gate_gen,
    ) {
        return None;
    }
    let mut doc = record.subtree?;
    let avatar_b3 = doc.avatar_root_blake3()?;
    if !record
        .blake3s
        .iter()
        .any(|b| b.eq_ignore_ascii_case(&avatar_b3))
    {
        return None;
    }
    if record.expires_in == Some(0) {
        return None;
    }
    if !doc.stamp_avatar_root_owner_sub(&scope.account_sub) {
        return None;
    }
    let ticket = record.spawn_ticket.filter(|t| !t.trim().is_empty())?;
    log::debug!(
        "equipped_avatar restore prepared drive_node_id={} updated_at={}",
        record.drive_node_id,
        record.updated_at
    );
    Some((doc, ticket, avatar_b3, record.drive_node_id))
}

/// Trigger one-shot background auto-restore of the account's equipped avatar once a live room
/// session has established `local_user_root` and `Intent` signing (s-1155).
///
/// Non-blocking and fail-closed: network errors, missing/deleted avatars, or blocked
/// `AssetsOperatorGate` leave the default avatar active without disrupting room entry.
pub fn maybe_start_equipped_avatar_restore(shared: &Arc<SharedState>, zenoh: &zenoh::Session) {
    let local_user_root = shared.local_user_root();
    if local_user_root == 0 || local_user_root == LOCAL_USER_ROOT_UNSET {
        return;
    }
    if !shared.scene_store.load().is_live(local_user_root) {
        return;
    }
    if shared.wire_cap().is_none() || shared.live_room_aead().is_none() {
        return;
    }
    let intent_ready = shared
        .intent_session
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|s| !s.bind_pending()));
    if !intent_ready {
        return;
    }
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        return;
    }
    let (access_token, local_sub) = match shared.auth.lock() {
        Ok(g) => (g.access_token.clone(), g.local_sub.clone()),
        Err(_) => return,
    };
    let (Some(access_token), Some(local_sub)) = (
        access_token.filter(|t| !t.trim().is_empty()),
        local_sub.filter(|s| !s.trim().is_empty()),
    ) else {
        return;
    };
    let assets_url = shared.get_assets_url();
    if shared.check_assets_bearer_allowed(&assets_url).is_err() {
        return;
    }
    let Some(scope) = AccountScopeKey::new(&assets_url, &local_sub) else {
        return;
    };
    let auth_work_epoch = shared.auth_work_epoch();
    let persistence_gen = shared.avatar_wear.persistence.generation();
    let assets_gate_gen = shared.assets_operator_gate_gen();
    let session_key = RestoreSessionKey {
        room_id: room_id.to_string(),
        local_user_root,
        scope: scope.clone(),
        auth_work_epoch,
        persistence_gen,
    };
    if !shared
        .avatar_wear
        .persistence
        .claim_restore_session(session_key)
    {
        return;
    }

    let shared_bg = Arc::clone(shared);
    let zenoh_bg = zenoh.clone();
    let room_id_bg = room_id.to_string();
    let _ = std::thread::Builder::new()
        .name("avatar-equipped-restore".into())
        .spawn(move || {
            run_equipped_avatar_restore_worker(
                &shared_bg,
                &zenoh_bg,
                &assets_url,
                &access_token,
                &room_id_bg,
                local_user_root,
                &scope,
                auth_work_epoch,
                persistence_gen,
                assets_gate_gen,
            );
        });
}

#[allow(clippy::too_many_arguments)]
fn run_equipped_avatar_restore_worker(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    assets_url: &str,
    access_token: &str,
    room_id: &str,
    expected_user_root: EntityId,
    scope: &AccountScopeKey,
    auth_work_epoch: u64,
    persistence_gen: u64,
    assets_gate_gen: u64,
) {
    let record = match get_equipped_avatar_checked(
        &shared.assets_operator_gate,
        assets_url,
        access_token,
        Some(room_id),
    ) {
        Ok(Some(rec)) => rec,
        Ok(None) => return,
        Err(err) => {
            log::warn!("equipped_avatar restore GET failed (fallback to default): {err:#}");
            return;
        }
    };

    let Some((doc, ticket, avatar_b3, drive_node_id)) = prepare_restore_spawn_doc(
        shared,
        scope,
        auth_work_epoch,
        persistence_gen,
        assets_gate_gen,
        record,
    ) else {
        return;
    };

    if shared.avatar_wear.get_skinned_mesh(&avatar_b3).is_none() {
        match fetch_avatar_blob_and_decode_checked(
            &shared.assets_operator_gate,
            assets_url,
            access_token,
            &avatar_b3,
        ) {
            Ok(mesh) => {
                if !persistence_fence_is_current(
                    shared,
                    scope,
                    auth_work_epoch,
                    persistence_gen,
                    assets_gate_gen,
                ) {
                    return;
                }
                shared
                    .avatar_wear
                    .insert_skinned_mesh(avatar_b3.clone(), mesh);
            }
            Err(err) => {
                log::warn!(
                    "equipped_avatar restore blob decode failed (fallback to default): {err:#}"
                );
                return;
            }
        }
    }

    if !persistence_fence_is_current(
        shared,
        scope,
        auth_work_epoch,
        persistence_gen,
        assets_gate_gen,
    ) {
        return;
    }

    shared.avatar_wear.persistence.insert_cached_drive_node_id(
        persistence_gen,
        scope.clone(),
        &avatar_b3,
        drive_node_id,
    );

    // Re-validate live room membership, user_root liveness, wire_cap, and latest AEAD key/epoch
    // immediately before signing/publishing so leave_room or key-rotation races abort fail-closed.
    if shared.get_room_id().as_ref() != room_id
        || shared.local_user_root() != expected_user_root
        || !shared.scene_store.load().is_live(expected_user_root)
    {
        return;
    }
    let Some(live_wire_cap) = shared.wire_cap() else {
        return;
    };
    let Some((live_room_key, live_room_key_epoch)) = shared.live_room_aead() else {
        return;
    };

    let spawn_op = doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], ticket);
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return;
        };
        let Some(intent) = gate.as_mut() else {
            return;
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_spawn_prefab(room_id, base_scene_rev, spawn_op)
    };
    let op_id = proposal.op_id;
    shared
        .avatar_wear
        .persistence
        .register_pending_restore_spawn(
            op_id,
            PendingRestoreSpawn {
                scope: scope.clone(),
                auth_work_epoch,
                persistence_gen,
                assets_gate_gen,
            },
        );

    if let Err(err) = publish_edit_proposal(
        zenoh,
        room_id,
        &live_wire_cap,
        live_room_key.as_ref(),
        live_room_key_epoch,
        &proposal,
    ) {
        let _ = shared
            .avatar_wear
            .persistence
            .take_pending_restore_spawn(op_id);
        log::warn!("equipped_avatar restore spawn publish failed (fallback to default): {err:#}");
    }
}

/// Complete step 2 of auto-restore when the host accepts the temporary restore `EditSpawnPrefab`
/// (s-1155): immediately issue the non-persisting wear `EditBatch` on `new_root_entity_id`, or
/// despawn the temporary `AvatarRoot` if stale or wear proposal fails.
///
/// Returns `true` if `commit.op_id` belonged to a pending restore spawn.
pub(in crate::avatar_wear) fn handle_restore_spawn_commit(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    commit: &EditCommit,
) -> bool {
    let Some(pending) = shared
        .avatar_wear
        .persistence
        .take_pending_restore_spawn(commit.op_id)
    else {
        return false;
    };
    if !commit.accepted {
        log::warn!(
            "equipped_avatar restore spawn rejected by host (reason={}); keeping default avatar",
            commit.reject_reason
        );
        return true;
    }
    let new_root_eid = commit.ops.iter().find_map(|op| match op.op.as_ref()? {
        Op::SpawnPrefab(sp) if sp.new_root_entity_id != 0 => Some(sp.new_root_entity_id),
        _ => None,
    });
    let Some(root_eid) = new_root_eid else {
        return true;
    };
    if !persistence_fence_is_current(
        shared,
        &pending.scope,
        pending.auth_work_epoch,
        pending.persistence_gen,
        pending.assets_gate_gen,
    ) {
        if let Err(err) = publish_despawn_node_no_undo(shared, zenoh, root_eid) {
            log::warn!(
                "equipped_avatar stale restore cleanup despawn failed entity={root_eid}: {err:#}"
            );
        }
        return true;
    }
    if let Err(err) = publish_avatar_wear_proposal_with_persist(shared, zenoh, root_eid, false) {
        log::warn!(
            "equipped_avatar restore wear proposal failed entity={root_eid} (fallback to default): {err:#}"
        );
        if let Err(despawn_err) = publish_despawn_node_no_undo(shared, zenoh, root_eid) {
            log::warn!(
                "equipped_avatar restore cleanup despawn failed entity={root_eid}: {despawn_err:#}"
            );
        }
    }
    true
}
