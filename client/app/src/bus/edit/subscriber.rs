//! Zenoh `…/edit` subscriber: AEAD/signature gate, op_chain_hash contiguity, and gap recovery dispatch.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::verify_edit_commit;
use alchemy_protocol::{EditCommit, Message};
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::catchup::{edit_scene_rev_gap_from_prev, fetch_edit_catchup, mirror_commit_render_defs};
use super::commit_hooks::{
    is_local_commit_author, note_pending_light_attach, note_pending_parent_create,
    note_pending_parent_reparent_accept, note_pending_parent_reparent_reject,
    note_pending_procedural_box_macro, note_soft_lease_hint, note_undo_commit,
};
use super::mirror::{apply_edit_commit_to_mirror, note_save_commit, note_spawn_commit};
use crate::bus::frame::fetch_snapshot;
use crate::bus::wire::open_zenoh_payload;
use crate::scene::SharedState;

const EDIT_GAP_SNAPSHOT_COOLDOWN: Duration = Duration::from_millis(500);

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
                    crate::avatar_wear::note_avatar_wear_commit(&shared, &session, &commit);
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
                    crate::avatar_wear::note_avatar_wear_commit(&shared, &session, &commit);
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
