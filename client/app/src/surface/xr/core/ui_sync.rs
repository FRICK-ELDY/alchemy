//! XR SystemUi peer request enqueueing (Worlds / Inventory) and hotswitch UI state sync.
//!
//! Guarantees: maps XR `UiAction`s into Desktop-owned peer request queues without blocking
//! the XR frame loop.
//! Non-guarantees: HTTP/Zenoh peer execution (handled by Desktop host).

use crate::scene::SharedState;
use crate::system_ui::{InventoryPeerRequest, SystemUi, UiAction, WorldsPeerRequest};

pub(super) fn enqueue_worlds_peer(ui: &mut SystemUi, shared: &SharedState, action: UiAction) {
    let req = match action {
        UiAction::WorldsRefresh => {
            let mine_only = ui.state.main_hub_tab == crate::system_ui::MainHubTab::Organizing;
            WorldsPeerRequest::Refresh { mine_only }
        }
        UiAction::JoinRoom => {
            // Push form so Desktop force_pull sees XR-typed home_room_id.
            ui.push_dash_logic(shared);
            WorldsPeerRequest::JoinRoom
        }
        UiAction::WorldsJoinGuest => {
            let Some(room_id) = ui.state.room.worlds_selected.clone() else {
                ui.state.room.worlds_status = "Select a room first".into();
                ui.rebuild();
                return;
            };
            WorldsPeerRequest::JoinGuest { room_id }
        }
        UiAction::WorldsHostRoom => {
            ui.push_dash_logic(shared);
            let Some(room_id) = ui.state.room.worlds_selected.clone() else {
                ui.state.room.worlds_status = "Select a room to host".into();
                ui.rebuild();
                return;
            };
            WorldsPeerRequest::HostRoom { room_id }
        }
        UiAction::WorldsTakeover => {
            ui.push_dash_logic(shared);
            WorldsPeerRequest::Takeover
        }
        UiAction::RoomKick => {
            let target_sub = ui.state.room_kick_sub.trim().to_string();
            if target_sub.is_empty() {
                ui.state.room_kick_status = "Enter a target sub to kick".into();
                ui.mark_dash_form_dirty();
                ui.rebuild();
                return;
            }
            WorldsPeerRequest::Kick { target_sub }
        }
        _ => return,
    };
    match shared.worlds_peer_actions.lock() {
        Ok(mut q) => q.push(req),
        Err(_) => {
            ui.state.room.worlds_status = "worlds peer queue unavailable".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
            ui.rebuild();
            log::warn!("worlds_peer_actions lock poisoned — XR Worlds op dropped");
            return;
        }
    }
    match action {
        UiAction::JoinRoom => {
            ui.state.connection.home_status = "Joining… (Desktop owns HTTP/Zenoh)".into();
            ui.mark_dash_form_dirty();
        }
        UiAction::WorldsRefresh => {
            ui.state.room.worlds_status = "Refreshing… (Desktop owns catalog HTTP)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::WorldsJoinGuest => {
            ui.state.room.worlds_status = "Joining… (Desktop owns HTTP/Zenoh)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::WorldsHostRoom => {
            ui.state.room.worlds_status = "Hosting… (Desktop owns host HTTP/Zenoh)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::WorldsTakeover => {
            ui.state.room.worlds_status = "Taking over… (Desktop owns host HTTP/Zenoh)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::RoomKick => {
            ui.state.room_kick_status = "Kicking… (Desktop owns HTTP)".into();
            ui.mark_dash_form_dirty();
        }
        _ => {}
    }
    ui.rebuild();
}

pub(super) fn enqueue_inventory_peer(ui: &mut SystemUi, shared: &SharedState, action: UiAction) {
    let reqs: Vec<InventoryPeerRequest> = match action {
        // Open loads Drive on Desktop (#431); do not stack Refresh (avoid double HTTP).
        UiAction::InventoryOpen => vec![InventoryPeerRequest::Open],
        UiAction::InventoryRefresh => vec![InventoryPeerRequest::Refresh],
        UiAction::InventoryTakeOut => {
            let Some(i) = ui.state.inventory_selected else {
                ui.state.inventory_status = "select a blob or prefab node first".into();
                ui.rebuild();
                return;
            };
            let Some((node_id, kind, _)) = ui.state.inventory_nodes.get(i) else {
                ui.state.inventory_status = "select a blob or prefab node first".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::TakeOut {
                node_id: node_id.clone(),
                kind: kind.clone(),
            }]
        }
        UiAction::InventoryPutBack => {
            let entity_ids: Vec<u32> = ui
                .state
                .scene_selected
                .iter()
                .filter_map(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid))
                .collect();
            if entity_ids.is_empty() {
                ui.state.inventory_status =
                    "select one or more scene meshes first (Refresh if empty)".into();
                ui.rebuild();
                return;
            }
            vec![InventoryPeerRequest::PutBack {
                entity_ids,
                correlation: None,
            }]
        }
        UiAction::InventoryDespawn => {
            let Some(&i) = ui.state.scene_selected.first() else {
                ui.state.inventory_status = "select a scene mesh first (Refresh if empty)".into();
                ui.rebuild();
                return;
            };
            let Some(&(entity_id, _)) = ui.state.scene_meshes.get(i) else {
                ui.state.inventory_status = "select a scene mesh first (Refresh if empty)".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::Despawn { entity_id }]
        }
        UiAction::RoomSaveChanges => vec![InventoryPeerRequest::RoomSaveChanges],
        UiAction::InventoryVcsPromote => {
            let Some((node_id, _, _)) = ui
                .state
                .inventory_selected
                .and_then(|i| ui.state.inventory_nodes.get(i))
            else {
                ui.state.inventory_vcs.status = "select a prefab node first".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::VcsPromote {
                node_id: node_id.clone(),
            }]
        }
        UiAction::InventoryVcsCommit => {
            let Some((node_id, _, _)) = ui
                .state
                .inventory_selected
                .and_then(|i| ui.state.inventory_nodes.get(i))
            else {
                ui.state.inventory_vcs.status = "select a promoted repo node first".into();
                ui.rebuild();
                return;
            };
            let Some(repo_id) = ui.state.inventory_vcs.repos.get(node_id).cloned() else {
                ui.state.inventory_vcs.status = "promote prefab to VCS first".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::VcsCommit {
                node_id: node_id.clone(),
                repo_id,
                branch: ui.state.inventory_vcs.branch.clone(),
                message: ui.state.inventory_vcs.message.clone(),
            }]
        }
        UiAction::InventoryVcsPush => {
            let Some((node_id, _, _)) = ui
                .state
                .inventory_selected
                .and_then(|i| ui.state.inventory_nodes.get(i))
            else {
                ui.state.inventory_vcs.status = "select a promoted repo node first".into();
                ui.rebuild();
                return;
            };
            let Some(repo_id) = ui.state.inventory_vcs.repos.get(node_id).cloned() else {
                ui.state.inventory_vcs.status = "promote prefab to VCS first".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::VcsPush {
                repo_id,
                branch: ui.state.inventory_vcs.branch.clone(),
            }]
        }
        _ => return,
    };
    match shared.inventory_peer_actions.lock() {
        Ok(mut q) => q.extend(reqs),
        Err(_) => {
            ui.state.inventory_status = "inventory peer queue unavailable".into();
            ui.rebuild();
            log::warn!("inventory_peer_actions lock poisoned — XR Inventory op dropped");
        }
    }
}

pub(super) fn sync_xr_hotswitch_ui(ui: &mut SystemUi, shared: &SharedState) {
    let started = shared.presentation.xr_session_started();
    let auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    let suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    let prev_label = ui.state.hotswitch_label.clone();
    let prev_auto = ui.state.hotswitch_auto;
    let prev_suppressed = ui.state.hotswitch_suppressed;
    let prev_available = ui.state.hotswitch_available;
    ui.state.hotswitch_available = started;
    ui.state.hotswitch_auto = auto;
    ui.state.hotswitch_suppressed = suppressed;
    ui.state.refresh_hotswitch_label();
    let view_changed = prev_auto != auto
        || prev_suppressed != suppressed
        || prev_available != ui.state.hotswitch_available
        || ui.state.hotswitch_label != prev_label;
    if view_changed && ui.state.open {
        ui.rebuild();
    }
}

pub(super) fn cancel_xr_boot_restore(ui: &mut crate::system_ui::SystemUi, shared: &SharedState) {
    if !shared.boot_restore_active() {
        return;
    }
    shared.cancel_boot_restore();
    if ui.state.connection.home_status != crate::api::operator::CHECKING_SIGN_IN_STATUS {
        return;
    }
    let is_step1 = ui.state.connection.shell == crate::system_ui::OnboardingShell::Step1Operator;
    ui.state.connection.home_status = if is_step1 {
        "Choose where to connect"
    } else {
        "Sign in to continue"
    }
    .into();
    ui.mark_dash_logic_dirty();
    ui.push_dash_logic(shared);
    ui.rebuild();
}
