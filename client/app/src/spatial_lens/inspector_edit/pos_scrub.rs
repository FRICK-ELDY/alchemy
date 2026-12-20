//! POS axis delta collection, Inspector POS scrub commit/volatile, and Grab-release POS commit.
//!
//! Guarantees: only finite dirty axes are emitted, one multi-axis proposal per release, and
//! drag-time volatile puts seal with AEAD without touching SoftLease / CRDT.
//! Non-guarantees: 3D Gizmo multi-entity Transform commits (see `gizmo_commit`).

use alchemy_protocol::hash_f64;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{scrub_key, Message};
use anyhow::{anyhow, Result};
use zenoh::Wait;

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;
use crate::spatial_lens::extract::{pos_field_id_for_axis, InspectorScrub};

/// Minimum per-axis displacement (meters) required to emit a Grab-release `SetField` Commit (#565).
pub const GRAB_RELEASE_COMMIT_EPS_M: f64 = 1e-4;

/// Queued Grab-release position commit (Desktop / XR → Zenoh input publisher thread · #565).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrabReleasePosCommit {
    pub entity_id: u32,
    pub start_xyz: [f64; 3],
    pub end_xyz: [f64; 3],
}

/// One dirty axis ready for Commit (wire field + draft + expected hash).
#[derive(Clone, Debug)]
pub struct PosAxisCommit {
    pub field_id: u32,
    pub value: f64,
    pub expected_hash: [u8; 32],
}

/// Lightweight check for whether any finite axis moved beyond `eps` (no alloc / no hash · #565).
pub fn has_dirty_pos_delta(start_xyz: [f64; 3], end_xyz: [f64; 3], eps: f64) -> bool {
    (0..3).any(|axis| {
        let s = start_xyz[axis];
        let e = end_xyz[axis];
        s.is_finite() && e.is_finite() && (e - s).abs() > eps
    })
}

/// Collect dirty `POS_{X,Y,Z}` axes between `start_xyz` and `end_xyz` (skips non-finite / unchanged).
///
/// `expected_xyz` must be the live authority Epoch position so host `prepare_pos_queue`
/// precondition hashing matches the current Epoch row (#565).
pub fn dirty_pos_commits_from_delta(
    start_xyz: [f64; 3],
    end_xyz: [f64; 3],
    expected_xyz: [f64; 3],
    eps: f64,
) -> Vec<PosAxisCommit> {
    let mut out = Vec::with_capacity(3);
    for axis in 0..3 {
        let start = start_xyz[axis];
        let end = end_xyz[axis];
        let expected = expected_xyz[axis];
        if !start.is_finite() || !end.is_finite() || !expected.is_finite() {
            continue;
        }
        if (end - start).abs() <= eps {
            continue;
        }
        let Some(field_id) = pos_field_id_for_axis(axis) else {
            continue;
        };
        out.push(PosAxisCommit {
            field_id,
            value: end,
            expected_hash: hash_f64(expected),
        });
    }
    out
}

/// Collect dirty axes from a finished scrub (skips non-finite drafts).
pub fn dirty_pos_commits(scrub: &InspectorScrub) -> Vec<PosAxisCommit> {
    let mut out = Vec::with_capacity(3);
    for axis in 0..3 {
        if !scrub.dirty[axis] {
            continue;
        }
        let Some(field_id) = pos_field_id_for_axis(axis) else {
            continue;
        };
        let value = scrub.draft_xyz[axis];
        if !value.is_finite() {
            continue;
        }
        out.push(PosAxisCommit {
            field_id,
            value,
            expected_hash: scrub.expected_hash[axis],
        });
    }
    out
}

/// Sign + put multi-axis `POS_{X,Y,Z}` SetField proposal (one proposal · x00f4 / #565).
fn publish_pos_commit_axes(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    axes: &[PosAxisCommit],
    source: &str,
) -> Result<()> {
    if axes.is_empty() {
        return Ok(());
    }
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_set_fields_pos(room_id.as_ref(), base_scene_rev, entity_id, axes)
    };
    publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    )?;
    log::info!(
        "{source} SetField POS entity={entity_id} axes={} op_id={}",
        axes.len(),
        proposal.op_id
    );
    Ok(())
}

/// Sign + put SetField(s) for a finished Inspector scrub (one proposal · x00f4).
pub fn publish_inspector_pos_commit(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    scrub: &InspectorScrub,
) -> Result<()> {
    let axes = dirty_pos_commits(scrub);
    publish_pos_commit_axes(shared, zenoh, scrub.entity_id, &axes, "inspector")?;
    if !axes.is_empty() {
        let mut batch = Vec::with_capacity(axes.len());
        for a in &axes {
            let axis_idx = match a.field_id {
                alchemy_protocol::edit_field_id::POS_X => 0,
                alchemy_protocol::edit_field_id::POS_Y => 1,
                alchemy_protocol::edit_field_id::POS_Z => 2,
                _ => continue,
            };
            batch.push((a.field_id, scrub.base_xyz[axis_idx], a.value));
        }
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_pos_axes(scrub.entity_id, &batch);
        }
    }
    Ok(())
}

/// Sign + put SetField(s) for a normal Grab release (one proposal · #565).
///
/// Uses `req.end_xyz` (the host-authoritative live Epoch `f64` captured at release) as both
/// the committed value and the optimistic `expected_hash` baseline, so any concurrent edit or
/// post-release movement before arrival is rejected as `STALE_PRECONDITION` rather than
/// overwritten with a stale snapshot.
pub fn publish_grab_release_pos_commit(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    req: &GrabReleasePosCommit,
) -> Result<()> {
    let axes = dirty_pos_commits_from_delta(
        req.start_xyz,
        req.end_xyz,
        req.end_xyz,
        GRAB_RELEASE_COMMIT_EPS_M,
    );
    publish_pos_commit_axes(shared, zenoh, req.entity_id, &axes, "grab-release")?;
    if !axes.is_empty() {
        let mut batch = Vec::with_capacity(axes.len());
        for a in &axes {
            let axis_idx = match a.field_id {
                alchemy_protocol::edit_field_id::POS_X => 0,
                alchemy_protocol::edit_field_id::POS_Y => 1,
                alchemy_protocol::edit_field_id::POS_Z => 2,
                _ => continue,
            };
            batch.push((a.field_id, req.start_xyz[axis_idx], a.value));
        }
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_pos_axes(req.entity_id, &batch);
        }
    }
    Ok(())
}

/// Sign + put volatile POS preview on `…/scrub` (x012a; no SoftLease / no CRDT).
///
/// Caller throttles; empty dirty / missing session / AEAD → `Ok(())` skip (fail-closed put).
pub fn publish_inspector_pos_volatile(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    scrub: &InspectorScrub,
    preview_xyz: [f64; 3],
) -> Result<()> {
    if !scrub.dirty.iter().any(|&d| d) {
        return Ok(());
    }
    for v in preview_xyz {
        if !v.is_finite() {
            return Ok(());
        }
    }
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let msg = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        intent.sign_inspector_pos_scrub(room_id.as_ref(), scrub.entity_id, preview_xyz, scrub.dirty)
    };
    let plain = msg.encode_to_vec();
    let envelope = wire_aead::seal(
        room_key.as_ref(),
        room_id.as_ref(),
        room_key_epoch,
        AeadKind::InspectorScrub,
        &plain,
    )
    .map_err(|e| anyhow!("seal InspectorPosScrub: {e}"))?;
    let key = scrub_key(room_id.as_ref(), wire_cap.as_ref());
    zenoh
        .put(&key, envelope)
        .wait()
        .map_err(|e| anyhow!("scrub put: {e}"))?;
    Ok(())
}
