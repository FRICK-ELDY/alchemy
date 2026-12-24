//! Inventory soft UI gates, peer request mapping, Drive refresh, and Room Save UI sync.
//!
//! Guarantees: maps XR peer requests to Desktop `UiAction`s, refreshes Drive/scene state,
//! and enforces fail-closed UX soft gates for Take-out/Despawn/Room Save.
//! Non-guarantees: authoritative room/world ACL enforcement (compute host / world decide).

use crate::scene::SharedState;
use crate::system_ui::{
    rematch_scene_selection, DashTab, InventoryPeerRequest, SystemUi, UiAction,
    INTENT_BIND_PENDING_STATUS,
};

use super::put_back::publish_put_back_outcome;
use super::take_out::inventory_status_blocks_spawn_feedback;
use crate::surface::desktop::support::{
    catalog_owner_sub_for_room, publish_inventory_mirror_from_ui,
};

/// Map XR peer request → Desktop `UiAction`, applying XR selection into local state.
pub(in crate::surface::desktop) fn apply_inventory_peer_request(
    ui: &mut SystemUi,
    shared: &SharedState,
    req: &InventoryPeerRequest,
) -> Option<UiAction> {
    match req {
        InventoryPeerRequest::Open => Some(UiAction::InventoryOpen),
        InventoryPeerRequest::Refresh => Some(UiAction::InventoryRefresh),
        InventoryPeerRequest::TakeOut { node_id, kind } => {
            // Override carries ids without injecting a ghost Drive row into the list/mirror.
            ui.state.inventory_take_out_override = Some((node_id.clone(), kind.clone()));
            if let Some(i) = ui
                .state
                .inventory_nodes
                .iter()
                .position(|(id, _, _)| id == node_id)
            {
                ui.state.inventory_selected = Some(i);
            }
            Some(UiAction::InventoryTakeOut)
        }
        InventoryPeerRequest::PutBack {
            entity_ids,
            correlation,
        } => {
            ui.state.scene_meshes = shared.scene_meshes();
            ui.state.scene_selected = rematch_scene_selection(&ui.state.scene_meshes, entity_ids);
            ui.state.inventory_selected = None;
            ui.state.inventory_put_back_correlation = *correlation;
            if ui.state.scene_selected.is_empty() {
                ui.state.inventory_status =
                    "XR put-back: selected meshes not in scene (Refresh / wait Manifest)".into();
                publish_put_back_outcome(ui, shared, false);
                ui.rebuild();
                return None;
            }
            Some(UiAction::InventoryPutBack)
        }
        InventoryPeerRequest::Despawn { entity_id } => {
            ui.state.scene_meshes = shared.scene_meshes();
            ui.state.scene_selected =
                rematch_scene_selection(&ui.state.scene_meshes, &[*entity_id]);
            ui.state.inventory_selected = None;
            if ui.state.scene_selected.is_empty() {
                ui.state.inventory_status =
                    "XR despawn: entity not in scene (Refresh / wait Manifest)".into();
                publish_inventory_mirror_from_ui(ui, shared);
                ui.rebuild();
                return None;
            }
            Some(UiAction::InventoryDespawn)
        }
        InventoryPeerRequest::RoomSaveChanges => Some(UiAction::RoomSaveChanges),
        InventoryPeerRequest::VcsPromote { .. } => {
            ui.state.inventory_vcs.override_req = Some(req.clone());
            Some(UiAction::InventoryVcsPromote)
        }
        InventoryPeerRequest::VcsCommit { .. } => {
            ui.state.inventory_vcs.override_req = Some(req.clone());
            Some(UiAction::InventoryVcsCommit)
        }
        InventoryPeerRequest::VcsPush { .. } => {
            ui.state.inventory_vcs.override_req = Some(req.clone());
            Some(UiAction::InventoryVcsPush)
        }
    }
}

/// Drive list + Manifest scene re-sync (Live only).
pub(in crate::surface::desktop) fn inventory_refresh(ui: &mut SystemUi, shared: &SharedState) {
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    let assets = shared.get_assets_url();
    let token = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let prev_scene: Vec<u32> = ui
        .state
        .scene_selected
        .iter()
        .filter_map(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid))
        .collect();
    ui.state.scene_meshes = shared.scene_meshes();
    // Keep Desktop/XR scene multi-select across Drive Refresh (Open delegates here, #431).
    ui.state.scene_selected = rematch_scene_selection(&ui.state.scene_meshes, &prev_scene);
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        ui.state.inventory_status = format!("refresh blocked: {blocked}");
        log::warn!("inventory refresh blocked by assets operator gate: {blocked}");
        publish_inventory_mirror_from_ui(ui, shared);
        ui.rebuild();
        return;
    }
    match token {
        Some(access) => match crate::inventory::list_drive_nodes(&assets, &access) {
            Ok(nodes) => {
                ui.state.inventory_vcs.repos.clear();
                for n in &nodes {
                    if let Some(repo_id) = n.vcs_repo_id.as_ref().filter(|s| !s.is_empty()) {
                        ui.state
                            .inventory_vcs
                            .repos
                            .insert(n.node_id.clone(), repo_id.clone());
                    }
                }
                ui.state.inventory_nodes = nodes
                    .into_iter()
                    .map(|n| (n.node_id, n.kind, n.name))
                    .collect();
                ui.state.inventory_selected = None;
                ui.state.inventory_status = format!(
                    "{} drive / {} scene",
                    ui.state.inventory_nodes.len(),
                    ui.state.scene_meshes.len()
                );
            }
            Err(err) => {
                ui.state.inventory_status = format!("refresh failed: {err:#}");
                log::warn!("inventory refresh: {err:#}");
            }
        },
        None => {
            ui.state.inventory_status = "sign in required".into();
        }
    }
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
}

/// Inventory tab open: Drive list + scene re-sync (same path as Refresh, #431).
pub(in crate::surface::desktop) fn inventory_open(ui: &mut SystemUi, shared: &SharedState) {
    inventory_refresh(ui, shared);
}

pub(super) fn inventory_status_rebuild(
    ui: &mut SystemUi,
    shared: &SharedState,
    status: impl Into<String>,
) {
    ui.state.inventory_status = status.into();
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
}

pub(in crate::surface::desktop) fn shared_has_host_inventory_token(shared: &SharedState) -> bool {
    shared
        .auth
        .lock()
        .ok()
        .is_some_and(|g| g.host_room_token.is_some())
}

/// Soft UI gate for Take-out/Despawn (x0098). Final auth is always on the compute host.
///
/// Allows when Intent is live and either:
/// - `host_room_token` looks like `role=host` (compute-host Dual path), or
/// - catalog `owner_sub` for the current room matches `local_sub` (owner Dual path), or
/// - catalog has **no** owner row (`catalog_owner_sub == None`) — **intentionally does not
///   early-reject** (Advanced fixed `ROOM_ID`, catalog not loaded, or row missing). Host Dual
///   remains the authority; non-owner may still reach Drive/Zenoh until host rejects.
///
/// Rejects early only when catalog **positively** says another owner and there is no host
/// Token, so known non-owner guests do not burn Drive take_out + Zenoh puts first.
///
/// `intent_bind_pending`: `None` = no Intent session / lock failed; `Some(true)` = bind
/// still in progress; `Some(false)` = session present and not pending.
pub(super) fn inventory_control_gate_status(
    access: &Option<String>,
    intent_bind_pending: Option<bool>,
    host_room_token: &Option<String>,
    local_sub: Option<&str>,
    catalog_owner_sub: Option<&str>,
) -> Option<&'static str> {
    match (access.as_ref(), intent_bind_pending) {
        (None, _) => return Some("sign in required"),
        (Some(_), None) => return Some("Intent session required (join/bind first)"),
        (Some(_), Some(true)) => return Some(INTENT_BIND_PENDING_STATUS),
        _ => {}
    }
    let host_role = host_room_token.as_deref().is_some_and(|t| {
        crate::inventory::room_token_role_unverified(t).as_deref() == Some("host")
    });
    if host_role {
        return None;
    }
    match (local_sub, catalog_owner_sub) {
        (Some(local), Some(owner)) if local == owner => None,
        // Catalog miss / Advanced ROOM_ID: do not early-reject (host Dual decides).
        (_, None) => None,
        _ => Some("owner or host role required for take-out/despawn"),
    }
}

/// Soft Save gate (x00b7 + #427). Final auth is always on the compute host / world.
///
/// Allows when Intent is live and either:
/// - `host_room_token` looks like `role=host` (compute-host Dual path), or
/// - catalog `owner_sub` for the current room matches `local_sub` (owner Dual path), or
/// - catalog has **no** owner row (`catalog_owner_sub == None`) — **intentionally does not
///   early-reject** (Advanced fixed `ROOM_ID`, catalog not loaded, or row missing). Host Dual
///   remains the authority; non-owner may still reach EditSave until host rejects.
///
/// Join stays guest-only (x007c). Host Dual already accepts `sub == scene.owner_sub` for
/// EditSave; world Save still uses the **compute host** HTTP host Token +
/// `active_host ∩ scene_writer` (soft UI cannot see `editor_subs`).
pub(super) fn room_save_gate_status(
    access: &Option<String>,
    intent_bind_pending: Option<bool>,
    host_room_token: &Option<String>,
    local_sub: Option<&str>,
    catalog_owner_sub: Option<&str>,
) -> Option<&'static str> {
    match (access.as_ref(), intent_bind_pending) {
        (None, _) => return Some("sign in required"),
        (Some(_), None) => return Some("Intent session required (join/bind first)"),
        (Some(_), Some(true)) => return Some(INTENT_BIND_PENDING_STATUS),
        _ => {}
    }
    let host_role = host_room_token.as_deref().is_some_and(|t| {
        crate::inventory::room_token_role_unverified(t).as_deref() == Some("host")
    });
    if host_role {
        return None;
    }
    match (local_sub, catalog_owner_sub) {
        (Some(local), Some(owner)) if local == owner => None,
        // Catalog miss / Advanced ROOM_ID: do not early-reject (host Dual decides).
        (_, None) => None,
        _ => Some("owner or host role required to Save (scene writer enforced by world)"),
    }
}

/// Soft Save enable + consume `EditCommit` status from SharedState (x00b7).
/// Also folds Take out spawn status + Inventory scene mesh rows (#355).
/// Marks chrome dirty so XR echoes enable/status via SharedDashLogic.
pub(in crate::surface::desktop) fn sync_room_save_ui(
    ui: &mut SystemUi,
    shared: &SharedState,
) -> bool {
    let mut dirty = false;
    let room_id_for_gate = shared.get_room_id();
    let catalog_owner = catalog_owner_sub_for_room(ui, room_id_for_gate.as_ref());
    let (access, host_room_token, local_sub) = match shared.auth.lock() {
        Ok(auth) => (
            auth.access_token.clone(),
            auth.host_room_token.clone(),
            auth.local_sub.clone(),
        ),
        Err(_) => (None, None, None),
    };
    let intent_bind_pending = shared
        .intent_session
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|s| s.bind_pending()));
    // Live gate matches Inventory / XR (`inventory_live_allowed`), not bare `worlds_in_room`.
    let enabled = ui.state.inventory_live_allowed()
        && room_save_gate_status(
            &access,
            intent_bind_pending,
            &host_room_token,
            local_sub.as_deref(),
            catalog_owner.as_deref(),
        )
        .is_none();
    if ui.state.room_save_enabled != enabled {
        ui.state.room_save_enabled = enabled;
        dirty = true;
    }
    if let Ok(mut slot) = shared.room_save_status.lock() {
        if let Some(status) = slot.take() {
            if ui.state.room_save_status != status {
                ui.state.room_save_status = status;
                dirty = true;
            }
        }
    }
    if let Ok(mut batch) = shared.inventory_spawn_batch.lock() {
        if let Some(status) = batch.status.take() {
            // First terminal on screen wins for the batch (Done/Progress share this rule) (#355).
            // Do not resurrect a prior `placed` over busy (#430). Armed `take_out…` still
            // accepts this job's sync after `begin_spawn_take_out_batch`.
            if inventory_status_blocks_spawn_feedback(&ui.state.inventory_status) {
                // drop
            } else if ui.state.inventory_status != status {
                ui.state.inventory_status = status;
                publish_inventory_mirror_from_ui(ui, shared);
                dirty = true;
            }
        }
    }
    if ui.state.tab == DashTab::Inventory && ui.sync_inventory_scene_meshes(shared) {
        dirty = true;
    }
    if dirty {
        ui.mark_dash_chrome_dirty();
    }
    dirty
}
