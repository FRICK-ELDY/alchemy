//! Inventory put-back flows (selected scene meshes and schema v2 subtree Prefabs).
//!
//! Guarantees: every terminal path publishes `Some(ok)` to the inventory mirror and consumes
//! any peer correlation id so XR / Context radial callers never hang.
//! Non-guarantees: removing put-back children from the live room (children remain in scene).

use crate::scene::SharedState;
use crate::system_ui::{DashTab, SystemUi};

/// Save selected scene meshes to Drive as a prefab; children stay in room (x006e).
pub(in crate::surface::desktop) fn inventory_put_back(ui: &mut SystemUi, shared: &SharedState) {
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

/// Put_back terminal: always `Some(ok)` + consume peer correlation after publish (x00ce).
pub(super) fn publish_put_back_outcome(ui: &mut SystemUi, shared: &SharedState, ok: bool) {
    let correlation = ui.state.inventory_put_back_correlation;
    if shared.publish_inventory_mirror_with_vcs(
        ui.state.inventory_nodes.clone(),
        ui.state.inventory_status.clone(),
        ui.state.inventory_vcs.repos.clone(),
        ui.state.inventory_vcs.status.clone(),
        Some(ok),
        correlation,
    ) {
        ui.state.inventory_put_back_correlation = None;
    }
}

/// Shared Inventory Put back / Context Save path (x006e / x00ce).
fn run_put_back_for_entities(ui: &mut SystemUi, shared: &SharedState, entity_ids: &[u32]) {
    let _ = run_put_back_for_entities_result(ui, shared, entity_ids);
}

/// `Ok(status)` on Drive success, `Err(status)` on fail-closed paths (for Context radial UI).
pub(in crate::surface::desktop) fn run_put_back_for_entities_result(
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
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        let msg = format!("put_back blocked: {blocked}");
        log::warn!("inventory put_back blocked by assets operator gate: {blocked}");
        ui.state.inventory_status = msg.clone();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return Err(msg);
    }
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
pub(in crate::surface::desktop) fn run_put_back_subtree_prefab_result(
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
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        let msg = format!("prefab save blocked: {blocked}");
        log::warn!("inventory subtree put_back blocked by assets operator gate: {blocked}");
        ui.state.inventory_status = msg.clone();
        publish_put_back_outcome(ui, shared, false);
        ui.rebuild();
        return Err(msg);
    }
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
