//! Background worker for Drive take-out HTTP and paced Zenoh `EditSpawn` / `EditSpawnPrefab` puts.
//!
//! Guarantees: runs off the UI thread, honors host `SpawnRate(8/10s)` pacing, checks auth work
//! epoch before/during puts, and registers `op_id`s before publishing so fast `EditCommit`s match.
//! Non-guarantees: UI status rendering or soft gate checks (see `take_out.rs` / `gates.rs`).

use crate::scene::SharedState;

use super::take_out::{
    abandon_spawn_take_out_batch, begin_spawn_take_out_batch, take_out_put_done_status,
};
use crate::surface::desktop::job::AuthJobOutcome;

/// Host `SpawnRate(8/10s)` — client spaces puts so host does not silently reject.
const HOST_SPAWN_MAX_PER_WINDOW: u32 = 8;
const HOST_SPAWN_WINDOW_MS: u64 = 10_000;

/// Wire / Drive args for paced take-out (keeps `run_paced_inventory_take_out` under clippy arity).
pub(super) struct TakeOutSpawnArgs<'a> {
    pub(super) assets: &'a str,
    pub(super) access: &'a str,
    pub(super) room_id: &'a str,
    pub(super) wire_cap: &'a str,
    pub(super) room_key: &'a [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
    pub(super) room_key_epoch: u64,
    pub(super) node_id: &'a str,
}

/// HTTP take_out + paced Zenoh puts off the UI thread (x007f).
pub(super) fn run_paced_inventory_take_out(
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
    if let Err(blocked) = shared.check_assets_bearer_allowed(assets) {
        log::warn!("inventory take_out worker blocked by assets operator gate: {blocked}");
        return format!("take_out blocked: {blocked}");
    }
    let take_out = match crate::inventory::take_out_node(assets, access, node_id, Some(room_id)) {
        Ok(res) => res,
        Err(err) => {
            log::warn!("inventory take_out: {err:#}");
            return format!("take_out failed: {err:#}");
        }
    };
    // Schema v2 subtree Prefab Take Out: single atomic EditSpawnPrefab with ExternalRefPolicy::Clear (S13).
    if let Some(mut doc) = take_out.subtree {
        let ticket = take_out.spawn_ticket.unwrap_or_default();
        if !take_out.blobs.is_empty() && ticket.is_empty() {
            return "take_out missing spawn_ticket".into();
        }
        // s-1155: stamp `AVATAR_OWNER_SUB = local_sub` when taking out an AvatarRoot prefab from Drive,
        // and warm the local decoded avatar mesh cache so the summoned avatar renders immediately.
        if let Some(avatar_b3) = doc.avatar_root_blake3() {
            let local_sub = shared
                .auth
                .lock()
                .ok()
                .and_then(|g| g.local_sub.clone())
                .filter(|s| !s.is_empty());
            let Some(local_sub) = local_sub else {
                return "take_out avatar failed: sign in required".into();
            };
            if !doc.stamp_avatar_root_owner_sub(&local_sub) {
                return "take_out avatar failed: invalid local_sub".into();
            }
            if shared.avatar_wear.get_skinned_mesh(&avatar_b3).is_none() {
                if let Ok(mesh) = crate::api::equipped_avatar::fetch_avatar_blob_and_decode_checked(
                    &shared.assets_operator_gate,
                    assets,
                    access,
                    &avatar_b3,
                ) {
                    if shared.auth_work_is_current(epoch) {
                        shared.avatar_wear.insert_skinned_mesh(avatar_b3, mesh);
                    }
                }
            }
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
