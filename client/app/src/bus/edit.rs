//! EditCommit subscriber (x00b2 / x00b3 / x00f3 SoftLease hint / #355 Take out status).
//!
//! Guarantees: AEAD open as `EditCommit` → decode → **`host_pub` required** (fail-closed,
//! same as Frame/Presence) → verify `host_sig` → update live tip watermark on accept.
//! On accept tip gap (`scene_rev > last+1`) → `fetch_snapshot` and adopt snapshot `scene_rev`.
//! SoftLease holder from Commit → [`crate::soft_lease_hint::SoftLeaseHintTable`] (x00f3).
//! Matching pending Take out `op_id` → [`SharedState::inventory_spawn_batch`] (#355).
//!
//! Non-guarantees: Undo UI; predictive local apply of Reparent/SetField; full offline VCS.

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::verify_edit_commit;
use alchemy_protocol::{EditCatchupRequest, EditCatchupResponse, EditCommit, Message};
use anyhow::{Context, Result};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::frame::fetch_snapshot;
use super::wire::{open_zenoh_payload, seal_zenoh_payload};
use crate::scene::SharedState;

const EDIT_GAP_SNAPSHOT_COOLDOWN: Duration = Duration::from_millis(500);
const EDIT_CATCHUP_GET_TIMEOUT: Duration = Duration::from_millis(500);
/// Upper bound on commits accepted in one `EditCatchupResponse` (mirrors host `MAX_COMMIT_LOG_LEN` · S16).
const MAX_EDIT_CATCHUP_COMMITS: usize = 256;

/// True only when `commit.author_session_pub` matches this client's bound Intent session key.
///
/// Prevents another peer's commit with the same per-client `op_id` (`control_seq`) from
/// accidentally consuming our local `undo_stack`, `pending_light_attach_ops`,
/// `pending_procedural_box_macro_ops`, or `pending_parent_create_ops` entries.
fn is_local_commit_author(shared: &SharedState, commit: &EditCommit) -> bool {
    if commit.author_session_pub.len() != 32 {
        return false;
    }
    let Ok(gate) = shared.intent_session.lock() else {
        return false;
    };
    let Some(intent) = gate.as_ref() else {
        return false;
    };
    commit.author_session_pub.as_slice() == intent.session_pub().as_slice()
}

fn note_undo_commit(shared: &SharedState, commit: &EditCommit, accepted: bool) {
    use crate::spatial_lens::undo_stack::UndoFlightKind;
    if !is_local_commit_author(shared, commit) {
        return;
    }
    let kind = shared.undo_stack.lock().ok().and_then(|mut s| {
        s.resolve_pending_origin(commit);
        s.resolve_in_flight_commit(commit, accepted)
    });
    let Some(kind) = kind else {
        return;
    };
    let verb = match kind {
        UndoFlightKind::Undo => "Undo",
        UndoFlightKind::Redo => "Redo",
    };
    let msg = if accepted {
        format!("{verb} applied")
    } else {
        match commit.reject_reason {
            alchemy_protocol::edit_reject::STALE_PRECONDITION => {
                format!("{verb} conflict (modified by peer)")
            }
            alchemy_protocol::edit_reject::NOT_FOUND => {
                format!("{verb} unavailable (removed or expired)")
            }
            alchemy_protocol::edit_reject::AUTH => {
                format!("{verb} forbidden (locked or view-only)")
            }
            alchemy_protocol::edit_reject::SOFT_LEASE => {
                format!("{verb} blocked (peer editing)")
            }
            _ => format!("{verb} rejected"),
        }
    };
    if let Ok(mut slot) = shared.undo_status.lock() {
        *slot = Some(msg);
    }
}

fn note_soft_lease_hint(shared: &SharedState, commit: &EditCommit) {
    let Ok(mut table) = shared.soft_lease_hints.lock() else {
        return;
    };
    table.note_commit(commit, Instant::now());
}

/// Auto-attach a Light component when a `+L` (`CreateNode { attach_light: true }`) commits (S13).
fn note_pending_light_attach(shared: &SharedState, session: &zenoh::Session, commit: &EditCommit) {
    if !is_local_commit_author(shared, commit) {
        return;
    }
    let should_attach = shared
        .pending_light_attach_ops
        .lock()
        .ok()
        .is_some_and(|mut ops| ops.remove(&commit.op_id));
    if !should_attach || !commit.accepted {
        return;
    }
    let Some(eid) = create_commit_new_entity_id(commit) else {
        return;
    };
    let cid = crate::spatial_lens::undo_stack::allocate_undo_component_id(shared.local_actor_id());
    if let Err(err) = crate::spatial_lens::inspector_edit::publish_attach_component(
        shared,
        session,
        eid,
        cid,
        alchemy_shared_sim::ComponentKind::Light,
    ) {
        log::warn!("auto-attach Light failed for entity {eid}: {err:#}");
    }
}

/// Host-assigned entity id from an accepted CreateNode Commit (s-719 / +L follow-ups).
fn create_commit_new_entity_id(commit: &EditCommit) -> Option<u32> {
    match commit.ops.first().and_then(|o| o.op.as_ref()) {
        Some(alchemy_protocol::edit_op::Op::CreateNode(c)) if c.new_entity_id != 0 => {
            Some(c.new_entity_id)
        }
        _ => None,
    }
}

/// s-736: advance the +B assets/view hierarchy after each Create Commit
/// (host `new_entity_id`; each Create/Attach/SetField is its own Proposal — non-atomic).
fn note_pending_procedural_box_macro(
    shared: &SharedState,
    session: &zenoh::Session,
    commit: &EditCommit,
) {
    use crate::spatial_lens::inspector_edit::{
        procedural_box_empty_child, procedural_box_macro_next_child, publish_attach_component,
        publish_create_node_procedural_box_step, publish_set_component_field,
        ProceduralBoxMacroAwait, PROCEDURAL_BOX_ATTACH_KINDS, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES,
        PROCEDURAL_BOX_MATERIAL_KINDS, PROCEDURAL_BOX_MESH_KINDS, PROCEDURAL_BOX_RENDER_KINDS,
        PROCEDURAL_BOX_ROOT_KINDS,
    };
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, PropValue};

    // Keep flattened Kind list / slot table wired into the hot path (clippy dead_code).
    debug_assert_eq!(PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES.len(), 6);
    debug_assert_eq!(PROCEDURAL_BOX_ATTACH_KINDS.len(), 6);

    if !is_local_commit_author(shared, commit) {
        return;
    }
    let Some(step) = shared
        .pending_procedural_box_macro_ops
        .lock()
        .ok()
        .and_then(|mut ops| ops.remove(&commit.op_id))
    else {
        return;
    };
    if !commit.accepted {
        return;
    }
    let Some(eid) = create_commit_new_entity_id(commit) else {
        log::warn!(
            "procedural-box Create Commit missing usable new_entity_id op_id={}",
            commit.op_id
        );
        return;
    };
    let spawn_xyz = match commit.ops.first().and_then(|o| o.op.as_ref()) {
        Some(alchemy_protocol::edit_op::Op::CreateNode(c)) => [c.x, c.y, c.z],
        _ => [0.0, 1.2, -1.5],
    };
    let actor = shared.local_actor_id();

    let attach_kinds = |owner: u32, kinds: &[ComponentKind]| -> Result<Vec<u64>, anyhow::Error> {
        let mut cids = Vec::with_capacity(kinds.len());
        for &kind in kinds {
            let cid = crate::spatial_lens::undo_stack::allocate_undo_component_id(actor);
            publish_attach_component(shared, session, owner, cid, kind)?;
            cids.push(cid);
        }
        Ok(cids)
    };

    let chain_create = |parent: u32, name: &str, xyz: [f64; 3], next: ProceduralBoxMacroAwait| {
        let op = procedural_box_empty_child(parent, name, xyz);
        if let Err(err) = publish_create_node_procedural_box_step(shared, session, op, next) {
            log::warn!("procedural-box Create `{name}` failed: {err:#}; stopping chain");
        }
    };
    let chain_from =
        |step: &ProceduralBoxMacroAwait, xyz: [f64; 3], next: ProceduralBoxMacroAwait| {
            let Some((parent, name)) = procedural_box_macro_next_child(step, eid) else {
                log::warn!("procedural-box unexpected next_child for {step:?}; stopping");
                return;
            };
            chain_create(parent, name, xyz, next);
        };

    match step {
        ProceduralBoxMacroAwait::BoxRoot => {
            if let Err(err) = attach_kinds(eid, PROCEDURAL_BOX_ROOT_KINDS) {
                log::warn!("procedural-box root Attach failed for {eid}: {err:#}; stopping");
                return;
            }
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::Assets {
                    box_eid: eid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::Assets { box_eid, spawn_xyz } => {
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::View {
                    box_eid,
                    assets_eid: eid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::View {
            box_eid,
            assets_eid,
            spawn_xyz,
        } => {
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::Mesh {
                    box_eid,
                    assets_eid,
                    view_eid: eid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::Mesh {
            box_eid,
            assets_eid,
            view_eid,
            spawn_xyz,
        } => {
            let cids = match attach_kinds(eid, PROCEDURAL_BOX_MESH_KINDS) {
                Ok(c) => c,
                Err(err) => {
                    log::warn!("procedural-box BoxMesh Attach failed for {eid}: {err:#}; stopping");
                    return;
                }
            };
            let mesh_cid = cids[0];
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::Material {
                    box_eid,
                    assets_eid,
                    view_eid,
                    mesh_eid: eid,
                    mesh_cid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::Material {
            box_eid,
            view_eid,
            mesh_cid,
            spawn_xyz,
            ..
        } => {
            let cids = match attach_kinds(eid, PROCEDURAL_BOX_MATERIAL_KINDS) {
                Ok(c) => c,
                Err(err) => {
                    log::warn!(
                        "procedural-box Material Attach failed for {eid}: {err:#}; stopping"
                    );
                    return;
                }
            };
            let material_cid = cids[0];
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::Render {
                    box_eid,
                    view_eid,
                    mesh_cid,
                    material_cid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::Render {
            mesh_cid,
            material_cid,
            ..
        } => {
            let cids = match attach_kinds(eid, PROCEDURAL_BOX_RENDER_KINDS) {
                Ok(c) => c,
                Err(err) => {
                    log::warn!("procedural-box render Attach failed for {eid}: {err:#}; stopping");
                    return;
                }
            };
            let renderer_cid = cids[0];
            if mesh_cid == 0 || material_cid == 0 {
                log::warn!(
                    "procedural-box missing mesh/material ids before MeshRenderer SetField on {eid}"
                );
                return;
            }
            for (field_id, target) in [
                (edit_field_id::MESH_RENDERER_MESH, mesh_cid),
                (edit_field_id::MESH_RENDERER_MATERIAL, material_cid),
            ] {
                if let Err(err) = publish_set_component_field(
                    shared,
                    session,
                    eid,
                    renderer_cid,
                    field_id,
                    PropValue::ComponentRef(target),
                    Vec::new(),
                ) {
                    log::warn!(
                        "procedural-box SetField field={field_id} failed for {eid}: {err:#}"
                    );
                    return;
                }
            }
        }
    }
}

/// After parent-create CreateNode Commit: Reparent child under new entity;
/// on Reparent failure Despawn the orphan Empty (s-717).
fn note_pending_parent_create(shared: &SharedState, session: &zenoh::Session, commit: &EditCommit) {
    if !is_local_commit_author(shared, commit) {
        return;
    }
    let Some(child_entity_id) = shared
        .pending_parent_create_ops
        .lock()
        .ok()
        .and_then(|mut ops| ops.remove(&commit.op_id))
    else {
        return;
    };
    if !commit.accepted {
        return;
    }
    let Some(alchemy_protocol::edit_op::Op::CreateNode(c)) =
        commit.ops.first().and_then(|o| o.op.as_ref())
    else {
        log::warn!(
            "parent-create Commit missing CreateNode op op_id={}",
            commit.op_id
        );
        return;
    };
    if c.new_entity_id == 0 {
        log::warn!(
            "parent-create Commit missing new_entity_id op_id={}",
            commit.op_id
        );
        return;
    }
    let new_parent = c.new_entity_id;
    match crate::spatial_lens::inspector_edit::publish_reparent_node_for_parent_create(
        shared,
        session,
        child_entity_id,
        new_parent,
        false,
    ) {
        Ok(0) => {
            // Already-parented is unexpected for a fresh Empty → treat as failure.
            log::warn!(
                "parent-create Reparent no-op child={} new_parent={}; cleanup orphan",
                child_entity_id,
                new_parent
            );
            cleanup_orphan_parent_create(shared, session, new_parent, child_entity_id);
        }
        Ok(_) => {}
        Err(err) => {
            log::warn!(
                "parent-create Reparent failed child={} new_parent={}: {err:#}; cleanup orphan",
                child_entity_id,
                new_parent
            );
            cleanup_orphan_parent_create(shared, session, new_parent, child_entity_id);
        }
    }
}

/// Remove orphan Empty from a failed parent-create (s-717).
///
/// Order: strip failed Reparent undo → Despawn without undo record → on success strip Create
/// undo. If Despawn publish fails, Create stays undoable so the user can still remove the Empty.
fn cleanup_orphan_parent_create(
    shared: &SharedState,
    session: &zenoh::Session,
    new_parent_entity_id: u32,
    child_entity_id: u32,
) {
    if let Ok(mut stack) = shared.undo_stack.lock() {
        let _ = stack.discard_reparent_record(child_entity_id, new_parent_entity_id);
    }
    match crate::spatial_lens::inspector_edit::publish_despawn_node_no_undo(
        shared,
        session,
        new_parent_entity_id,
    ) {
        Ok(_) => {
            if let Ok(mut stack) = shared.undo_stack.lock() {
                let _ = stack.discard_create_node_record(new_parent_entity_id);
            }
        }
        Err(err) => {
            log::warn!(
                "parent-create orphan despawn failed entity={new_parent_entity_id}: {err:#} (Create undo kept)"
            );
        }
    }
}

/// Parent-create Reparent accepted → select the new Empty parent in Hierarchy (s-717).
fn note_pending_parent_reparent_accept(shared: &SharedState, commit: &EditCommit) {
    if !commit.accepted || !is_local_commit_author(shared, commit) {
        return;
    }
    let Some((new_parent, _child, _retried)) = shared
        .pending_parent_reparent_ops
        .lock()
        .ok()
        .and_then(|mut ops| ops.remove(&commit.op_id))
    else {
        return;
    };
    if new_parent != 0 {
        if let Ok(mut sel) = shared.pending_hierarchy_select.lock() {
            *sel = Some(new_parent);
        }
    }
}

/// SoftLease/RATE かつ未リトライのときだけ true（2 回目以降は孤児 Despawn · s-717）。
fn parent_reparent_reject_should_retry(already_retried: bool, reject_reason: u32) -> bool {
    !already_retried
        && matches!(
            reject_reason,
            alchemy_protocol::edit_reject::SOFT_LEASE | alchemy_protocol::edit_reject::RATE
        )
}

/// If a parent-create follow-up Reparent is rejected, retry SoftLease/RATE once, else cleanup.
fn note_pending_parent_reparent_reject(
    shared: &SharedState,
    session: &zenoh::Session,
    commit: &EditCommit,
) {
    if commit.accepted || !is_local_commit_author(shared, commit) {
        return;
    }
    let Some((new_parent, child, already_retried)) = shared
        .pending_parent_reparent_ops
        .lock()
        .ok()
        .and_then(|mut ops| ops.remove(&commit.op_id))
    else {
        return;
    };
    let retryable = parent_reparent_reject_should_retry(already_retried, commit.reject_reason);
    if retryable {
        // Drop the failed attempt's Undo so a successful retry does not double-stack.
        if let Ok(mut stack) = shared.undo_stack.lock() {
            let _ = stack.discard_reparent_record(child, new_parent);
        }
        match crate::spatial_lens::inspector_edit::publish_reparent_node_for_parent_create(
            shared, session, child, new_parent, true,
        ) {
            Ok(0) => {
                log::warn!(
                    "parent-create Reparent retry no-op child={} new_parent={}; cleanup orphan",
                    child,
                    new_parent
                );
                cleanup_orphan_parent_create(shared, session, new_parent, child);
            }
            Ok(reparent_op_id) => {
                log::info!(
                    "parent-create Reparent retry op_id={} child={} new_parent={}",
                    reparent_op_id,
                    child,
                    new_parent
                );
            }
            Err(err) => {
                log::warn!(
                    "parent-create Reparent retry failed child={} new_parent={}: {err:#}; cleanup orphan",
                    child,
                    new_parent
                );
                cleanup_orphan_parent_create(shared, session, new_parent, child);
            }
        }
        return;
    }
    log::warn!(
        "parent-create Reparent rejected op_id={} reason={} new_parent={}; cleanup orphan",
        commit.op_id,
        commit.reject_reason,
        new_parent
    );
    cleanup_orphan_parent_create(shared, session, new_parent, child);
}

/// Subscribe to `…/edit` and decode host `EditCommit` envelopes (proposals ignored via AEAD kind).
pub fn spawn_edit_commit_subscriber(
    session: zenoh::Session,
    key: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber edit failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-edit-commit".into())
        .spawn(move || {
            log::info!("subscribed to {key} (x00b3 EditCommit)");
            let mut gap_cooldown_until = Instant::now();
            while let Ok(sample) = subscriber.recv() {
                let bytes: ZBytes = sample.payload().clone();
                let payload = match open_zenoh_payload(&shared, AeadKind::EditCommit, &bytes) {
                    Ok((pt, _)) => pt,
                    Err(_) => continue, // EditProposal or AEAD fail
                };
                let Ok(commit) = EditCommit::decode(payload.as_ref()) else {
                    log::warn!("drop EditCommit: decode failed");
                    continue;
                };
                let Some(host_pub) = shared.host_pub.lock().ok().and_then(|g| g.clone()) else {
                    log::warn!("drop EditCommit: host_pub not yet known from Manifest");
                    continue;
                };
                if let Err(err) = verify_edit_commit(&host_pub, &commit) {
                    log::warn!("drop EditCommit: host_sig: {err}");
                    continue;
                }
                if commit.accepted {
                    // `Op::Save` does not bump host `tip` or fold `op_chain_hash`. Handle it on a
                    // dedicated path so it can never advance `last_edit_scene_rev` past a dropped
                    // live edit, while still triggering catchup/snapshot if `commit.scene_rev`
                    // reveals we fell behind.
                    let is_save_only = !commit.ops.is_empty()
                        && commit
                            .ops
                            .iter()
                            .all(|o| matches!(o.op, Some(alchemy_protocol::edit_op::Op::Save(_))));
                    if is_save_only {
                        let prev_rev = shared.last_edit_scene_rev.lock().ok().and_then(|g| *g);
                        if prev_rev.is_some_and(|p| commit.scene_rev > p) {
                            let now = Instant::now();
                            if now >= gap_cooldown_until {
                                gap_cooldown_until = now + EDIT_GAP_SNAPSHOT_COOLDOWN;
                                let room_id = shared.get_room_id();
                                if let Some(wire_cap) = shared.wire_cap() {
                                    let caught_up = match prev_rev {
                                        Some(from_rev) if from_rev > 0 => fetch_edit_catchup(
                                            &session,
                                            room_id.as_ref(),
                                            wire_cap.as_ref(),
                                            &shared,
                                            &host_pub,
                                            from_rev,
                                            commit.scene_rev,
                                        ),
                                        _ => false,
                                    };
                                    if !caught_up {
                                        let _ = fetch_snapshot(
                                            &session,
                                            room_id.as_ref(),
                                            wire_cap.as_ref(),
                                            &shared,
                                        );
                                    }
                                }
                            }
                        }
                        note_save_commit(&shared, &commit, true);
                        log::info!(
                            "EditCommit Save accepted op_id={} scene_rev={}",
                            commit.op_id,
                            commit.scene_rev
                        );
                        continue;
                    }

                    let prev_rev = shared.last_edit_scene_rev.lock().ok().and_then(|g| *g);
                    let gap = edit_scene_rev_gap_from_prev(prev_rev, commit.scene_rev);
                    let mut caught_up_via_log = false;
                    if gap {
                        let now = Instant::now();
                        if now >= gap_cooldown_until {
                            gap_cooldown_until = now + EDIT_GAP_SNAPSHOT_COOLDOWN;
                            let room_id = shared.get_room_id();
                            if let Some(wire_cap) = shared.wire_cap() {
                                let caught_up = match prev_rev {
                                    Some(from_rev) if from_rev > 0 => fetch_edit_catchup(
                                        &session,
                                        room_id.as_ref(),
                                        wire_cap.as_ref(),
                                        &shared,
                                        &host_pub,
                                        from_rev,
                                        commit.scene_rev.saturating_sub(1),
                                    ),
                                    _ => false,
                                };
                                if caught_up {
                                    caught_up_via_log = true;
                                    log::info!(
                                        "EditCommit gap tip={} recovered via incremental edit_log catchup",
                                        commit.scene_rev
                                    );
                                } else {
                                    log::info!(
                                        "EditCommit gap tip={} → full snapshot resync",
                                        commit.scene_rev
                                    );
                                    let _ = fetch_snapshot(
                                        &session,
                                        room_id.as_ref(),
                                        wire_cap.as_ref(),
                                        &shared,
                                    );
                                }
                            }
                        }
                    }
                    // If incremental catchup already applied up through `commit.scene_rev`
                    // (including all post-commit hooks), skip duplicate processing of the
                    // triggering commit.
                    if caught_up_via_log {
                        let cur_rev = shared.last_edit_scene_rev.lock().ok().and_then(|g| *g);
                        if cur_rev.is_some_and(|r| r >= commit.scene_rev) {
                            continue;
                        }
                    }

                    enum CommitApplyOutcome {
                        Applied { is_new_rev: bool, applied: bool },
                        DroppedGap,
                        HashMismatch,
                    }
                    // Atomically validate contiguity & op_chain_hash, advance `(last_edit_scene_rev, last_op_chain_hash)`,
                    // and apply to `scene_store` under one critical section (prevents snapshot/edit races & gap skipping).
                    let outcome = {
                        let mut rev_slot = shared
                            .last_edit_scene_rev
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let mut hash_slot = shared
                            .last_op_chain_hash
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let prev = *rev_slot;
                        if edit_scene_rev_gap_from_prev(prev, commit.scene_rev) {
                            // Unrecovered gap (cooldown or failed catchup/snapshot): drop this out-of-order
                            // commit so `last_edit_scene_rev` and `last_op_chain_hash` never desync.
                            CommitApplyOutcome::DroppedGap
                        } else {
                            let newer = match prev {
                                Some(p) => commit.scene_rev > p,
                                None => true,
                            };
                            let mut mismatch = false;
                            if newer && commit.op_chain_hash.len() == 32 {
                                if prev.is_some_and(|p| commit.scene_rev == p.saturating_add(1)) {
                                    let expected = alchemy_shared_sim::fold_edit_ops_chain(
                                        &hash_slot,
                                        commit.host_epoch,
                                        commit.scene_rev,
                                        &commit.ops,
                                    );
                                    if expected.as_slice() != commit.op_chain_hash.as_slice() {
                                        mismatch = true;
                                    } else {
                                        *hash_slot = expected;
                                    }
                                } else if prev.is_none() && commit.scene_rev == 1 {
                                    let expected = alchemy_shared_sim::fold_edit_ops_chain(
                                        &[0u8; 32],
                                        commit.host_epoch,
                                        commit.scene_rev,
                                        &commit.ops,
                                    );
                                    if expected.as_slice() != commit.op_chain_hash.as_slice() {
                                        mismatch = true;
                                    } else {
                                        *hash_slot = expected;
                                    }
                                } else if prev.is_none() {
                                    hash_slot.copy_from_slice(&commit.op_chain_hash);
                                }
                            }
                            if mismatch {
                                CommitApplyOutcome::HashMismatch
                            } else {
                                if newer {
                                    *rev_slot = Some(commit.scene_rev);
                                }
                                let applied = apply_edit_commit_to_mirror(
                                    &shared.scene_store,
                                    &shared.pending_edits,
                                    &commit,
                                    newer,
                                );
                                CommitApplyOutcome::Applied {
                                    is_new_rev: newer,
                                    applied,
                                }
                            }
                        }
                    };
                    let (is_new_rev, applied) = match outcome {
                        CommitApplyOutcome::Applied {
                            is_new_rev,
                            applied,
                        } => (is_new_rev, applied),
                        CommitApplyOutcome::DroppedGap => {
                            log::debug!(
                                "drop out-of-order EditCommit op_id={} scene_rev={} (unrecovered gap)",
                                commit.op_id,
                                commit.scene_rev
                            );
                            continue;
                        }
                        CommitApplyOutcome::HashMismatch => {
                            let now = Instant::now();
                            if now >= gap_cooldown_until {
                                gap_cooldown_until = now + EDIT_GAP_SNAPSHOT_COOLDOWN;
                                let room_id = shared.get_room_id();
                                if let Some(wire_cap) = shared.wire_cap() {
                                    log::warn!(
                                        "EditCommit op_chain_hash mismatch at scene_rev={} → full snapshot resync",
                                        commit.scene_rev
                                    );
                                    let _ = fetch_snapshot(
                                        &session,
                                        room_id.as_ref(),
                                        wire_cap.as_ref(),
                                        &shared,
                                    );
                                }
                            }
                            continue;
                        }
                    };
                    note_save_commit(&shared, &commit, true);
                    note_spawn_commit(&shared, &commit, true);
                    note_undo_commit(&shared, &commit, true);
                    note_pending_light_attach(&shared, &session, &commit);
                    note_pending_procedural_box_macro(&shared, &session, &commit);
                    note_pending_parent_create(&shared, &session, &commit);
                    note_pending_parent_reparent_accept(&shared, &commit);
                    if is_new_rev && applied {
                        mirror_commit_render_defs(&shared, &commit);
                    }
                    note_soft_lease_hint(&shared, &commit);
                    log::info!(
                        "EditCommit accepted op_id={} scene_rev={} lease_holder={}",
                        commit.op_id,
                        commit.scene_rev,
                        commit.lease_holder_actor_id
                    );
                } else {
                    // APPLY = Ready/queue/barrier fail (tip unchanged) → immediate retry OK.
                    // STALE_PRECONDITION → refresh expected_* / snapshot before retry.
                    let hint = match commit.reject_reason {
                        alchemy_protocol::edit_reject::APPLY => "apply_fail_retry_ok",
                        alchemy_protocol::edit_reject::STALE_PRECONDITION => "stale_refresh_first",
                        alchemy_protocol::edit_reject::SAVE_FORBIDDEN => "save_forbidden",
                        alchemy_protocol::edit_reject::SAVE_CONFLICT => "save_conflict",
                        alchemy_protocol::edit_reject::SOFT_LEASE => "soft_lease",
                        _ => "other",
                    };
                    note_save_commit(&shared, &commit, false);
                    note_spawn_commit(&shared, &commit, false);
                    note_undo_commit(&shared, &commit, false);
                    if is_local_commit_author(&shared, &commit) {
                        if let Ok(mut ops) = shared.pending_light_attach_ops.lock() {
                            ops.remove(&commit.op_id);
                        }
                        if let Ok(mut ops) = shared.pending_procedural_box_macro_ops.lock() {
                            ops.remove(&commit.op_id);
                        }
                        if let Ok(mut ops) = shared.pending_parent_create_ops.lock() {
                            ops.remove(&commit.op_id);
                        }
                    }
                    note_pending_parent_reparent_reject(&shared, &session, &commit);
                    apply_edit_commit_to_mirror(
                        &shared.scene_store,
                        &shared.pending_edits,
                        &commit,
                        false,
                    );
                    note_soft_lease_hint(&shared, &commit);
                    log::info!(
                        "EditCommit rejected op_id={} reason={} scene_rev={} lease_holder={} hint={hint}",
                        commit.op_id,
                        commit.reject_reason,
                        commit.scene_rev,
                        commit.lease_holder_actor_id
                    );
                }
            }
        })
        .context("spawn edit-commit thread")?;
    Ok(())
}

/// True when `tip` skips at least one live_scene_rev after `prev` (0/None = no tip yet).
pub(crate) fn edit_scene_rev_gap_from_prev(prev: Option<u64>, tip: u64) -> bool {
    match prev {
        Some(p) => tip > p.saturating_add(1),
        None => tip > 1,
    }
}

fn mirror_commit_render_defs_no_sync(shared: &SharedState, commit: &EditCommit) {
    for edit_op in &commit.ops {
        match edit_op.op.as_ref() {
            Some(alchemy_protocol::edit_op::Op::Duplicate(d)) => {
                let entity_map: Vec<(u32, u32)> = d
                    .entity_remap
                    .iter()
                    .map(|m| (m.old_entity_id, m.new_entity_id))
                    .collect();
                shared.mirror_duplicate_render_defs(&entity_map);
            }
            Some(alchemy_protocol::edit_op::Op::CreateNode(c)) => {
                shared.mirror_created_node_render_def(c.new_entity_id, c.half_extent, c.flags);
            }
            Some(alchemy_protocol::edit_op::Op::SpawnPrefab(p)) => {
                shared.mirror_spawn_prefab_render_defs(p);
            }
            _ => {}
        }
    }
}

fn mirror_commit_render_defs(shared: &SharedState, commit: &EditCommit) {
    mirror_commit_render_defs_no_sync(shared, commit);
    shared.sync_render_defs_from_scene_store();
}

/// Pre-verify all signatures, contiguity, and `op_chain_hash` folds in [`EditCatchupResponse`] (S16).
///
/// Fail-closed: requires a non-empty commit list bounded by [`MAX_EDIT_CATCHUP_COMMITS`] that
/// reaches at least `min_target_rev` (typically `trigger_commit.scene_rev - 1`), otherwise
/// returns `None` so callers fall back to full `fetch_snapshot`.
pub(crate) fn verify_catchup_response(
    start_rev: u64,
    start_hash: [u8; 32],
    min_target_rev: u64,
    host_pub: &[u8],
    resp: &EditCatchupResponse,
) -> Option<(u64, [u8; 32])> {
    if resp.snapshot_required
        || resp.commits.is_empty()
        || resp.commits.len() > MAX_EDIT_CATCHUP_COMMITS
    {
        return None;
    }
    let mut cur_rev = start_rev;
    let mut cur_hash = start_hash;

    for commit in &resp.commits {
        if !commit.accepted {
            return None;
        }
        if verify_edit_commit(host_pub, commit).is_err() {
            return None;
        }
        let want_rev = cur_rev.checked_add(1)?;
        if commit.scene_rev != want_rev {
            return None;
        }
        if commit.op_chain_hash.len() != 32 {
            return None;
        }
        let next_hash = alchemy_shared_sim::fold_edit_ops_chain(
            &cur_hash,
            commit.host_epoch,
            commit.scene_rev,
            &commit.ops,
        );
        if next_hash.as_slice() != commit.op_chain_hash.as_slice() {
            return None;
        }
        cur_rev = want_rev;
        cur_hash = next_hash;
    }

    if cur_rev < min_target_rev {
        return None;
    }

    if resp.latest_op_chain_hash.len() == 32
        && resp.latest_scene_rev == cur_rev
        && resp.latest_op_chain_hash.as_slice() != cur_hash.as_slice()
    {
        return None;
    }

    Some((cur_rev, cur_hash))
}

/// Verify and apply a contiguous [`EditCatchupResponse`] onto `shared` (S16).
///
/// Fail-closed: returns `false` on `snapshot_required`, empty/incomplete catchup, bad `host_sig`,
/// non-contiguous `scene_rev`, `op_chain_hash` mismatch, or concurrent watermark/generation change
/// (CAS check prevents stale overwrite across snapshot / host-gen rotation / leave).
pub(crate) fn apply_verified_catchup_commits(
    shared: &SharedState,
    session: &zenoh::Session,
    host_pub: &[u8],
    min_target_rev: u64,
    resp: &EditCatchupResponse,
) -> bool {
    let gen_before = shared.bus_generation();
    let (start_rev, start_hash) = {
        let Ok(rev_guard) = shared.last_edit_scene_rev.lock() else {
            return false;
        };
        let Some(rev) = *rev_guard else {
            return false;
        };
        let hash = shared
            .last_op_chain_hash
            .lock()
            .map(|g| *g)
            .unwrap_or([0u8; 32]);
        (rev, hash)
    };

    let Some((cur_rev, cur_hash)) =
        verify_catchup_response(start_rev, start_hash, min_target_rev, host_pub, resp)
    else {
        return false;
    };

    let mut applied_indices: Vec<usize> = Vec::with_capacity(resp.commits.len());
    {
        let Ok(mut rev_slot) = shared.last_edit_scene_rev.lock() else {
            return false;
        };
        let Ok(mut hash_slot) = shared.last_op_chain_hash.lock() else {
            return false;
        };
        // CAS gate: abort without mutating if a newer snapshot, leave, or host rotation raced.
        if shared.bus_generation() != gen_before
            || *rev_slot != Some(start_rev)
            || *hash_slot != start_hash
        {
            return false;
        }
        for (idx, commit) in resp.commits.iter().enumerate() {
            if apply_edit_commit_to_mirror(&shared.scene_store, &shared.pending_edits, commit, true)
            {
                applied_indices.push(idx);
            }
        }
        *rev_slot = Some(cur_rev);
        *hash_slot = cur_hash;
    }

    if !applied_indices.is_empty() {
        for idx in applied_indices {
            mirror_commit_render_defs_no_sync(shared, &resp.commits[idx]);
        }
        shared.sync_render_defs_from_scene_store();
    }
    // Post-commit hooks run after `last_edit_scene_rev` is advanced so auto-attached Light
    // proposals carry the updated `base_scene_rev`.
    for commit in &resp.commits {
        note_save_commit(shared, commit, true);
        note_spawn_commit(shared, commit, true);
        note_undo_commit(shared, commit, true);
        note_pending_light_attach(shared, session, commit);
        note_pending_procedural_box_macro(shared, session, commit);
        note_pending_parent_create(shared, session, commit);
        note_pending_parent_reparent_accept(shared, commit);
        note_soft_lease_hint(shared, commit);
    }
    true
}

/// Query `…/edit_log` for commits strictly after `from_scene_rev` and apply them if contiguous (S16).
///
/// Also used by Interest-enter recovery (P1-1) before falling back to full `…/snapshot`.
pub(crate) fn fetch_edit_catchup(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    shared: &SharedState,
    host_pub: &[u8],
    from_scene_rev: u64,
    min_target_rev: u64,
) -> bool {
    let key = alchemy_protocol::edit_log_key(room_id, wire_cap);
    let req = EditCatchupRequest { from_scene_rev };
    let Ok(sealed_req) = seal_zenoh_payload(shared, AeadKind::EditLog, &req.encode_to_vec()) else {
        return false;
    };
    let Ok(replies) = session
        .get(&key)
        .payload(sealed_req)
        .timeout(EDIT_CATCHUP_GET_TIMEOUT)
        .wait()
    else {
        return false;
    };
    while let Ok(reply) = replies.recv() {
        let Ok(sample) = reply.result() else {
            continue;
        };
        let Ok((plain, _)) = open_zenoh_payload(shared, AeadKind::EditLog, sample.payload()) else {
            continue;
        };
        let Ok(resp) = EditCatchupResponse::decode(plain.as_ref()) else {
            continue;
        };
        if apply_verified_catchup_commits(shared, session, host_pub, min_target_rev, &resp) {
            return true;
        }
    }
    false
}

/// If `commit.op_id` matches a pending Room Save, publish Dash status (x00b7).
///
/// Writes status first, then compare-and-clears `pending_save_op_id` only while it still
/// equals `commit.op_id`. Status lock failure leaves pending set so busy stays (no
/// silent unlock to a stuck `saving…` with pending already cleared).
fn note_save_commit(shared: &SharedState, commit: &EditCommit, accepted: bool) {
    let matches = match shared.pending_save_op_id.lock() {
        Ok(g) => *g == Some(commit.op_id),
        Err(_) => return,
    };
    if !matches {
        return;
    }

    let status = if accepted {
        "saved".to_string()
    } else {
        match commit.reject_reason {
            alchemy_protocol::edit_reject::SAVE_FORBIDDEN => {
                "forbidden — active host must be scene writer (owner/editor)".into()
            }
            alchemy_protocol::edit_reject::SAVE_CONFLICT => "conflict — try Save again".into(),
            alchemy_protocol::edit_reject::CYCLE => "cycle — parent loop rejected".into(),
            alchemy_protocol::edit_reject::PAYLOAD => "invalid save patch".into(),
            alchemy_protocol::edit_reject::WORLD => "save failed — try again".into(),
            alchemy_protocol::edit_reject::AUTH => "forbidden — not authorized".into(),
            other => format!("save rejected (reason={other})"),
        }
    };
    let Ok(mut slot) = shared.room_save_status.lock() else {
        return;
    };
    *slot = Some(status);
    drop(slot);

    if let Ok(mut pending) = shared.pending_save_op_id.lock() {
        if *pending == Some(commit.op_id) {
            *pending = None;
        }
    }
}

/// Inventory-facing short status for a Take out / spawn reject reason (#355).
pub(crate) fn spawn_reject_status(reason: u32) -> String {
    match reason {
        alchemy_protocol::edit_reject::AUTH => "spawn forbidden (403)".into(),
        alchemy_protocol::edit_reject::RATE => "spawn rate limited".into(),
        alchemy_protocol::edit_reject::STALE_PRECONDITION => {
            "spawn conflict — scene updated, try again".into()
        }
        alchemy_protocol::edit_reject::WORLD => "spawn rejected by world".into(),
        alchemy_protocol::edit_reject::APPLY => "spawn apply failed — retry".into(),
        alchemy_protocol::edit_reject::PAYLOAD => "invalid spawn payload".into(),
        alchemy_protocol::edit_reject::SIG => "spawn signature rejected".into(),
        other => format!("spawn rejected (reason={other})"),
    }
}

/// If `commit.op_id` is a pending Take out spawn, publish Inventory status (#355).
///
/// Accept with remaining pending → `placed — N pending`; last accept after puts
/// finish → `placed`. While paced puts are still open, never claim final `placed`
/// even if the pending set is momentarily empty.
/// Reject clears that op and surfaces a short reason (other pending may still settle).
fn note_spawn_commit(shared: &SharedState, commit: &EditCommit, accepted: bool) {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return;
    };
    if batch.abandoned {
        return;
    }
    if !batch.pending_op_ids.remove(&commit.op_id) {
        return;
    }
    let remaining = batch.pending_op_ids.len();

    if !accepted {
        if !batch.had_reject {
            batch.had_reject = true;
            batch.status = Some(spawn_reject_status(commit.reject_reason));
        }
        return;
    }

    // Keep the first reject visible for the batch (#355).
    if batch.had_reject {
        return;
    }

    batch.status = Some(if remaining == 0 && !batch.puts_active {
        "placed".to_string()
    } else if remaining == 0 {
        "spawn accepted — putting more…".to_string()
    } else {
        format!("placed — {remaining} pending")
    });
}

/// Reconcile a verified `EditCommit` against [`SharedState::scene_store`] and
/// [`SharedState::pending_edits`] (S2).
///
/// - On `accepted == true` and `is_new_rev == true`: applies all sparse ops carried
///   in `commit.ops` (covering both local and remote peers in one clone-on-write
///   generation) and publishes the new generation **before** removing `commit.op_id`
///   from `pending_edits` (zero visibility gap / flicker).
/// - On `accepted == true` and `is_new_rev == false` (duplicate / stale redelivery):
///   skips mutating `scene_store` so stale commits cannot rewind newer state, and
///   still clears `commit.op_id` from `pending_edits`.
/// - On `accepted == false`: drops `commit.op_id` from `pending_edits` so UI and
///   rendering automatically roll back to the confirmed `SceneStore` generation.
pub(crate) fn apply_edit_commit_to_mirror(
    scene_store: &alchemy_shared_sim::SceneStoreSnapshot,
    pending_edits: &std::sync::Mutex<crate::pending_edits::PendingEditOverlay>,
    commit: &EditCommit,
    is_new_rev: bool,
) -> bool {
    use alchemy_protocol::edit_op::Op;
    use alchemy_shared_sim::{lookup_field_spec, CrdtOp, OpTimestamp};

    if !commit.accepted {
        pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(commit.op_id);
        return false;
    }

    let mut applied = false;
    if is_new_rev && !commit.ops.is_empty() {
        scene_store.update_if_changed(|store| {
            let mut changed = false;
            for edit_op in &commit.ops {
                let Some(ref op) = edit_op.op else {
                    continue;
                };
                let ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
                match op {
                    Op::SetField(f) => {
                        let Some(spec) = lookup_field_spec(f.field_id) else {
                            continue;
                        };
                        let Some(value) = spec.decode_and_validate(&f.value) else {
                            continue;
                        };
                        let crdt_op = if f.component_id > 0 {
                            CrdtOp::SetComponentProperty {
                                ts,
                                component_id: f.component_id,
                                prop_key: f.field_id,
                                value,
                            }
                        } else {
                            CrdtOp::SetProperty {
                                ts,
                                node: f.entity_id,
                                prop_key: f.field_id,
                                value,
                            }
                        };
                        if store.apply_sparse(crdt_op).is_success() {
                            changed = true;
                        }
                    }
                    Op::Reparent(r) => {
                        let new_parent =
                            (r.new_parent_entity_id != 0).then_some(r.new_parent_entity_id);
                        if store
                            .apply_sparse(CrdtOp::MoveNode {
                                ts,
                                node: r.child_entity_id,
                                new_parent,
                            })
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::Despawn(d) => {
                        // Mirror host LiveEditLedger::note_despawn: evacuate direct children
                        // before moving to TRASH_ENTITY_ID so parent links stay aligned.
                        if store.move_to_trash_sparse(d.entity_id, ts).is_ok() {
                            changed = true;
                        }
                    }
                    Op::AttachComponent(a) => {
                        if let Ok(kind_u16) = u16::try_from(a.component_kind) {
                            if let Some(kind) =
                                alchemy_shared_sim::ComponentKind::from_u16(kind_u16)
                            {
                                if store
                                    .apply_sparse(CrdtOp::AttachComponent {
                                        ts,
                                        component_id: a.component_id,
                                        owner: a.entity_id,
                                        kind,
                                    })
                                    .is_success()
                                {
                                    changed = true;
                                }
                            }
                        }
                    }
                    Op::DetachComponent(d) => {
                        if store
                            .apply_sparse(CrdtOp::DetachComponent {
                                ts,
                                component_id: d.component_id,
                            })
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::SetComponentEnabled(e) => {
                        if store
                            .apply_sparse(CrdtOp::SetComponentEnabled {
                                ts,
                                component_id: e.component_id,
                                enabled: e.enabled,
                            })
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::Duplicate(d) => {
                        let entity_map: Vec<(u32, u32)> = d
                            .entity_remap
                            .iter()
                            .map(|m| (m.old_entity_id, m.new_entity_id))
                            .collect();
                        let component_map: Vec<(u64, u64)> = d
                            .component_remap
                            .iter()
                            .map(|m| (m.old_component_id, m.new_component_id))
                            .collect();
                        if let Some(prefab) =
                            alchemy_shared_sim::export_subtree_prefab(store, d.source_entity_id)
                        {
                            if let Some(plan) = alchemy_shared_sim::remap_subtree_with_fixed_map(
                                &prefab,
                                None,
                                &entity_map,
                                &component_map,
                                alchemy_shared_sim::ExternalRefPolicy::Keep,
                                ts,
                            ) {
                                if alchemy_shared_sim::apply_duplicate_plan_sparse(store, &plan) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    Op::CreateNode(c) => {
                        if c.new_entity_id != 0 {
                            let parent = (c.parent_entity_id != 0).then_some(c.parent_entity_id);
                            if store
                                .apply_sparse(CrdtOp::SpawnNode {
                                    ts,
                                    node: c.new_entity_id,
                                    parent,
                                })
                                .is_success()
                            {
                                changed = true;
                                let _ = store.apply_sparse(CrdtOp::SetProperty {
                                    ts,
                                    node: c.new_entity_id,
                                    prop_key: alchemy_protocol::edit_field_id::FLAGS,
                                    value: alchemy_shared_sim::PropValue::U32(c.flags),
                                });
                                let _ = store.apply_sparse(CrdtOp::SetProperty {
                                    ts,
                                    node: c.new_entity_id,
                                    prop_key: alchemy_protocol::edit_field_id::PRIMITIVE_KIND,
                                    value: alchemy_shared_sim::PropValue::U32(c.primitive_kind),
                                });
                                let _ = store.apply_sparse(CrdtOp::SetProperty {
                                    ts,
                                    node: c.new_entity_id,
                                    prop_key: alchemy_protocol::edit_field_id::NODE_ACTIVE,
                                    value: alchemy_shared_sim::PropValue::Bool(true),
                                });
                                if c.half_extent > 0.0 && c.half_extent.is_finite() {
                                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                                        ts,
                                        node: c.new_entity_id,
                                        prop_key: alchemy_protocol::edit_field_id::HALF_EXTENT,
                                        value: alchemy_shared_sim::PropValue::F32(c.half_extent),
                                    });
                                }
                                if !c.name.is_empty() {
                                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                                        ts,
                                        node: c.new_entity_id,
                                        prop_key: alchemy_protocol::edit_field_id::NODE_NAME,
                                        value: alchemy_shared_sim::PropValue::Bytes(
                                            c.name.as_bytes().to_vec(),
                                        ),
                                    });
                                }
                            }
                        }
                    }
                    Op::RestoreFromTrash(r) => {
                        let parent =
                            (r.restore_parent_entity_id != 0).then_some(r.restore_parent_entity_id);
                        if store
                            .restore_from_trash_sparse(r.entity_id, parent, ts)
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::SpawnPrefab(p) => {
                        let entity_map: Vec<(u32, u32)> = p
                            .entity_remap
                            .iter()
                            .map(|m| (m.old_entity_id, m.new_entity_id))
                            .collect();
                        let component_map: Vec<(u64, u64)> = p
                            .component_remap
                            .iter()
                            .map(|m| (m.old_component_id, m.new_component_id))
                            .collect();
                        if let Some(doc) =
                            alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(p)
                        {
                            let new_root_parent =
                                (p.parent_entity_id != 0).then_some(p.parent_entity_id);
                            if let Some(plan) = alchemy_shared_sim::remap_subtree_with_fixed_map(
                                &doc.prefab,
                                Some(new_root_parent),
                                &entity_map,
                                &component_map,
                                alchemy_shared_sim::ExternalRefPolicy::Clear,
                                ts,
                            ) {
                                if alchemy_shared_sim::apply_duplicate_plan_sparse(store, &plan) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    // Spawned entities arrive via host Manifest refresh (`seed_scene_store_from_manifest`);
                    // EditSpawn does not carry the host-assigned entity_id.
                    Op::Spawn(_) | Op::Save(_) => {}
                }
            }
            applied = changed;
            changed
        });
    }

    pending_edits
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(commit.op_id);
    applied
}

#[cfg(test)]
mod tests {
    use super::{
        apply_edit_commit_to_mirror, edit_scene_rev_gap_from_prev,
        parent_reparent_reject_should_retry, spawn_reject_status,
    };
    use crate::pending_edits::{PendingEditOp, PendingEditOverlay};
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::{
        edit_field_id, edit_reject, encode_f32, encode_flags, EditCommit, EditOp, EditSetField,
    };
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, PropValue, SceneStore, SceneStoreSnapshot};
    use std::sync::Mutex;

    #[test]
    fn s717_parent_reparent_retry_only_once_on_soft_lease_or_rate() {
        assert!(parent_reparent_reject_should_retry(
            false,
            edit_reject::SOFT_LEASE
        ));
        assert!(parent_reparent_reject_should_retry(
            false,
            edit_reject::RATE
        ));
        assert!(!parent_reparent_reject_should_retry(
            true,
            edit_reject::SOFT_LEASE
        ));
        assert!(!parent_reparent_reject_should_retry(
            true,
            edit_reject::RATE
        ));
        assert!(!parent_reparent_reject_should_retry(
            false,
            edit_reject::STALE_PRECONDITION
        ));
        assert!(!parent_reparent_reject_should_retry(
            false,
            edit_reject::APPLY
        ));
    }

    #[test]
    fn scene_rev_gap_triggers_when_skipping() {
        assert!(edit_scene_rev_gap_from_prev(None, 2));
        assert!(!edit_scene_rev_gap_from_prev(None, 1));
        assert!(!edit_scene_rev_gap_from_prev(Some(5), 6));
        assert!(edit_scene_rev_gap_from_prev(Some(5), 7));
    }

    #[test]
    fn watermark_max_is_monotonic() {
        let slot = Mutex::new(Some(3u64));
        let tip = 5u64;
        let mut g = slot.lock().unwrap();
        *g = Some(g.unwrap().max(tip));
        assert_eq!(*g, Some(5));
    }

    #[test]
    fn spawn_reject_status_maps_403_409_world() {
        assert_eq!(
            spawn_reject_status(alchemy_protocol::edit_reject::AUTH),
            "spawn forbidden (403)"
        );
        assert_eq!(
            spawn_reject_status(alchemy_protocol::edit_reject::STALE_PRECONDITION),
            "spawn conflict — scene updated, try again"
        );
        assert_eq!(
            spawn_reject_status(alchemy_protocol::edit_reject::WORLD),
            "spawn rejected by world"
        );
    }

    #[test]
    fn accept_commit_publishes_mirror_and_clears_pending() {
        let mut init = SceneStore::new();
        assert!(init.seed_node(10, None));
        let scene_store = SceneStoreSnapshot::new(init);
        let pending_edits = Mutex::new(PendingEditOverlay::default());
        pending_edits.lock().unwrap().push(
            77,
            PendingEditOp::SetNodeField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_METALLIC,
                value: PropValue::F32(0.75),
            },
        );

        let before = scene_store.load();
        assert_eq!(before.property(10, edit_field_id::MATERIAL_METALLIC), None);

        let commit = EditCommit {
            op_id: 77,
            accepted: true,
            scene_rev: 1,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: edit_field_id::MATERIAL_METALLIC,
                    value: encode_f32(0.75).to_vec(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            }],
            ..Default::default()
        };
        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit, true);

        // Previous Arc remains isolated; new Arc has the confirmed value.
        assert_eq!(before.property(10, edit_field_id::MATERIAL_METALLIC), None);
        let after = scene_store.load();
        assert_eq!(
            after.property(10, edit_field_id::MATERIAL_METALLIC),
            Some(&PropValue::F32(0.75))
        );
        assert!(pending_edits.lock().unwrap().is_empty());

        // Remote peer commit (op_id not in local pending_edits) also updates mirror.
        let remote_commit = EditCommit {
            op_id: 999,
            accepted: true,
            scene_rev: 2,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: edit_field_id::FLAGS,
                    value: encode_flags(5).to_vec(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            }],
            ..Default::default()
        };
        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &remote_commit, true);
        assert_eq!(
            scene_store.load().property(10, edit_field_id::FLAGS),
            Some(&PropValue::U32(5))
        );

        // Stale/duplicate redelivery (is_new_rev = false) must not rewind newer mirror state.
        let stale_commit = EditCommit {
            op_id: 1000,
            accepted: true,
            scene_rev: 1,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: edit_field_id::FLAGS,
                    value: encode_flags(0).to_vec(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            }],
            ..Default::default()
        };
        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &stale_commit, false);
        assert_eq!(
            scene_store.load().property(10, edit_field_id::FLAGS),
            Some(&PropValue::U32(5))
        );
    }

    #[test]
    fn reject_commit_drops_pending_without_polluting_mirror() {
        let mut init = SceneStore::new();
        assert!(init.seed_node(10, None));
        let _ = init.apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(10, 0),
            node: 10,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(1),
        });
        let scene_store = SceneStoreSnapshot::new(init);
        let pending_edits = Mutex::new(PendingEditOverlay::default());
        pending_edits.lock().unwrap().push(
            88,
            PendingEditOp::SetNodeField {
                entity_id: 10,
                field_id: edit_field_id::FLAGS,
                value: PropValue::U32(99),
            },
        );

        let commit = EditCommit {
            op_id: 88,
            accepted: false,
            reject_reason: alchemy_protocol::edit_reject::SOFT_LEASE,
            scene_rev: 1,
            ..Default::default()
        };
        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit, false);

        // Pending overlay is cleared (automatic rollback); confirmed mirror stays untouched.
        assert!(pending_edits.lock().unwrap().is_empty());
        let mirror = scene_store.load();
        assert_eq!(
            mirror.property(10, edit_field_id::FLAGS),
            Some(&PropValue::U32(1))
        );
    }

    #[test]
    fn component_set_field_converges_independently_for_two_same_kind_lights_and_rolls_back_on_reject(
    ) {
        use alchemy_shared_sim::ComponentKind;

        let mut init = SceneStore::new();
        assert!(init.seed_node(10, None));
        assert!(init
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 0),
                component_id: 1001,
                owner: 10,
                kind: ComponentKind::Light,
            })
            .is_success());
        assert!(init
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(2, 0),
                component_id: 1002,
                owner: 10,
                kind: ComponentKind::Light,
            })
            .is_success());
        let scene_store = SceneStoreSnapshot::new(init);
        let pending_edits = Mutex::new(PendingEditOverlay::default());

        // Pending edit on Light A (1001) only.
        pending_edits.lock().unwrap().push(
            501,
            PendingEditOp::SetComponentField {
                entity_id: 10,
                component_id: 1001,
                field_id: edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(25.0),
            },
        );
        let commit_ok = EditCommit {
            op_id: 501,
            accepted: true,
            scene_rev: 1,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: edit_field_id::LIGHT_RANGE,
                    value: encode_f32(25.0).to_vec(),
                    expected_value_hash: vec![],
                    component_id: 1001,
                })),
            }],
            ..Default::default()
        };
        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit_ok, true);

        let mirror = scene_store.load();
        assert_eq!(
            mirror.component_property(1001, edit_field_id::LIGHT_RANGE),
            Some(&PropValue::F32(25.0))
        );
        assert_eq!(
            mirror.component_property(1002, edit_field_id::LIGHT_RANGE),
            None
        );
        assert!(pending_edits.lock().unwrap().is_empty());

        // Reject on Light B (1002) clears pending overlay without mutating mirror.
        pending_edits.lock().unwrap().push(
            502,
            PendingEditOp::SetComponentField {
                entity_id: 10,
                component_id: 1002,
                field_id: edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(40.0),
            },
        );
        let commit_rej = EditCommit {
            op_id: 502,
            accepted: false,
            reject_reason: alchemy_protocol::edit_reject::SOFT_LEASE,
            scene_rev: 1,
            ..Default::default()
        };
        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit_rej, false);
        assert!(pending_edits.lock().unwrap().is_empty());
        assert_eq!(
            scene_store
                .load()
                .component_property(1002, edit_field_id::LIGHT_RANGE),
            None
        );
    }

    #[test]
    fn accepted_duplicate_commit_replays_fixed_remap_in_client_mirror() {
        let scene_store = SceneStoreSnapshot::default();
        let pending_edits = Mutex::new(PendingEditOverlay::default());

        let mut init = SceneStore::new();
        assert!(init.seed_node(10, None));
        assert!(init.seed_node(11, Some(10)));
        assert!(init
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 0),
                component_id: 100,
                owner: 10,
                kind: alchemy_shared_sim::ComponentKind::Light,
            })
            .is_success());
        assert!(init
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(2, 0),
                node: 10,
                prop_key: 9001,
                value: PropValue::EntityRef(11),
            })
            .is_success());
        assert!(init
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(3, 0),
                node: 11,
                prop_key: 9002,
                value: PropValue::ComponentRef(100),
            })
            .is_success());
        scene_store.publish(init);

        let commit = EditCommit {
            op_id: 700,
            accepted: true,
            scene_rev: 5,
            ops: vec![EditOp {
                op: Some(Op::Duplicate(alchemy_protocol::EditDuplicate {
                    source_entity_id: 10,
                    offset_x: 0.6,
                    offset_y: 0.0,
                    offset_z: 0.0,
                    new_root_entity_id: 20,
                    entity_remap: vec![
                        alchemy_protocol::DuplicateEntityMapping {
                            old_entity_id: 10,
                            new_entity_id: 20,
                        },
                        alchemy_protocol::DuplicateEntityMapping {
                            old_entity_id: 11,
                            new_entity_id: 21,
                        },
                    ],
                    component_remap: vec![alchemy_protocol::DuplicateComponentMapping {
                        old_component_id: 100,
                        new_component_id: 200,
                    }],
                })),
            }],
            ..Default::default()
        };

        apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit, true);
        let snap = scene_store.load();
        assert_eq!(snap.parent(21), Some(20));
        assert_eq!(snap.property(20, 9001), Some(&PropValue::EntityRef(21)));
        assert_eq!(snap.property(21, 9002), Some(&PropValue::ComponentRef(200)));
        assert_eq!(snap.property(10, 9001), Some(&PropValue::EntityRef(11)));
    }

    #[test]
    fn s13_mirror_applies_create_node_despawn_restore_and_spawn_prefab() {
        let scene_store = SceneStoreSnapshot::default();
        let pending_edits = Mutex::new(PendingEditOverlay::default());

        // 1) CreateNode commits entity 50.
        let c1 = EditCommit {
            op_id: 1,
            accepted: true,
            scene_rev: 1,
            ops: vec![EditOp {
                op: Some(Op::CreateNode(alchemy_protocol::EditCreateNode {
                    parent_entity_id: 0,
                    name: "CreatedBox".into(),
                    flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
                    half_extent: 0.25,
                    primitive_kind: alchemy_protocol::primitive_kind::BOX,
                    new_entity_id: 50,
                    ..Default::default()
                })),
            }],
            ..Default::default()
        };
        assert!(apply_edit_commit_to_mirror(
            &scene_store,
            &pending_edits,
            &c1,
            true
        ));
        assert!(scene_store.load().is_live(50));
        assert_eq!(
            scene_store.load().property(50, edit_field_id::NODE_NAME),
            Some(&PropValue::Bytes(b"CreatedBox".to_vec()))
        );

        // 2) Despawn moves 50 to Trash, then RestoreFromTrash brings 50 back live.
        let c2 = EditCommit {
            op_id: 2,
            accepted: true,
            scene_rev: 2,
            ops: vec![EditOp {
                op: Some(Op::Despawn(alchemy_protocol::EditDespawn { entity_id: 50 })),
            }],
            ..Default::default()
        };
        assert!(apply_edit_commit_to_mirror(
            &scene_store,
            &pending_edits,
            &c2,
            true
        ));
        assert!(!scene_store.load().is_live(50));

        let c3 = EditCommit {
            op_id: 3,
            accepted: true,
            scene_rev: 3,
            ops: vec![EditOp {
                op: Some(Op::RestoreFromTrash(
                    alchemy_protocol::EditRestoreFromTrash {
                        entity_id: 50,
                        restore_parent_entity_id: 0,
                    },
                )),
            }],
            ..Default::default()
        };
        assert!(apply_edit_commit_to_mirror(
            &scene_store,
            &pending_edits,
            &c3,
            true
        ));
        assert!(scene_store.load().is_live(50));

        // 3) SpawnPrefab mirrors remapped subtree with ExternalRefPolicy::Clear.
        let mut src = SceneStore::new();
        let ts = OpTimestamp::new(1, 1);
        assert!(src
            .apply_sparse(CrdtOp::SpawnNode {
                node: 10,
                parent: None,
                ts
            })
            .is_success());
        assert!(src
            .apply_sparse(CrdtOp::SetProperty {
                node: 10,
                prop_key: 9001,
                value: PropValue::EntityRef(999),
                ts,
            })
            .is_success());
        let doc = alchemy_shared_sim::export_subtree_prefab_document(&src, 10, |_| {
            Some(alchemy_shared_sim::PrefabNodeTrs::default())
        })
        .expect("export doc");
        let mut sp = doc.to_edit_spawn_prefab(50, [0.0, 0.0, 0.0], String::new());
        sp.new_root_entity_id = 60;
        sp.entity_remap = vec![alchemy_protocol::DuplicateEntityMapping {
            old_entity_id: 10,
            new_entity_id: 60,
        }];
        let c4 = EditCommit {
            op_id: 4,
            accepted: true,
            scene_rev: 4,
            ops: vec![EditOp {
                op: Some(Op::SpawnPrefab(sp)),
            }],
            ..Default::default()
        };
        assert!(apply_edit_commit_to_mirror(
            &scene_store,
            &pending_edits,
            &c4,
            true
        ));
        let snap = scene_store.load();
        assert_eq!(snap.parent(60), Some(50));
        assert_eq!(snap.property(60, 9001), Some(&PropValue::EntityRef(0)));
    }

    #[test]
    fn s16_incremental_catchup_recovers_dropped_commits_and_matches_op_chain_hash() {
        use super::verify_catchup_response;
        use alchemy_protocol::wire_crypto::{
            generate_signing_key, public_key_bytes, sign_edit_commit,
        };
        use alchemy_protocol::{
            edit_field_id, edit_op::Op, EditCatchupResponse, EditCreateNode, EditOp, EditSetField,
        };
        use alchemy_shared_sim::{fold_edit_ops_chain, PropValue};

        let host_key = generate_signing_key();
        let host_pub = public_key_bytes(&host_key);
        let scene_store = SceneStoreSnapshot::default();
        let pending_edits = Mutex::new(PendingEditOverlay::default());

        // Host generates 5 contiguous commits (rev 1..=5) with op_chain_hash folds.
        let host_epoch = 3u64;
        let mut host_hash = [0u8; 32];
        let mut commits = Vec::new();
        for rev in 1..=5u64 {
            let ops = if rev == 1 {
                vec![EditOp {
                    op: Some(Op::CreateNode(EditCreateNode {
                        parent_entity_id: 0,
                        name: "BaseNode".into(),
                        flags: 0,
                        half_extent: 0.5,
                        primitive_kind: alchemy_protocol::primitive_kind::BOX,
                        new_entity_id: 77,
                        ..Default::default()
                    })),
                }]
            } else {
                vec![EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: 77,
                        field_id: edit_field_id::NODE_NAME,
                        value: format!("NodeRev{rev}").into_bytes(),
                        expected_value_hash: vec![],
                        component_id: 0,
                    })),
                }]
            };
            host_hash = fold_edit_ops_chain(&host_hash, host_epoch, rev, &ops);
            let mut commit = EditCommit {
                scene_rev: rev,
                op_id: rev,
                author_session_pub: host_pub.to_vec(),
                accepted: true,
                reject_reason: 0,
                ops,
                host_sig: vec![],
                lease_holder_actor_id: 0,
                op_chain_hash: host_hash.to_vec(),
                host_epoch,
            };
            sign_edit_commit(&host_key, &mut commit);
            commits.push(commit);
        }

        // Client applies rev 1 normally, then drops rev 2, 3, 4.
        assert!(apply_edit_commit_to_mirror(
            &scene_store,
            &pending_edits,
            &commits[0],
            true
        ));
        let mut client_rev = 1u64;
        let mut client_hash = [0u8; 32];
        client_hash.copy_from_slice(&commits[0].op_chain_hash);

        // Fail-closed: tampered hash must be rejected without mutating local state.
        let mut bad_resp = EditCatchupResponse {
            commits: commits[1..].to_vec(),
            snapshot_required: false,
            latest_scene_rev: 5,
            latest_op_chain_hash: host_hash.to_vec(),
        };
        bad_resp.commits[1].op_chain_hash[0] ^= 0xFF;
        assert!(
            verify_catchup_response(client_rev, client_hash, 4, &host_pub, &bad_resp).is_none()
        );

        // Fail-closed: empty or incomplete catchup (< min_target_rev) returns None.
        let empty_resp = EditCatchupResponse {
            commits: Vec::new(),
            snapshot_required: false,
            latest_scene_rev: 5,
            latest_op_chain_hash: host_hash.to_vec(),
        };
        assert!(
            verify_catchup_response(client_rev, client_hash, 4, &host_pub, &empty_resp).is_none()
        );
        let partial_resp = EditCatchupResponse {
            commits: commits[1..3].to_vec(), // only rev 2, 3 (< min_target_rev 4)
            snapshot_required: false,
            latest_scene_rev: 3,
            latest_op_chain_hash: commits[2].op_chain_hash.clone(),
        };
        assert!(
            verify_catchup_response(client_rev, client_hash, 4, &host_pub, &partial_resp).is_none()
        );

        // Fail-closed: snapshot_required = true returns None.
        let snap_req = EditCatchupResponse {
            commits: Vec::new(),
            snapshot_required: true,
            latest_scene_rev: 5,
            latest_op_chain_hash: host_hash.to_vec(),
        };
        assert!(
            verify_catchup_response(client_rev, client_hash, 4, &host_pub, &snap_req).is_none()
        );

        // Valid incremental catchup verifies & applies rev 2..=5 and matches host op_chain_hash.
        let ok_resp = EditCatchupResponse {
            commits: commits[1..].to_vec(),
            snapshot_required: false,
            latest_scene_rev: 5,
            latest_op_chain_hash: host_hash.to_vec(),
        };
        let (next_rev, next_hash) =
            verify_catchup_response(client_rev, client_hash, 4, &host_pub, &ok_resp)
                .expect("valid catchup response");
        for commit in &ok_resp.commits {
            assert!(apply_edit_commit_to_mirror(
                &scene_store,
                &pending_edits,
                commit,
                true
            ));
        }
        client_rev = next_rev;
        client_hash = next_hash;
        assert_eq!(client_rev, 5);
        assert_eq!(client_hash, host_hash);
        assert_eq!(
            scene_store.load().property(77, edit_field_id::NODE_NAME),
            Some(&PropValue::Bytes(b"NodeRev5".to_vec()))
        );
    }

    /// s-719 / s-736: Create Commit must expose host `new_entity_id` before the chain runs.
    #[test]
    fn s719_create_commit_new_entity_id_gates_procedural_box_follow_up() {
        use crate::spatial_lens::inspector_edit::ProceduralBoxMacroAwait;
        use alchemy_protocol::edit_op::Op;
        use alchemy_protocol::EditOp;

        let missing = EditCommit {
            op_id: 719,
            accepted: true,
            ops: vec![EditOp {
                op: Some(Op::CreateNode(alchemy_protocol::EditCreateNode {
                    name: "box".into(),
                    new_entity_id: 0,
                    ..Default::default()
                })),
            }],
            ..Default::default()
        };
        assert_eq!(super::create_commit_new_entity_id(&missing), None);

        let ok = EditCommit {
            op_id: 719,
            accepted: true,
            ops: vec![EditOp {
                op: Some(Op::CreateNode(alchemy_protocol::EditCreateNode {
                    name: "box".into(),
                    new_entity_id: 42,
                    ..Default::default()
                })),
            }],
            ..Default::default()
        };
        assert_eq!(super::create_commit_new_entity_id(&ok), Some(42));

        let mut pending = std::collections::HashMap::new();
        pending.insert(719u64, ProceduralBoxMacroAwait::BoxRoot);
        assert!(matches!(
            pending.remove(&ok.op_id),
            Some(ProceduralBoxMacroAwait::BoxRoot)
        ));
        assert!(!pending.contains_key(&ok.op_id));
        assert_eq!(
            crate::spatial_lens::inspector_edit::PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES.len(),
            6
        );
        assert_eq!(
            crate::spatial_lens::inspector_edit::PROCEDURAL_BOX_ATTACH_KINDS.len(),
            6
        );
    }
}
