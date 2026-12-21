//! Pure display-eye resolution and Grab prediction reconciliation steps.
//!
//! Guarantees: deterministic eye-pose resolution from frozen `DisplayFrame` rows, bounded
//! Grab-release commit queueing, and lock-free reconciliation step calculation testable without GPU.
//! Non-guarantees: `SharedState` mutex orchestration (see `grab_prediction` / `display_frame`).

use crate::scene::{EntityPose, ACKED_INTENT_SEQ_UNSET, DEFAULT_EYE_Y, LOCAL_USER_ROOT_UNSET};

pub(in crate::scene) fn default_eye_pose() -> EntityPose {
    EntityPose {
        x: 0.0,
        y: DEFAULT_EYE_Y,
        z: 6.0,
        ..Default::default()
    }
}

/// Map local user_root id + wire + optional display freeze → FPS eye TRS (x0092).
///
/// Pure helper so unset / lerp / wire-fallback are unit-tested without constructing
/// full [`crate::scene::SharedState`]. Callers must not treat `wire` alone as view authority when a
/// freeze row exists.
pub(in crate::scene) fn resolve_user_root_display_pose(
    local_id: u32,
    wire: EntityPose,
    frame: Option<&crate::sync::epoch_view::DisplayFrame>,
) -> EntityPose {
    if local_id == LOCAL_USER_ROOT_UNSET {
        return wire;
    }
    frame
        .and_then(|f| f.pose_for_entity(local_id))
        .map(|out| entity_pose_from_gpu_row(out, wire))
        .unwrap_or(wire)
}

/// Wire `Entity.holder` value corresponding to a `user_root` entity id, or `None` when unset / out of range (#558).
pub fn entity_holder_for_user_root(user_root_entity_id: u32) -> Option<u32> {
    if user_root_entity_id == LOCAL_USER_ROOT_UNSET
        || user_root_entity_id < alchemy_protocol::USER_ROOT_ENTITY_FIRST
    {
        return None;
    }
    let slot = user_root_entity_id - alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    if slot >= alchemy_protocol::USER_ROOT_SLOTS_MAX as u32 {
        return None;
    }
    Some(alchemy_protocol::entity_holder_from_slot(slot as u8))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::scene) enum PendingLocalReconcileAction {
    None,
    Clear(u32),
    Push(u32, crate::sync::owned_prediction::PredictionPose),
}

pub(in crate::scene) fn queue_grab_release_commit_into(
    q: &mut Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>,
    entity_id: u32,
    start_xyz: [f64; 3],
    end_xyz: [f64; 3],
) {
    use crate::spatial_lens::inspector_edit::{
        has_dirty_pos_delta, GrabReleasePosCommit, GRAB_RELEASE_COMMIT_EPS_M,
    };
    if !has_dirty_pos_delta(start_xyz, end_xyz, GRAB_RELEASE_COMMIT_EPS_M) {
        return;
    }
    if let Some(pos) = q.iter().position(|r| r.entity_id == entity_id) {
        if has_dirty_pos_delta(q[pos].start_xyz, end_xyz, GRAB_RELEASE_COMMIT_EPS_M) {
            q[pos].end_xyz = end_xyz;
        } else {
            q.remove(pos);
        }
        return;
    }
    const MAX_PENDING_GRAB_COMMITS: usize = 16;
    if q.len() >= MAX_PENDING_GRAB_COMMITS {
        q.remove(0);
    }
    q.push(GrabReleasePosCommit {
        entity_id,
        start_xyz,
        end_xyz,
    });
}

pub(in crate::scene) fn drain_grab_release_commits_except_in(
    q: &mut Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>,
    active_grab_entity_id: u32,
) -> Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit> {
    if q.is_empty() {
        return Vec::new();
    }
    if active_grab_entity_id == 0 {
        return std::mem::take(q);
    }
    let mut ready = Vec::new();
    let mut keep = Vec::new();
    for item in q.drain(..) {
        if item.entity_id == active_grab_entity_id {
            keep.push(item);
        } else {
            ready.push(item);
        }
    }
    *q = keep;
    ready
}

pub(in crate::scene) fn resolve_local_acked_intent_seq<I>(
    acked_intent_seq: I,
    cached_room_ack: u64,
    local_holder: Option<u32>,
) -> Option<u64>
where
    I: IntoIterator<Item = u64>,
{
    let holder = local_holder?;
    let slot = alchemy_protocol::entity_holder_slot(holder)?;
    let mut iter = acked_intent_seq.into_iter().peekable();
    if iter.peek().is_none() {
        (cached_room_ack != ACKED_INTENT_SEQ_UNSET).then_some(cached_room_ack)
    } else {
        iter.nth(usize::from(slot))
    }
}

pub(in crate::scene) fn reconcile_held_step(
    owned: &mut crate::sync::owned_prediction::OwnedPrediction,
    authority: &std::collections::HashMap<u32, crate::sync::epoch_mirror::KinematicPose>,
    entity_holders: &std::collections::HashMap<u32, u32>,
    local_holder: Option<u32>,
    frame_tick: Option<u64>,
    acked_intent_seq: Option<u64>,
) -> PendingLocalReconcileAction {
    let Some(id) = owned.held_entity else {
        return PendingLocalReconcileAction::None;
    };
    let Some(p) = authority.get(&id).copied() else {
        owned.force_reject();
        return PendingLocalReconcileAction::Clear(id);
    };
    let auth = crate::sync::owned_prediction::PredictionPose::xyz_quat(
        p.x, p.y, p.z, p.qx, p.qy, p.qz, p.qw,
    );
    let wire_holder = entity_holders.get(&id).copied();
    match owned.reconcile_held_with_holder_and_ack(
        auth,
        wire_holder,
        local_holder,
        frame_tick,
        acked_intent_seq,
    ) {
        Some((_, crate::sync::owned_prediction::ReconcileMode::Snap)) => {
            PendingLocalReconcileAction::Clear(id)
        }
        Some((pose, _)) => PendingLocalReconcileAction::Push(id, pose),
        None => PendingLocalReconcileAction::None,
    }
}

pub(in crate::scene) fn apply_pending_local_reconcile_action(
    pending_local: &crate::sync::pending_local_ops::PendingLocalGate,
    action: PendingLocalReconcileAction,
) {
    match action {
        PendingLocalReconcileAction::None => {}
        PendingLocalReconcileAction::Clear(id) => pending_local.clear(id),
        PendingLocalReconcileAction::Push(id, pose) => pending_local.push_pose(id, pose),
    }
}

/// Hit only when cached anchor id still equals current `local_user_root`.
pub(in crate::scene) fn eye_cache_hit(
    cached: Option<(u32, EntityPose)>,
    current_id: u32,
) -> Option<EntityPose> {
    match cached {
        Some((id, pose)) if id == current_id => Some(pose),
        _ => None,
    }
}

/// Display TRS from frozen GPU row + wire color channels (x0091 / x0092 eye).
pub(in crate::scene) fn entity_pose_from_gpu_row(
    out: &crate::sync::epoch_view::GpuEpochRow,
    wire: EntityPose,
) -> EntityPose {
    EntityPose {
        x: out.pos[0],
        y: out.pos[1],
        z: out.pos[2],
        qx: out.rot[0],
        qy: out.rot[1],
        qz: out.rot[2],
        qw: out.rot[3],
        sx: out.scale[0],
        sy: out.scale[1],
        sz: out.scale[2],
        r: wire.r,
        g: wire.g,
        b: wire.b,
        a: wire.a,
    }
}
