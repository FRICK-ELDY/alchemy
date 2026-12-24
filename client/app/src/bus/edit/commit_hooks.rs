//! Post-commit hooks for local undo, SoftLease hints, and multi-step Create/Reparent follow-ups.

use std::time::Instant;

use alchemy_protocol::EditCommit;

use crate::scene::SharedState;

/// True only when `commit.author_session_pub` matches this client's bound Intent session key.
///
/// Prevents another peer's commit with the same per-client `op_id` (`control_seq`) from
/// accidentally consuming our local `undo_stack`, `pending_light_attach_ops`,
/// `pending_procedural_box_macro_ops`, or `pending_parent_create_ops` entries.
pub(super) fn is_local_commit_author(shared: &SharedState, commit: &EditCommit) -> bool {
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

pub(super) fn note_undo_commit(shared: &SharedState, commit: &EditCommit, accepted: bool) {
    use alchemy_client_core::undo_stack::UndoFlightKind;
    if !is_local_commit_author(shared, commit) {
        return;
    }
    if let Ok(mut queue) = shared.formula_apply_commits.lock() {
        if queue.len() < 16 {
            queue.push(commit.clone());
        }
    }
    if let Ok(mut queue) = shared.xr_formula_apply_commits.lock() {
        if queue.len() >= 64 {
            queue.remove(0);
        }
        queue.push(commit.clone());
    }
    #[cfg(feature = "ai-experimental")]
    if let Ok(mut queue) = shared.ai_box_row_commits.lock() {
        if queue.len() < 16 {
            queue.push(commit.clone());
        }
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

pub(super) fn note_soft_lease_hint(shared: &SharedState, commit: &EditCommit) {
    let Ok(mut table) = shared.soft_lease_hints.lock() else {
        return;
    };
    table.note_commit(commit, Instant::now());
}

/// Auto-attach a Light component when a `+L` (`CreateNode { attach_light: true }`) commits (S13).
pub(super) fn note_pending_light_attach(
    shared: &SharedState,
    session: &zenoh::Session,
    commit: &EditCommit,
) {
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
    let cid = alchemy_client_core::undo_stack::allocate_undo_component_id(shared.local_actor_id());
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
pub(super) fn create_commit_new_entity_id(commit: &EditCommit) -> Option<u32> {
    match commit.ops.first().and_then(|o| o.op.as_ref()) {
        Some(alchemy_protocol::edit_op::Op::CreateNode(c)) if c.new_entity_id != 0 => {
            Some(c.new_entity_id)
        }
        _ => None,
    }
}

/// s-736: advance the +B assets/view hierarchy after each Create Commit
/// (host `new_entity_id`; Create chain is separate proposals; Attaches/Refs are one
/// final EditBatch covering `box`/`mesh`/`material`/`render` — overall macro is non-atomic).
pub(super) fn note_pending_procedural_box_macro(
    shared: &SharedState,
    session: &zenoh::Session,
    commit: &EditCommit,
) {
    use crate::spatial_lens::inspector_edit::{
        procedural_box_empty_child, procedural_box_macro_next_child,
        publish_create_node_procedural_box_step, publish_procedural_box_finalize_batch,
        ProceduralBoxMacroAwait, PROCEDURAL_BOX_ATTACH_KINDS, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES,
    };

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

    // Creates only until `render` — Attaches/SetFields are one final EditBatch so the
    // chain stays under SharedControlRate (8/10s). Prior per-step Attaches RATE-rejected
    // before `render` existed.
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
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::Material {
                    box_eid,
                    assets_eid,
                    view_eid,
                    mesh_eid: eid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::Material {
            box_eid,
            mesh_eid,
            spawn_xyz,
            ..
        } => {
            chain_from(
                &step,
                spawn_xyz,
                ProceduralBoxMacroAwait::Render {
                    box_eid,
                    mesh_eid,
                    material_eid: eid,
                    spawn_xyz,
                },
            );
        }
        ProceduralBoxMacroAwait::Render {
            box_eid,
            mesh_eid,
            material_eid,
            ..
        } => {
            if let Err(err) = publish_procedural_box_finalize_batch(
                shared,
                session,
                box_eid,
                mesh_eid,
                material_eid,
                eid,
            ) {
                log::warn!(
                    "procedural-box finalize batch failed render={eid} box={box_eid}: {err:#}"
                );
            }
        }
    }
}

/// After parent-create CreateNode Commit: Reparent child under new entity;
/// on Reparent failure Despawn the orphan Empty (s-717).
pub(super) fn note_pending_parent_create(
    shared: &SharedState,
    session: &zenoh::Session,
    commit: &EditCommit,
) {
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
pub(super) fn note_pending_parent_reparent_accept(shared: &SharedState, commit: &EditCommit) {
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
pub(super) fn parent_reparent_reject_should_retry(
    already_retried: bool,
    reject_reason: u32,
) -> bool {
    !already_retried
        && matches!(
            reject_reason,
            alchemy_protocol::edit_reject::SOFT_LEASE | alchemy_protocol::edit_reject::RATE
        )
}

/// If a parent-create follow-up Reparent is rejected, retry SoftLease/RATE once, else cleanup.
pub(super) fn note_pending_parent_reparent_reject(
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
