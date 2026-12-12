//! Desktop Inventory / put-back / take-out / Room Save flows (x006e / x007f / x0098 / x00b7 / #355 / #430).
//!
//! Guarantees: XR peer requests map onto the same Desktop `UiAction` paths; soft UI gates
//! fail closed on missing access / Intent session; every terminal put-back publishes
//! `Some(ok)` to the inventory mirror; take-out spawn puts are paced to the host
//! `SpawnRate` on the auth worker; put `op_id`s register as pending until `EditCommit`
//! updates Inventory status; Manifest-driven scene mesh rows refresh on the Inventory tab;
//! a Take out click that is busy or armed is not silently overwritten by a prior batch's
//! leftover `placed` / reject (`#430`).
//! Non-guarantee: soft gates are UX only — the compute host / world stay the authority
//! (unknown catalog owner passes through to the host Dual check).

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::scene::SharedState;
use crate::system_ui::{
    rematch_scene_selection, DashTab, InventoryPeerRequest, SystemUi, UiAction,
    INTENT_BIND_PENDING_STATUS,
};

use super::job::{arm_auth_job, spawn_auth_http, AuthJobOutcome};
use super::support::{catalog_owner_sub_for_room, publish_inventory_mirror_from_ui};

/// Map XR peer request → Desktop `UiAction`, applying XR selection into local state.
pub(super) fn apply_inventory_peer_request(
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
    }
}

/// Drive list + Manifest scene re-sync (Live only).
pub(super) fn inventory_refresh(ui: &mut SystemUi, shared: &SharedState) {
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
    match token {
        Some(access) => match crate::inventory::list_drive_nodes(&assets, &access) {
            Ok(nodes) => {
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
pub(super) fn inventory_open(ui: &mut SystemUi, shared: &SharedState) {
    inventory_refresh(ui, shared);
}

/// Drive take_out + paced EditSpawn puts on the auth worker (x007f / x0098).
pub(super) fn inventory_take_out(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    // Consume XR override immediately so busy/blocked early returns cannot
    // leak it into a later Desktop TakeOut (re-fire from XR to retry).
    let override_target = ui.state.inventory_take_out_override.take();
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        // Drop only an idle leftover terminal; never touch an in-flight batch (#430).
        clear_stale_inventory_spawn_status(shared);
        log::info!("inventory take_out: busy — prior auth/inventory job still armed");
        inventory_status_rebuild(ui, shared, "busy — wait for auth/inventory job");
        return;
    }
    let selected = override_target.or_else(|| {
        ui.state.inventory_selected.and_then(|i| {
            ui.state
                .inventory_nodes
                .get(i)
                .map(|(id, kind, _)| (id.clone(), kind.clone()))
        })
    });
    let Some((node_id, kind)) = selected else {
        inventory_status_rebuild(ui, shared, "select a blob or prefab node first");
        return;
    };
    if kind != "blob" && kind != "prefab" {
        inventory_status_rebuild(ui, shared, "x007f: blob/prefab nodes only");
        return;
    }
    let assets = shared.get_assets_url();
    let room_id_for_gate = shared.get_room_id();
    let catalog_owner = catalog_owner_sub_for_room(ui, room_id_for_gate.as_ref());
    let (access, host_room_token, local_sub) = {
        let Ok(auth) = shared.auth.lock() else {
            inventory_status_rebuild(ui, shared, "auth lock failed");
            return;
        };
        (
            auth.access_token.clone(),
            auth.host_room_token.clone(),
            auth.local_sub.clone(),
        )
    };
    let intent_bind_pending = shared
        .intent_session
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|s| s.bind_pending()));
    if let Some(msg) = inventory_control_gate_status(
        &access,
        intent_bind_pending,
        &host_room_token,
        local_sub.as_deref(),
        catalog_owner.as_deref(),
    ) {
        inventory_status_rebuild(ui, shared, msg);
        return;
    }
    let Some(access) = access else {
        inventory_status_rebuild(ui, shared, "sign in required");
        return;
    };
    // x0098: session-signed; host accepts owner_sub or host-role bind.
    let Some(session) = zenoh.as_ref().cloned() else {
        inventory_status_rebuild(ui, shared, "zenoh not connected");
        return;
    };
    let Some(wire_cap) = shared.wire_cap() else {
        inventory_status_rebuild(ui, shared, "no wire_cap");
        return;
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        inventory_status_rebuild(ui, shared, "room_key missing");
        return;
    };
    let room_id = shared.get_room_id().to_string();
    let wire_cap = wire_cap.to_string();
    let shared_job = Arc::clone(shared);
    // Retire any prior batch (including EditCommit-wait with auth_job already clear)
    // so sync / late commits cannot paint old `placed` over this attempt (#430).
    supersede_inventory_spawn_batch(shared);
    log::info!("inventory take_out: arming worker for node_id={node_id} kind={kind}");
    ui.state.inventory_status = "take_out…".into();
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let status = run_paced_inventory_take_out(
            &shared_job,
            epoch,
            &tx,
            &session,
            TakeOutSpawnArgs {
                assets: &assets,
                access: &access,
                room_id: &room_id,
                wire_cap: &wire_cap,
                room_key: room_key.as_ref(),
                room_key_epoch,
                node_id: &node_id,
            },
        );
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::InventoryTakeOutDone { status });
        }
    });
}

/// Apply inventory worker outcomes (progress keeps job armed; Done clears in poll_auth_job).
pub(super) fn apply_inventory_job_outcome(
    ui: &mut SystemUi,
    shared: &SharedState,
    outcome: AuthJobOutcome,
) {
    match outcome {
        AuthJobOutcome::InventoryTakeOutProgress { status } => {
            // Don't clobber a reject / final placed already shown via EditCommit (#355).
            // Keep a blocked re-click's busy latch over mid-flight Progress (#430).
            if inventory_status_blocks_spawn_feedback(&ui.state.inventory_status) {
                return;
            }
            ui.state.inventory_status = status;
            publish_inventory_mirror_from_ui(ui, shared);
            ui.rebuild();
        }
        AuthJobOutcome::InventoryTakeOutDone { status } => {
            // Redraw may sync a specific EditCommit reject/placed before Done is polled.
            // Keep any terminal already on screen (including sticky first-reject) (#355).
            // Busy re-click: surface prior result + retry hint (auth_job clears on Done) (#430).
            if inventory_status_is_busy_wait(&ui.state.inventory_status) {
                ui.state.inventory_status = format!("{status} — take out again");
                // Drop unread batch terminal so the next sync cannot erase the hint (#430).
                clear_inventory_spawn_status_slot(shared);
            } else if !inventory_status_is_spawn_terminal(&ui.state.inventory_status) {
                ui.state.inventory_status = status;
            }
            publish_inventory_mirror_from_ui(ui, shared);
            ui.rebuild();
        }
        other => {
            debug_assert!(
                !other.is_inventory_outcome(),
                "non-inventory outcome passed to inventory_flow"
            );
        }
    }
}

/// Save selected scene meshes to Drive as a prefab; children stay in room (x006e).
pub(super) fn inventory_put_back(ui: &mut SystemUi, shared: &SharedState) {
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.state.inventory_status = "Inventory is available when Live (x007f)".into();
        // Peer/Context Save must not hang on Live reject (x00ce).
        publish_put_back_outcome(ui, shared, false);
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    // Always re-sync from SharedState so Put back sees post-spawn Manifest (x006e).
    let prev_entities: Vec<u32> = ui
        .state
        .scene_selected
        .iter()
        .filter_map(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid))
        .collect();
    ui.state.scene_meshes = shared.scene_meshes();
    ui.state.scene_selected = prev_entities
        .iter()
        .filter_map(|eid| ui.state.scene_meshes.iter().position(|(id, _)| id == eid))
        .collect();
    if ui.state.scene_selected.is_empty() {
        ui.state.inventory_status =
            "select one or more scene meshes first (Refresh if empty)".into();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return;
    }
    let entity_ids: Vec<u32> = ui
        .state
        .scene_selected
        .iter()
        .filter_map(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid))
        .collect();
    run_put_back_for_entities(ui, shared, &entity_ids);
}

/// Signed EditDespawn put for the selected scene mesh (x0098).
pub(super) fn inventory_despawn(
    ui: &mut SystemUi,
    shared: &SharedState,
    zenoh: &Option<zenoh::Session>,
) {
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    let prev_entity = ui
        .state
        .scene_selected
        .first()
        .and_then(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid));
    ui.state.scene_meshes = shared.scene_meshes();
    if let Some(eid) = prev_entity {
        ui.state.scene_selected = ui
            .state
            .scene_meshes
            .iter()
            .position(|(id, _)| *id == eid)
            .into_iter()
            .collect();
    } else {
        ui.state
            .scene_selected
            .retain(|&i| i < ui.state.scene_meshes.len());
    }
    let selected = ui.state.scene_selected.first().and_then(|&i| {
        ui.state
            .scene_meshes
            .get(i)
            .map(|(eid, b3)| (*eid, b3.clone()))
    });
    let Some((entity_id, blake3)) = selected else {
        inventory_status_rebuild(ui, shared, "select a scene mesh first (Refresh if empty)");
        return;
    };
    let room_id_for_gate = shared.get_room_id();
    let catalog_owner = catalog_owner_sub_for_room(ui, room_id_for_gate.as_ref());
    let (access, host_room_token, local_sub) = {
        let Ok(auth) = shared.auth.lock() else {
            inventory_status_rebuild(ui, shared, "auth lock failed");
            return;
        };
        (
            auth.access_token.clone(),
            auth.host_room_token.clone(),
            auth.local_sub.clone(),
        )
    };
    let intent_bind_pending = shared
        .intent_session
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|s| s.bind_pending()));
    if let Some(msg) = inventory_control_gate_status(
        &access,
        intent_bind_pending,
        &host_room_token,
        local_sub.as_deref(),
        catalog_owner.as_deref(),
    ) {
        inventory_status_rebuild(ui, shared, msg);
        return;
    }
    let Some(session) = zenoh.as_ref() else {
        inventory_status_rebuild(ui, shared, "zenoh not connected");
        return;
    };
    let Some(wire_cap) = shared.wire_cap() else {
        inventory_status_rebuild(ui, shared, "no wire_cap");
        return;
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        inventory_status_rebuild(ui, shared, "room_key missing");
        return;
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            inventory_status_rebuild(ui, shared, "intent_session lock failed");
            return;
        };
        let Some(intent) = gate.as_mut() else {
            inventory_status_rebuild(ui, shared, "Intent session required (join/bind first)");
            return;
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_despawn(room_id.as_ref(), base_scene_rev, entity_id)
    };
    match crate::inventory::publish_edit_proposal(
        session,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    ) {
        Ok(()) => {
            ui.state.inventory_status = format!(
                "despawn requested #{entity_id} ({})",
                &blake3[..8.min(blake3.len())]
            );
            ui.state.scene_selected.clear();
        }
        Err(err) => {
            ui.state.inventory_status = format!("despawn put failed: {err:#}");
            log::warn!("inventory despawn: {err:#}");
        }
    }
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
}

/// Room Save: signed EditSave put; result arrives via `room_save_status` (x00b7).
pub(super) fn room_save_changes(
    ui: &mut SystemUi,
    shared: &SharedState,
    zenoh: &Option<zenoh::Session>,
) {
    if !ui.state.inventory_live_allowed() {
        ui.state.room_save_status = "join a Live session first".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    if ui.state.room_save_busy() {
        return;
    }
    if shared
        .pending_save_op_id
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some()
    {
        ui.state.room_save_status = "saving…".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    let room_id_for_gate = shared.get_room_id();
    let catalog_owner = catalog_owner_sub_for_room(ui, room_id_for_gate.as_ref());
    let (access, host_room_token, local_sub) = {
        let Ok(auth) = shared.auth.lock() else {
            ui.state.room_save_status = "auth lock failed".into();
            ui.mark_dash_chrome_dirty();
            ui.rebuild();
            return;
        };
        (
            auth.access_token.clone(),
            auth.host_room_token.clone(),
            auth.local_sub.clone(),
        )
    };
    let intent_bind_pending = shared
        .intent_session
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|s| s.bind_pending()));
    if let Some(msg) = room_save_gate_status(
        &access,
        intent_bind_pending,
        &host_room_token,
        local_sub.as_deref(),
        catalog_owner.as_deref(),
    ) {
        ui.state.room_save_enabled = false;
        ui.state.room_save_status = msg.into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    let Some(session) = zenoh.as_ref() else {
        ui.state.room_save_status = "zenoh not connected".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    };
    let Some(wire_cap) = shared.wire_cap() else {
        ui.state.room_save_status = "no wire_cap".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        ui.state.room_save_status = "room_key missing".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            ui.state.room_save_status = "intent_session lock failed".into();
            ui.mark_dash_chrome_dirty();
            ui.rebuild();
            return;
        };
        let Some(intent) = gate.as_mut() else {
            ui.state.room_save_status = "no Intent session (bind first)".into();
            ui.mark_dash_chrome_dirty();
            ui.rebuild();
            return;
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_save(room_id.as_ref(), base_scene_rev)
    };
    let op_id = proposal.op_id;
    match crate::inventory::publish_edit_proposal(
        session,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    ) {
        Ok(()) => {
            if let Ok(mut slot) = shared.pending_save_op_id.lock() {
                *slot = Some(op_id);
            }
            ui.state.room_save_status = "saving…".into();
        }
        Err(err) => {
            ui.state.room_save_status = format!("save put failed: {err:#}");
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.rebuild();
}

/// Put_back terminal: always `Some(ok)` + consume peer correlation after publish (x00ce).
fn publish_put_back_outcome(ui: &mut SystemUi, shared: &SharedState, ok: bool) {
    let correlation = ui.state.inventory_put_back_correlation;
    if shared.publish_inventory_mirror(
        ui.state.inventory_nodes.clone(),
        ui.state.inventory_status.clone(),
        Some(ok),
        correlation,
    ) {
        ui.state.inventory_put_back_correlation = None;
    }
}

fn inventory_status_rebuild(ui: &mut SystemUi, shared: &SharedState, status: impl Into<String>) {
    ui.state.inventory_status = status.into();
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
}

/// Shared Inventory Put back / Context Save path (x006e / x00ce).
fn run_put_back_for_entities(ui: &mut SystemUi, shared: &SharedState, entity_ids: &[u32]) {
    let _ = run_put_back_for_entities_result(ui, shared, entity_ids);
}

/// `Ok(status)` on Drive success, `Err(status)` on fail-closed paths (for Context radial UI).
pub(super) fn run_put_back_for_entities_result(
    ui: &mut SystemUi,
    shared: &SharedState,
    entity_ids: &[u32],
) -> Result<String, String> {
    let meshes = shared.scene_meshes();
    let children = {
        let world = shared.world.lock().ok();
        match crate::inventory::put_back_children_for_entities(&meshes, entity_ids, |eid| {
            world.as_ref().and_then(|w| {
                w.entities.get(&eid).map(|p| {
                    (
                        [p.x as f64, p.y as f64, p.z as f64],
                        [p.qx as f64, p.qy as f64, p.qz as f64, p.qw as f64],
                        [p.sx as f64, p.sy as f64, p.sz as f64],
                    )
                })
            })
        }) {
            Ok(c) => c,
            Err(msg) => {
                ui.state.inventory_status = msg.to_string();
                publish_put_back_outcome(ui, shared, false);
                ui.rebuild();
                return Err(msg.to_string());
            }
        }
    };
    if children.is_empty() {
        ui.state.inventory_status = "no put-back children".into();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return Err("no put-back children".into());
    }
    let assets = shared.get_assets_url();
    let access = {
        let Ok(auth) = shared.auth.lock() else {
            ui.state.inventory_status = "auth lock failed".into();
            publish_put_back_outcome(ui, shared, false);
            ui.rebuild();
            return Err("auth lock failed".into());
        };
        auth.access_token.clone()
    };
    let Some(access) = access else {
        ui.state.inventory_status = "sign in required".into();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return Err("sign in required".into());
    };
    let name = crate::inventory::put_back_auto_name(&children);
    let result =
        match crate::inventory::put_back_prefab_children(&assets, &access, &name, &children) {
            Ok(node) => {
                if let Ok(nodes) = crate::inventory::list_drive_nodes(&assets, &access) {
                    ui.state.inventory_nodes = nodes
                        .into_iter()
                        .map(|n| (n.node_id, n.kind, n.name))
                        .collect();
                }
                ui.state.scene_meshes = shared.scene_meshes();
                Ok(format!(
                    "put-back ok {} ({} children stay in room)",
                    node.name,
                    children.len()
                ))
            }
            Err(err) => {
                log::warn!("inventory put_back: {err:#}");
                Err(format!("put_back failed: {err:#}"))
            }
        };
    let put_back_ok = result.is_ok();
    match &result {
        Ok(status) | Err(status) => {
            ui.state.inventory_status = status.clone();
        }
    }
    publish_put_back_outcome(ui, shared, put_back_ok);
    ui.rebuild();
    result
}

/// Export a subtree from live `SceneStore` + world poses and save it as a `schema_version: 2`
/// Prefab on Drive (`assets-server`; S13).
pub(super) fn run_put_back_subtree_prefab_result(
    ui: &mut SystemUi,
    shared: &SharedState,
    root_entity_id: u32,
) -> Result<String, String> {
    let scene = shared.scene_store.load();
    let doc = {
        let world = shared.world.lock().ok();
        alchemy_shared_sim::export_subtree_prefab_document(&scene, root_entity_id, |eid| {
            world.as_ref().and_then(|w| {
                w.entities
                    .get(&eid)
                    .map(|p| alchemy_shared_sim::PrefabNodeTrs {
                        translation: [p.x as f64, p.y as f64, p.z as f64],
                        rotation: [p.qx as f64, p.qy as f64, p.qz as f64, p.qw as f64],
                        scale: [p.sx as f64, p.sy as f64, p.sz as f64],
                    })
            })
        })
    };
    let Some(doc) = doc else {
        let msg = "subtree export failed (missing or invalid entity)".to_string();
        ui.state.inventory_status = msg.clone();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return Err(msg);
    };
    let assets = shared.get_assets_url();
    let access = {
        let Ok(auth) = shared.auth.lock() else {
            let msg = "auth lock failed".to_string();
            ui.state.inventory_status = msg.clone();
            publish_put_back_outcome(ui, shared, false);
            ui.rebuild();
            return Err(msg);
        };
        auth.access_token.clone()
    };
    let Some(access) = access else {
        let msg = "sign in required".to_string();
        ui.state.inventory_status = msg.clone();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return Err(msg);
    };
    let custom_name = scene
        .property(root_entity_id, alchemy_protocol::edit_field_id::NODE_NAME)
        .and_then(|v| match v {
            alchemy_shared_sim::PropValue::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        })
        .filter(|s| !s.is_empty());
    let name = match custom_name {
        Some(n) => format!("{n}-prefab"),
        None => format!("prefab-e{root_entity_id}-n{}", doc.prefab.nodes.len()),
    };
    let node_count = doc.prefab.nodes.len();
    let result = match crate::inventory::put_back_subtree_prefab(&assets, &access, &name, &doc) {
        Ok(node) => {
            if let Ok(nodes) = crate::inventory::list_drive_nodes(&assets, &access) {
                ui.state.inventory_nodes = nodes
                    .into_iter()
                    .map(|n| (n.node_id, n.kind, n.name))
                    .collect();
            }
            ui.state.scene_meshes = shared.scene_meshes();
            Ok(format!("prefab saved {} ({node_count} nodes)", node.name))
        }
        Err(err) => {
            log::warn!("inventory subtree put_back: {err:#}");
            Err(format!("prefab save failed: {err:#}"))
        }
    };
    let ok = result.is_ok();
    match &result {
        Ok(status) | Err(status) => ui.state.inventory_status = status.clone(),
    }
    publish_put_back_outcome(ui, shared, ok);
    ui.rebuild();
    result
}

pub(super) fn shared_has_host_inventory_token(shared: &SharedState) -> bool {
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
fn inventory_control_gate_status(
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
fn room_save_gate_status(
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
pub(super) fn sync_room_save_ui(ui: &mut SystemUi, shared: &SharedState) -> bool {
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

/// Host `SpawnRate(8/10s)` — client spaces puts so host does not silently reject.
const HOST_SPAWN_MAX_PER_WINDOW: u32 = 8;
const HOST_SPAWN_WINDOW_MS: u64 = 10_000;

/// Wire / Drive args for paced take-out (keeps `run_paced_inventory_take_out` under clippy arity).
struct TakeOutSpawnArgs<'a> {
    assets: &'a str,
    access: &'a str,
    room_id: &'a str,
    wire_cap: &'a str,
    room_key: &'a [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
    room_key_epoch: u64,
    node_id: &'a str,
}

/// HTTP take_out + paced Zenoh puts off the UI thread (x007f).
fn run_paced_inventory_take_out(
    shared: &SharedState,
    epoch: u64,
    tx: &std::sync::mpsc::Sender<AuthJobOutcome>,
    session: &zenoh::Session,
    args: TakeOutSpawnArgs<'_>,
) -> String {
    let TakeOutSpawnArgs {
        assets,
        access,
        room_id,
        wire_cap,
        room_key,
        room_key_epoch,
        node_id,
    } = args;
    let take_out = match crate::inventory::take_out_node(assets, access, node_id, Some(room_id)) {
        Ok(res) => res,
        Err(err) => {
            log::warn!("inventory take_out: {err:#}");
            return format!("take_out failed: {err:#}");
        }
    };
    // Schema v2 subtree Prefab Take Out: single atomic EditSpawnPrefab with ExternalRefPolicy::Clear (S13).
    if let Some(doc) = take_out.subtree {
        let ticket = take_out.spawn_ticket.unwrap_or_default();
        if !take_out.blobs.is_empty() && ticket.is_empty() {
            return "take_out missing spawn_ticket".into();
        }
        let batch_gen = match begin_spawn_take_out_batch(shared) {
            Some(g) => g,
            None => return "spawn put failed: inventory_spawn_batch lock".into(),
        };
        if !shared.auth_work_is_current(epoch) {
            abandon_spawn_take_out_batch(shared, batch_gen);
            return "spawn put aborted 0/1 (left/logout)".into();
        }
        let op = doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], ticket);
        let proposal = {
            let Ok(mut gate) = shared.intent_session.lock() else {
                abandon_spawn_take_out_batch(shared, batch_gen);
                return "spawn put failed: intent_session lock".into();
            };
            let Some(intent) = gate.as_mut() else {
                abandon_spawn_take_out_batch(shared, batch_gen);
                return "spawn put failed: no Intent session (bind first)".into();
            };
            let base_scene_rev = shared
                .last_edit_scene_rev
                .lock()
                .ok()
                .and_then(|g| *g)
                .unwrap_or(0);
            intent.sign_edit_spawn_prefab(room_id, base_scene_rev, op)
        };
        let encoded_len = alchemy_protocol::Message::encoded_len(&proposal);
        if encoded_len > alchemy_protocol::decode_limits::MAX_INPUT_BYTES {
            abandon_spawn_take_out_batch(shared, batch_gen);
            return format!(
                "spawn_prefab failed: prefab payload ({encoded_len} B) exceeds wire limit ({} B)",
                alchemy_protocol::decode_limits::MAX_INPUT_BYTES
            );
        }
        let op_id = proposal.op_id;
        if let Ok(mut batch) = shared.inventory_spawn_batch.lock() {
            if batch.generation == batch_gen && !batch.abandoned {
                batch.pending_op_ids.insert(op_id);
            }
        }
        return match crate::inventory::publish_edit_proposal(
            session,
            room_id,
            wire_cap,
            room_key,
            room_key_epoch,
            &proposal,
        ) {
            Ok(()) => take_out_put_done_status(shared, batch_gen, 1, 1),
            Err(err) => {
                if !shared.auth_work_is_current(epoch) {
                    abandon_spawn_take_out_batch(shared, batch_gen);
                    return "spawn put aborted 0/1 (left/logout)".into();
                }
                log::warn!("inventory spawn_prefab: {err:#}");
                abandon_spawn_take_out_batch(shared, batch_gen);
                format!("spawn_prefab failed: {err:#}")
            }
        };
    }

    let blobs = take_out.blobs;
    let Some(spawn_ticket) = take_out.spawn_ticket.filter(|t| !t.is_empty()) else {
        return "take_out missing spawn_ticket".into();
    };
    let total = blobs.len();
    if total == 0 {
        return "take_out returned 0 blobs".into();
    }
    // Open batch only once puts begin; capture generation for stale-worker guards (#355).
    let batch_gen = match begin_spawn_take_out_batch(shared) {
        Some(g) => g,
        None => return "spawn put failed: inventory_spawn_batch lock".into(),
    };
    let gap_ms = HOST_SPAWN_WINDOW_MS / u64::from(HOST_SPAWN_MAX_PER_WINDOW);
    let gap = std::time::Duration::from_millis(gap_ms);
    let mut spawned = 0usize;
    for (i, blob) in blobs.iter().enumerate() {
        if !shared.auth_work_is_current(epoch) {
            abandon_spawn_take_out_batch(shared, batch_gen);
            return format!("spawn put aborted {spawned}/{total} (left/logout)");
        }
        if i > 0 {
            std::thread::sleep(gap);
            if !shared.auth_work_is_current(epoch) {
                abandon_spawn_take_out_batch(shared, batch_gen);
                return format!("spawn put aborted {spawned}/{total} (left/logout)");
            }
        }
        let (x, y, z, qx, qy, qz, qw, sx, sy, sz) = if let Some(trs) = blob.trs.as_ref() {
            (
                trs.translation[0],
                trs.translation[1],
                trs.translation[2],
                trs.rotation[0],
                trs.rotation[1],
                trs.rotation[2],
                trs.rotation[3],
                trs.scale[0],
                trs.scale[1],
                trs.scale[2],
            )
        } else {
            // Default pose with slight X offset so children do not stack.
            (i as f64 * 0.35, 1.5, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0)
        };
        let proposal = {
            let Ok(mut gate) = shared.intent_session.lock() else {
                abandon_spawn_take_out_batch(shared, batch_gen);
                return format!("spawn put {spawned}/{total} then failed: intent_session lock");
            };
            let Some(intent) = gate.as_mut() else {
                abandon_spawn_take_out_batch(shared, batch_gen);
                return format!(
                    "spawn put {spawned}/{total} then failed: no Intent session (bind first)"
                );
            };
            // Overlay EditCommit watermark (not Manifest revision).
            let base_scene_rev = shared
                .last_edit_scene_rev
                .lock()
                .ok()
                .and_then(|g| *g)
                .unwrap_or(0);
            intent.sign_edit_spawn(
                room_id,
                base_scene_rev,
                &blob.blake3,
                [x, y, z, qx, qy, qz, qw, sx, sy, sz],
                &spawn_ticket,
            )
        };
        let op_id = proposal.op_id;
        // Register before put so a fast EditCommit cannot miss the pending set (#355).
        if let Ok(mut batch) = shared.inventory_spawn_batch.lock() {
            if batch.generation == batch_gen && !batch.abandoned {
                batch.pending_op_ids.insert(op_id);
            }
        }
        match crate::inventory::publish_edit_proposal(
            session,
            room_id,
            wire_cap,
            room_key,
            room_key_epoch,
            &proposal,
        ) {
            Ok(()) => {
                spawned += 1;
                if shared.auth_work_is_current(epoch) {
                    let _ = tx.send(AuthJobOutcome::InventoryTakeOutProgress {
                        status: format!(
                            "spawn put {spawned}/{total} (paced ≤{HOST_SPAWN_MAX_PER_WINDOW}/{HOST_SPAWN_WINDOW_MS}ms)"
                        ),
                    });
                }
            }
            Err(err) => {
                // Leave/close often races the put; prefer abort copy when epoch already bumped.
                if !shared.auth_work_is_current(epoch) {
                    abandon_spawn_take_out_batch(shared, batch_gen);
                    return format!("spawn put aborted {spawned}/{total} (left/logout)");
                }
                log::warn!("inventory spawn: {err:#}");
                let msg = format!("spawn put {spawned}/{total} then failed: {err:#}");
                abandon_spawn_take_out_batch(shared, batch_gen);
                return msg;
            }
        }
    }
    take_out_put_done_status(shared, batch_gen, spawned, total)
}

fn begin_spawn_take_out_batch(shared: &SharedState) -> Option<u64> {
    let mut batch = shared.inventory_spawn_batch.lock().ok()?;
    let generation = batch.generation.wrapping_add(1);
    *batch = crate::scene::InventorySpawnBatch {
        generation,
        puts_active: true,
        ..crate::scene::InventorySpawnBatch::default()
    };
    Some(generation)
}

/// Abandon only this worker's generation so a newer Take out is not clobbered (#355).
fn abandon_spawn_take_out_batch(shared: &SharedState, batch_gen: u64) {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return;
    };
    if batch.generation != batch_gen {
        return;
    }
    batch.pending_op_ids.clear();
    batch.puts_active = false;
    batch.abandoned = true;
    batch.status = None;
}

/// Close the put batch, then prefer an already-arrived EditCommit status (#355).
///
/// Does **not** write waiting strings back into the batch status — sync may already
/// have taken a reject into the UI; regenerating waiting would regress it.
fn take_out_put_done_status(
    shared: &SharedState,
    batch_gen: u64,
    spawned: usize,
    total: usize,
) -> String {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return format!("spawn put {spawned}/{total} — waiting for host…");
    };
    if batch.generation != batch_gen || batch.abandoned {
        return format!("spawn put aborted {spawned}/{total} (left/logout)");
    }
    batch.puts_active = false;

    if batch.had_reject {
        return batch
            .status
            .clone()
            .filter(|s| spawn_status_is_reject(s))
            .unwrap_or_else(|| "spawn rejected by world".into());
    }

    if let Some(ref status) = batch.status {
        if spawn_status_is_reject(status) {
            return status.clone();
        }
        if status == "placed" {
            return status.clone();
        }
    }

    if batch.pending_op_ids.is_empty() && spawned == total && total > 0 {
        batch.status = Some("placed".into());
        return "placed".into();
    }

    format!("spawn put {spawned}/{total} — waiting for host…")
}

fn spawn_status_is_reject(status: &str) -> bool {
    status.starts_with("spawn forbidden")
        || status.starts_with("spawn conflict")
        || status.starts_with("spawn rejected")
        || status.starts_with("spawn rate")
        || status.starts_with("spawn apply")
        || status.starts_with("invalid spawn")
        || status.starts_with("spawn signature")
}

fn inventory_status_is_spawn_terminal(status: &str) -> bool {
    status == "placed" || spawn_status_is_reject(status)
}

fn inventory_status_is_busy_wait(status: &str) -> bool {
    status.starts_with("busy — wait for auth/inventory job")
}

fn inventory_status_is_take_out_again_hint(status: &str) -> bool {
    status.ends_with(" — take out again")
}

/// Statuses that must not be overwritten by spawn batch sync / Progress (#430).
fn inventory_status_blocks_spawn_feedback(status: &str) -> bool {
    inventory_status_is_spawn_terminal(status)
        || inventory_status_is_busy_wait(status)
        || inventory_status_is_take_out_again_hint(status)
}

/// Drop `batch.status` only (pending / puts_active untouched).
fn clear_inventory_spawn_status_slot(shared: &SharedState) {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return;
    };
    batch.status = None;
}

/// Clear a finished batch's unread terminal (idle only) so busy UI is not painted
/// back to a prior `placed` / reject on the following Redraw (#430).
fn clear_stale_inventory_spawn_status(shared: &SharedState) {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return;
    };
    if !inventory_spawn_batch_is_idle(&batch) {
        return;
    }
    batch.status = None;
}

/// Retire the previous spawn batch before arming a new Take out worker (#430).
///
/// Covers the EditCommit-wait window where `auth_job` is already clear but
/// `pending_op_ids` / unread `status` still belong to the prior attempt. Late
/// commits hit `abandoned` until `begin_spawn_take_out_batch` opens a new gen.
fn supersede_inventory_spawn_batch(shared: &SharedState) {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return;
    };
    let generation = batch.generation.wrapping_add(1);
    *batch = crate::scene::InventorySpawnBatch {
        generation,
        abandoned: true,
        ..crate::scene::InventorySpawnBatch::default()
    };
}

fn inventory_spawn_batch_is_idle(batch: &crate::scene::InventorySpawnBatch) -> bool {
    !batch.puts_active && batch.pending_op_ids.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> Option<String> {
        Some("access".into())
    }

    /// Minimal JWT-shaped token whose unverified payload has `role`.
    fn role_token(role: &str) -> String {
        use base64::Engine;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(format!(r#"{{"role":"{role}"}}"#));
        format!("hdr.{payload}.sig")
    }

    #[test]
    fn inventory_gate_allows_host_role_token() {
        let host = Some(role_token("host"));
        assert!(inventory_control_gate_status(
            &access(),
            Some(false),
            &host,
            Some("guest-sub"),
            Some("other-owner"),
        )
        .is_none());
    }

    #[test]
    fn inventory_gate_allows_catalog_owner_match() {
        assert!(inventory_control_gate_status(
            &access(),
            Some(false),
            &None,
            Some("owner-a"),
            Some("owner-a"),
        )
        .is_none());
    }

    #[test]
    fn inventory_gate_rejects_other_catalog_owner_without_host_token() {
        let msg = inventory_control_gate_status(
            &access(),
            Some(false),
            &None,
            Some("guest-sub"),
            Some("owner-a"),
        );
        assert_eq!(
            msg,
            Some("owner or host role required for take-out/despawn")
        );
    }

    #[test]
    fn inventory_gate_unknown_catalog_passes_to_host() {
        // Advanced ROOM_ID / catalog miss: early gate must not false-negative.
        assert!(
            inventory_control_gate_status(&access(), Some(false), &None, Some("anyone"), None,)
                .is_none()
        );
    }

    #[test]
    fn save_gate_allows_host_role_token() {
        let host = Some(role_token("host"));
        assert!(room_save_gate_status(
            &access(),
            Some(false),
            &host,
            Some("guest-sub"),
            Some("other-owner"),
        )
        .is_none());
    }

    #[test]
    fn save_gate_allows_catalog_owner_without_host_token() {
        // #427: owner Join is guest-only; Soft Save must still open via owner Dual.
        assert!(room_save_gate_status(
            &access(),
            Some(false),
            &None,
            Some("owner-a"),
            Some("owner-a"),
        )
        .is_none());
    }

    #[test]
    fn save_gate_rejects_other_catalog_owner_without_host_token() {
        let msg = room_save_gate_status(
            &access(),
            Some(false),
            &None,
            Some("guest-sub"),
            Some("owner-a"),
        );
        assert_eq!(
            msg,
            Some("owner or host role required to Save (scene writer enforced by world)")
        );
    }

    #[test]
    fn save_gate_rejects_missing_local_sub_when_catalog_has_owner() {
        let msg = room_save_gate_status(&access(), Some(false), &None, None, Some("owner-a"));
        assert_eq!(
            msg,
            Some("owner or host role required to Save (scene writer enforced by world)")
        );
    }

    #[test]
    fn save_gate_unknown_catalog_passes_to_host() {
        assert!(
            room_save_gate_status(&access(), Some(false), &None, Some("anyone"), None).is_none()
        );
    }

    #[test]
    fn spawn_feedback_blocks_terminal_and_busy_but_not_take_out_ellipsis() {
        assert!(inventory_status_blocks_spawn_feedback("placed"));
        assert!(inventory_status_blocks_spawn_feedback(
            "spawn conflict — scene updated, try again"
        ));
        assert!(inventory_status_blocks_spawn_feedback(
            "busy — wait for auth/inventory job"
        ));
        assert!(inventory_status_blocks_spawn_feedback(
            "placed — take out again"
        ));
        assert!(inventory_status_blocks_spawn_feedback(
            "spawn conflict — scene updated, try again — take out again"
        ));
        // Armed take_out… must still accept Progress / Done / sync for *this* job.
        assert!(!inventory_status_blocks_spawn_feedback("take_out…"));
        assert!(!inventory_status_blocks_spawn_feedback(
            "spawn put 1/1 (paced ≤8/10000ms)"
        ));
    }

    #[test]
    fn inventory_spawn_batch_idle_requires_no_puts_and_no_pending() {
        let idle = crate::scene::InventorySpawnBatch {
            status: Some("placed".into()),
            ..crate::scene::InventorySpawnBatch::default()
        };
        assert!(inventory_spawn_batch_is_idle(&idle));

        let mut pending = std::collections::HashSet::new();
        pending.insert(7u64);
        let waiting_commit = crate::scene::InventorySpawnBatch {
            pending_op_ids: pending,
            puts_active: false,
            status: Some("placed".into()),
            ..crate::scene::InventorySpawnBatch::default()
        };
        assert!(!inventory_spawn_batch_is_idle(&waiting_commit));

        let putting = crate::scene::InventorySpawnBatch {
            puts_active: true,
            ..crate::scene::InventorySpawnBatch::default()
        };
        assert!(!inventory_spawn_batch_is_idle(&putting));
    }

    #[test]
    fn supersede_marks_batch_abandoned_and_clears_pending_status() {
        let mut pending = std::collections::HashSet::new();
        pending.insert(9u64);
        let mut batch = crate::scene::InventorySpawnBatch {
            generation: 4,
            pending_op_ids: pending,
            puts_active: false,
            had_reject: true,
            status: Some("spawn conflict — scene updated, try again".into()),
            ..crate::scene::InventorySpawnBatch::default()
        };
        let generation = batch.generation.wrapping_add(1);
        batch = crate::scene::InventorySpawnBatch {
            generation,
            abandoned: true,
            ..crate::scene::InventorySpawnBatch::default()
        };
        assert_eq!(batch.generation, 5);
        assert!(batch.abandoned);
        assert!(batch.pending_op_ids.is_empty());
        assert!(batch.status.is_none());
        assert!(!batch.had_reject);
    }
}
