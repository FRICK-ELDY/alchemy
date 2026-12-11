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
use alchemy_protocol::{EditCommit, Message};
use anyhow::{Context, Result};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::frame::fetch_snapshot;
use super::wire::open_zenoh_payload;
use crate::scene::SharedState;

const EDIT_GAP_SNAPSHOT_COOLDOWN: Duration = Duration::from_millis(500);

/// True only when `commit.author_session_pub` matches this client's bound Intent session key.
///
/// Prevents another peer's commit with the same per-client `op_id` (`control_seq`) from
/// accidentally consuming our local `undo_stack` or `pending_light_attach_ops` entries.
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
    if let Some(alchemy_protocol::edit_op::Op::CreateNode(c)) =
        commit.ops.first().and_then(|o| o.op.as_ref())
    {
        if c.new_entity_id != 0 {
            let cid = crate::spatial_lens::undo_stack::allocate_undo_component_id();
            if let Err(err) = crate::spatial_lens::inspector_edit::publish_attach_component(
                shared,
                session,
                c.new_entity_id,
                cid,
                alchemy_shared_sim::ComponentKind::Light,
            ) {
                log::warn!(
                    "auto-attach Light failed for entity {}: {err:#}",
                    c.new_entity_id
                );
            }
        }
    }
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
                    let gap = edit_scene_rev_gap(&shared, commit.scene_rev);
                    if gap {
                        let now = Instant::now();
                        if now >= gap_cooldown_until {
                            gap_cooldown_until = now + EDIT_GAP_SNAPSHOT_COOLDOWN;
                            let room_id = shared.get_room_id();
                            if let Some(wire_cap) = shared.wire_cap() {
                                log::info!(
                                    "EditCommit gap tip={} → snapshot resync",
                                    commit.scene_rev
                                );
                                let _ = fetch_snapshot(
                                    &session,
                                    room_id.as_ref(),
                                    wire_cap.as_ref(),
                                    &shared,
                                );
                                // Watermark may already be advanced by fetch_snapshot;
                                // still fold this commit tip.
                            }
                        }
                    }
                    let is_new_rev = {
                        let mut slot = shared
                            .last_edit_scene_rev
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let newer = match *slot {
                            Some(prev) => commit.scene_rev > prev,
                            None => true,
                        };
                        let next = match *slot {
                            Some(prev) => prev.max(commit.scene_rev),
                            None => commit.scene_rev,
                        };
                        *slot = Some(next);
                        newer
                    };
                    note_save_commit(&shared, &commit, true);
                    note_spawn_commit(&shared, &commit, true);
                    note_undo_commit(&shared, &commit, true);
                    let applied = apply_edit_commit_to_mirror(
                        &shared.scene_store,
                        &shared.pending_edits,
                        &commit,
                        is_new_rev,
                    );
                    note_pending_light_attach(&shared, &session, &commit);
                    if is_new_rev && applied {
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
                                    shared.mirror_created_node_render_def(
                                        c.new_entity_id,
                                        c.half_extent,
                                        c.flags,
                                    );
                                }
                                Some(alchemy_protocol::edit_op::Op::SpawnPrefab(p)) => {
                                    shared.mirror_spawn_prefab_render_defs(p);
                                }
                                _ => {}
                            }
                        }
                        shared.sync_render_defs_from_scene_store();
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
                    }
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

fn edit_scene_rev_gap(shared: &SharedState, tip: u64) -> bool {
    let Ok(slot) = shared.last_edit_scene_rev.lock() else {
        return false;
    };
    edit_scene_rev_gap_from_prev(*slot, tip)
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
    use super::{apply_edit_commit_to_mirror, edit_scene_rev_gap_from_prev, spawn_reject_status};
    use crate::pending_edits::{PendingEditOp, PendingEditOverlay};
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::{
        edit_field_id, encode_f32, encode_flags, EditCommit, EditOp, EditSetField,
    };
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, PropValue, SceneStore, SceneStoreSnapshot};
    use std::sync::Mutex;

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
}
