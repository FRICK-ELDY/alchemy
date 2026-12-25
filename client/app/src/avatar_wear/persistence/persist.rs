//! Background Drive/`equipped_avatar` persistence (`put_back_subtree_prefab_checked` →
//! `PUT /api/v1/profile/equipped_avatar`) with cache invalidation fallback (s-1155).

#![forbid(unsafe_code)]

use std::sync::Arc;

use crate::api::equipped_avatar::put_equipped_avatar_checked;
use crate::inventory::put_back_subtree_prefab_checked;
use crate::scene::SharedState;

use super::state::{persistence_fence_is_current, WearPersistPayload};

/// Synchronously persist a worn avatar to Drive (if not yet cached) and `PUT /api/v1/profile/equipped_avatar`.
///
/// Fails closed (returns `Ok(None)`) when `AssetsOperatorGate` blocks Bearer sends or when any
/// generation fence became stale. If a cached `drive_node_id` is rejected by `PUT` (e.g. deleted
/// `404` or revoked grant `403`), invalidates the cache entry and falls back once to a fresh
/// `put_back_subtree_prefab_checked` + `PUT`.
pub fn persist_worn_avatar_sync(
    shared: &SharedState,
    payload: &WearPersistPayload,
) -> anyhow::Result<Option<String>> {
    if !persistence_fence_is_current(
        shared,
        &payload.scope,
        payload.auth_work_epoch,
        payload.persistence_gen,
        payload.assets_gate_gen,
    ) {
        return Ok(None);
    }
    let assets_url = shared.get_assets_url();
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets_url) {
        log::info!("equipped_avatar persist skipped (assets gate blocked): {blocked}");
        return Ok(None);
    }
    let access_token = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.access_token.clone())
        .filter(|t| !t.trim().is_empty());
    let Some(access_token) = access_token else {
        return Ok(None);
    };

    let cached_id = shared
        .avatar_wear
        .persistence
        .get_cached_drive_node_id(&payload.scope, &payload.avatar_blake3);
    let from_cache = cached_id.is_some();
    let drive_node_id = match cached_id {
        Some(existing) => existing,
        None => {
            let saved = put_back_subtree_prefab_checked(
                &shared.assets_operator_gate,
                &assets_url,
                &access_token,
                &payload.display_name,
                &payload.subtree_doc,
            )?;
            if !persistence_fence_is_current(
                shared,
                &payload.scope,
                payload.auth_work_epoch,
                payload.persistence_gen,
                payload.assets_gate_gen,
            ) {
                return Ok(None);
            }
            shared.avatar_wear.persistence.insert_cached_drive_node_id(
                payload.persistence_gen,
                payload.scope.clone(),
                &payload.avatar_blake3,
                saved.node_id.clone(),
            );
            saved.node_id
        }
    };

    if !persistence_fence_is_current(
        shared,
        &payload.scope,
        payload.auth_work_epoch,
        payload.persistence_gen,
        payload.assets_gate_gen,
    ) {
        return Ok(None);
    }
    let updated = match put_equipped_avatar_checked(
        &shared.assets_operator_gate,
        &assets_url,
        &access_token,
        &drive_node_id,
    ) {
        Ok(rec) => rec,
        Err(err) if from_cache && is_invalid_cached_drive_node_err(&err) => {
            log::info!(
                "equipped_avatar cached drive_node_id invalid ({err:#}); invalidating cache and resaving"
            );
            shared
                .avatar_wear
                .persistence
                .remove_cached_drive_node_id(&payload.scope, &payload.avatar_blake3);
            if !persistence_fence_is_current(
                shared,
                &payload.scope,
                payload.auth_work_epoch,
                payload.persistence_gen,
                payload.assets_gate_gen,
            ) {
                return Ok(None);
            }
            let saved = put_back_subtree_prefab_checked(
                &shared.assets_operator_gate,
                &assets_url,
                &access_token,
                &payload.display_name,
                &payload.subtree_doc,
            )?;
            if !persistence_fence_is_current(
                shared,
                &payload.scope,
                payload.auth_work_epoch,
                payload.persistence_gen,
                payload.assets_gate_gen,
            ) {
                return Ok(None);
            }
            put_equipped_avatar_checked(
                &shared.assets_operator_gate,
                &assets_url,
                &access_token,
                &saved.node_id,
            )?
        }
        Err(err) => return Err(err),
    };
    if !persistence_fence_is_current(
        shared,
        &payload.scope,
        payload.auth_work_epoch,
        payload.persistence_gen,
        payload.assets_gate_gen,
    ) {
        return Ok(None);
    }
    shared.avatar_wear.persistence.insert_cached_drive_node_id(
        payload.persistence_gen,
        payload.scope.clone(),
        &payload.avatar_blake3,
        updated.drive_node_id.clone(),
    );
    Ok(Some(updated.drive_node_id))
}

/// True only when `PUT /api/v1/profile/equipped_avatar` failed due to a stale/invalid Drive node
/// (`404` deleted, `403` grant revoked, `422` invalid prefab), excluding transient `429`/`5xx`/network
/// errors so we never amplify load or duplicate Drive nodes on transient failures.
fn is_invalid_cached_drive_node_err(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    msg.contains("status=404") || msg.contains("status=403") || msg.contains("status=422")
}

/// Spawn a non-blocking background worker persisting the just-worn avatar to Drive & `assets-server`.
pub(in crate::avatar_wear) fn spawn_persist_worn_avatar_background(
    shared: Arc<SharedState>,
    payload: WearPersistPayload,
) {
    let _ = std::thread::Builder::new()
        .name("avatar-equipped-put".into())
        .spawn(move || match persist_worn_avatar_sync(&shared, &payload) {
            Ok(Some(node_id)) => {
                log::info!("equipped_avatar persisted drive_node_id={node_id}");
            }
            Ok(None) => {}
            Err(err) => {
                log::warn!("equipped_avatar persist failed (non-fatal): {err:#}");
            }
        });
}
