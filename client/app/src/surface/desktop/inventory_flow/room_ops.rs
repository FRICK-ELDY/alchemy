//! Room-level signed edit proposals from Inventory / Room Save UI (`EditDespawn`, `EditSave`).
//!
//! Guarantees: gates on live session / Intent / room AEAD before signing and publishing
//! `EditDespawn` or `EditSave` over Zenoh, updating UI chrome and mirror state.
//! Non-guarantees: authoritative commit acceptance (compute host / world decide).

use crate::scene::SharedState;
use crate::system_ui::{DashTab, SystemUi};

use super::gates::{
    inventory_control_gate_status, inventory_status_rebuild, room_save_gate_status,
};
use crate::surface::desktop::support::{
    catalog_owner_sub_for_room, publish_inventory_mirror_from_ui,
};

/// Signed EditDespawn put for the selected scene mesh (x0098).
pub(in crate::surface::desktop) fn inventory_despawn(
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
pub(in crate::surface::desktop) fn room_save_changes(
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
