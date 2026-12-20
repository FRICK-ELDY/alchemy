//! Zenoh edit publication and cleanup for shared Context Radial (`ContextRadialRoot` · s-888).
//!
//! Guarantees:
//! - Publishes signed `EditSpawnPrefab` on `…/edit` for the local user's Context Radial.
//! - Updates status text in place via signed `EditSetField` and cleans up owned
//!   `ContextRadialRoot` subtrees on close / rebuild / room leave without polluting Undo history.
//!
//! Non-guarantees:
//! - Guaranteed delivery when `view-only` (`AUTH` rejected) or disconnected (local fallback takes over).

use alchemy_protocol::{edit_field_id as fid, EditSpawnPrefab};
use alchemy_shared_sim::{ComponentId, ComponentKind, PropValue, SceneStore};
use anyhow::{anyhow, Result};

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;
use crate::spatial_lens::inspector_edit::{
    publish_despawn_node_no_undo, publish_set_component_field,
};

use super::shared::{
    build_shared_context_radial_prefab, SharedContextRadialCommand, CONTEXT_RADIAL_STATUS_NAME,
};

/// Find `(entity_id, text_component_id)` for the status text banner on `local_sub`'s latest
/// live shared Context Radial.
fn find_owned_status_text_target(
    scene: &SceneStore,
    local_sub: &str,
) -> Option<(u32, ComponentId)> {
    let root_eid = *scene.context_radial_roots_for_owner(local_sub).last()?;
    for &child in scene.children_of(Some(root_eid)) {
        let is_status = matches!(
            scene.property(child, fid::NODE_NAME),
            Some(PropValue::Bytes(raw)) if raw.as_slice() == CONTEXT_RADIAL_STATUS_NAME.as_bytes()
        );
        if !is_status {
            continue;
        }
        if let Some(comp) = scene
            .entity_components(child)
            .find(|c| c.kind == ComponentKind::Text && c.enabled)
        {
            return Some((child, comp.id));
        }
    }
    None
}

/// Publish a signed `EditSpawnPrefab` for a shared Context Radial on `…/edit`.
pub fn publish_spawn_shared_context_radial(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    prefab: EditSpawnPrefab,
) -> Result<u64> {
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_spawn_prefab(room_id.as_ref(), base_scene_rev, prefab)
    };
    let op_id = proposal.op_id;
    publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        &wire_cap,
        &room_key,
        room_key_epoch,
        &proposal,
    )?;
    Ok(op_id)
}

/// Despawn all live shared `ContextRadialRoot` subtrees owned by this client without Undo entry.
///
/// Called on close, rebuild, and room leave / session end so no ghost menus remain.
pub fn despawn_owned_context_radials(shared: &SharedState, zenoh: &zenoh::Session) -> usize {
    let Some(local_sub) = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.local_sub.clone())
        .filter(|s| !s.is_empty())
    else {
        return 0;
    };
    let roots = shared
        .scene_store
        .load()
        .context_radial_roots_for_owner(&local_sub);
    let mut despawned = 0usize;
    for eid in roots {
        match publish_despawn_node_no_undo(shared, zenoh, eid) {
            Ok(_) => despawned += 1,
            Err(err) => {
                log::warn!("shared context radial despawn failed entity={eid}: {err:#}");
            }
        }
    }
    despawned
}

/// Execute a [`SharedContextRadialCommand`] on the Zenoh-owning Desktop thread (s-888).
pub fn apply_shared_context_radial_command(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    cmd: SharedContextRadialCommand,
) {
    match cmd {
        SharedContextRadialCommand::OpenOrRebuild {
            center,
            orient,
            canvas_w,
            canvas_h,
            items,
            status,
        } => {
            let _ = despawn_owned_context_radials(shared, zenoh);
            let Some(local_sub) = shared
                .auth
                .lock()
                .ok()
                .and_then(|g| g.local_sub.clone())
                .filter(|s| !s.is_empty())
            else {
                return;
            };
            let Some(prefab) = build_shared_context_radial_prefab(
                center, orient, canvas_w, canvas_h, &items, &status, &local_sub,
            ) else {
                return;
            };
            if let Err(err) = publish_spawn_shared_context_radial(shared, zenoh, prefab) {
                log::warn!("shared context radial spawn failed: {err:#}");
            }
        }
        SharedContextRadialCommand::UpdateStatus(status) => {
            let Some(local_sub) = shared
                .auth
                .lock()
                .ok()
                .and_then(|g| g.local_sub.clone())
                .filter(|s| !s.is_empty())
            else {
                return;
            };
            let scene = shared.scene_store.load();
            if let Some((eid, text_cid)) = find_owned_status_text_target(&scene, &local_sub) {
                if let Err(err) = publish_set_component_field(
                    shared,
                    zenoh,
                    eid,
                    text_cid,
                    fid::UI_TEXT_CONTENT,
                    PropValue::Bytes(status.into_bytes()),
                    Vec::new(),
                ) {
                    log::debug!("shared context radial status update skipped: {err:#}");
                }
            }
        }
        SharedContextRadialCommand::Close => {
            let _ = despawn_owned_context_radials(shared, zenoh);
        }
    }
}
