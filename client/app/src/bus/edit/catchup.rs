//! Incremental `…/edit_log` catchup verification/application and render-def mirroring.

use std::time::Duration;

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::verify_edit_commit;
use alchemy_protocol::{EditCatchupRequest, EditCatchupResponse, EditCommit, Message};
use zenoh::Wait;

use super::commit_hooks::{
    note_pending_light_attach, note_pending_parent_create, note_pending_parent_reparent_accept,
    note_pending_procedural_box_macro, note_soft_lease_hint, note_undo_commit,
};
use super::mirror::{apply_edit_commit_to_mirror, note_save_commit, note_spawn_commit};
use crate::bus::wire::{open_zenoh_payload, seal_zenoh_payload};
use crate::scene::SharedState;

const EDIT_CATCHUP_GET_TIMEOUT: Duration = Duration::from_millis(500);
/// Upper bound on commits accepted in one `EditCatchupResponse` (mirrors host `MAX_COMMIT_LOG_LEN` · S16).
const MAX_EDIT_CATCHUP_COMMITS: usize = 256;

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

pub(super) fn mirror_commit_render_defs(shared: &SharedState, commit: &EditCommit) {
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
