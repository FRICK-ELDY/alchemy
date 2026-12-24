//! Inventory Drive take-out UI entry, job outcome handling, and spawn batch lifecycle.
//!
//! Guarantees: arms the paced take-out worker on the auth job channel, retires prior spawn
//! batches so stale `placed`/reject statuses cannot overwrite a new attempt (#430), and tracks
//! batch generation / terminal status transitions.
//! Non-guarantees: paced Zenoh put loop execution (see `spawn_worker.rs`).

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::scene::SharedState;
use crate::system_ui::{DashTab, SystemUi};

use super::gates::{inventory_control_gate_status, inventory_status_rebuild};
use super::spawn_worker::{run_paced_inventory_take_out, TakeOutSpawnArgs};
use crate::surface::desktop::job::{arm_auth_job, spawn_auth_http, AuthJobOutcome};
use crate::surface::desktop::support::{
    catalog_owner_sub_for_room, publish_inventory_mirror_from_ui,
};

/// Drive take_out + paced EditSpawn puts on the auth worker (x007f / x0098).
pub(in crate::surface::desktop) fn inventory_take_out(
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
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        log::warn!("inventory take_out blocked by assets operator gate: {blocked}");
        inventory_status_rebuild(ui, shared, format!("take_out blocked: {blocked}"));
        return;
    }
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
pub(in crate::surface::desktop) fn apply_inventory_job_outcome(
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
        AuthJobOutcome::InventoryVcsDone {
            fence,
            node_id,
            promoted_repo_id,
            status,
        } => {
            super::vcs_ops::apply_vcs_job_outcome(
                ui,
                shared,
                fence,
                node_id,
                promoted_repo_id,
                status,
            );
        }
        other => {
            debug_assert!(
                !other.is_inventory_outcome(),
                "non-inventory outcome passed to inventory_flow"
            );
        }
    }
}

pub(super) fn begin_spawn_take_out_batch(shared: &SharedState) -> Option<u64> {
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
pub(super) fn abandon_spawn_take_out_batch(shared: &SharedState, batch_gen: u64) {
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
pub(super) fn take_out_put_done_status(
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
pub(super) fn inventory_status_blocks_spawn_feedback(status: &str) -> bool {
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

pub(super) fn inventory_spawn_batch_is_idle(batch: &crate::scene::InventorySpawnBatch) -> bool {
    !batch.puts_active && batch.pending_op_ids.is_empty()
}
