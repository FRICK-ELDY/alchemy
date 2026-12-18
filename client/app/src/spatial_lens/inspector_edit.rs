//! Inspector POS scrub & Grab release → `…/scrub` volatile + `…/edit` SetField Commit (x00f2 / x00f4 / x012a / #565).
//!
//! Guarantees: build signed SetField(s) from Epoch expected hash; one Commit per release;
//! dirty axes only in one proposal (1..=3 POS ops · x00f4); drag-time `…/scrub` put
//! (throttled by caller · x012a) without touching SoftLease / CRDT; Desktop/XR Grab release
//! commits dirty `POS_{X,Y,Z}` once via the same multi-axis proposal path (#565).
//! Non-guarantees: SoftLease chrome (→ extract / x00f3); XR scrub; Save pose fold;
//! host-side auto-commit on client disconnect or post-throw resting pose.

#![forbid(unsafe_code)]

use alchemy_protocol::hash_f64;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{scrub_key, Message};
use anyhow::{anyhow, Result};
use zenoh::Wait;

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;
use crate::spatial_lens::extract::{pos_field_id_for_axis, InspectorScrub};
use alchemy_client_core::pending_edits::PendingEditOp;
use alchemy_shared_sim::{lookup_field_spec, ComponentKind, PropValue};

#[cfg(test)]
use crate::sync::intent_session::IntentSession;
#[cfg(test)]
use alchemy_protocol::EditProposal;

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
pub fn publish_pos_commit_axes(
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

/// Hash helper for scrub begin (mirrors host Epoch check).
#[inline]
pub fn expected_hash_for_axis(value: f64) -> [u8; 32] {
    hash_f64(value)
}

/// Helper: sign a proposal via `shared.intent_session`, optionally push a [`PendingEditOp`]
/// before publishing to `…/edit`, and roll back the pending entry if the Zenoh put fails (S6).
fn publish_signed_edit_with_pending<F>(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pending_op: Option<PendingEditOp>,
    build_proposal: F,
) -> Result<u64>
where
    F: FnOnce(
        &mut crate::sync::intent_session::IntentSession,
        &str,
        u64,
    ) -> alchemy_protocol::EditProposal,
{
    let pending_ops = pending_op.into_iter().collect();
    publish_signed_edit_inner(shared, zenoh, pending_ops, None, build_proposal)
}

fn publish_signed_edit_inner<F>(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pending_ops: Vec<PendingEditOp>,
    undo_flight: Option<(
        alchemy_client_core::undo_stack::UndoFlightKind,
        alchemy_client_core::undo_stack::UndoRecord,
    )>,
    build_proposal: F,
) -> Result<u64>
where
    F: FnOnce(
        &mut crate::sync::intent_session::IntentSession,
        &str,
        u64,
    ) -> alchemy_protocol::EditProposal,
{
    let rollback_flight = |flight: Option<(
        alchemy_client_core::undo_stack::UndoFlightKind,
        alchemy_client_core::undo_stack::UndoRecord,
    )>| {
        if let Some((kind, rec)) = flight {
            let mut stack = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
            match kind {
                alchemy_client_core::undo_stack::UndoFlightKind::Undo => stack.push_undo(rec),
                alchemy_client_core::undo_stack::UndoFlightKind::Redo => stack.push_redo(rec),
            }
        }
    };
    let Some(wire_cap) = shared.wire_cap() else {
        rollback_flight(undo_flight);
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        rollback_flight(undo_flight);
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            rollback_flight(undo_flight);
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            rollback_flight(undo_flight);
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        build_proposal(intent, room_id.as_ref(), base_scene_rev)
    };
    let op_id = proposal.op_id;
    let has_pending = !pending_ops.is_empty();
    if has_pending {
        let mut pending = shared
            .pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for op in pending_ops {
            pending.push(op_id, op);
        }
    }
    let has_undo_flight = undo_flight.is_some();
    if let Some((kind, rec)) = undo_flight {
        shared
            .undo_stack
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_in_flight(op_id, kind, rec);
    }
    if let Err(err) = publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    ) {
        if has_pending {
            shared
                .pending_edits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(op_id);
        }
        if has_undo_flight {
            shared
                .undo_stack
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .rollback_in_flight(op_id);
        }
        return Err(err);
    }
    Ok(op_id)
}

/// Sign + put `EditAttachComponent` on `…/edit` and record Undo step (S6 / S13).
pub fn publish_attach_component(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    component_id: u64,
    kind: ComponentKind,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    let op_id =
        publish_signed_edit_with_pending(shared, zenoh, None, |intent, room_id, base_rev| {
            intent.sign_edit_attach_component(
                room_id,
                base_rev,
                entity_id,
                component_id,
                u32::from(kind.as_u16()),
            )
        })?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_attach_component(entity_id, component_id, kind);
    }
    Ok(op_id)
}

/// Sign + put `EditDetachComponent` on `…/edit` and record Undo snapshot (S6 / S13).
pub fn publish_detach_component(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    component_id: u64,
) -> Result<u64> {
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    let prior = shared
        .scene_store
        .load()
        .component(component_id)
        .map(|rec| {
            let mut props = rec.properties();
            props.sort_by_key(|(k, _)| *k);
            (rec.owner, rec.kind, rec.enabled, props)
        });
    let op_id =
        publish_signed_edit_with_pending(shared, zenoh, None, |intent, room_id, base_rev| {
            intent.sign_edit_detach_component(room_id, base_rev, component_id)
        })?;
    if let Some((owner, kind, enabled, props)) = prior {
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_detach_component(owner, component_id, kind, enabled, props);
        }
    }
    Ok(op_id)
}

/// Sign + put `EditSetComponentEnabled` on `…/edit` (S6).
pub fn publish_set_component_enabled(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    component_id: u64,
    enabled: bool,
) -> Result<u64> {
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    publish_signed_edit_with_pending(shared, zenoh, None, |intent, room_id, base_rev| {
        intent.sign_edit_set_component_enabled(room_id, base_rev, component_id, enabled)
    })
}

fn validate_and_encode_client_field(
    field_id: u32,
    value: &PropValue,
    expected_value_hash: &[u8],
) -> Result<Vec<u8>> {
    if !matches!(expected_value_hash.len(), 0 | 32) {
        return Err(anyhow!(
            "expected_value_hash must be 0 or 32 bytes (got {})",
            expected_value_hash.len()
        ));
    }
    let spec =
        lookup_field_spec(field_id).ok_or_else(|| anyhow!("unsupported field_id {field_id}"))?;
    if !(spec.validate)(value) {
        return Err(anyhow!("invalid value for field_id {field_id}"));
    }
    spec.encode(value)
        .ok_or_else(|| anyhow!("failed to encode field_id {field_id}"))
}

/// Sign + put component-level `EditSetField` (`component_id > 0`) on `…/edit` and record
/// [`PendingEditOp::SetComponentField`] (S6).
pub fn publish_set_component_field(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    component_id: u64,
    field_id: u32,
    value: PropValue,
    expected_value_hash: Vec<u8>,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    if component_id == 0 {
        return Err(anyhow!("component_id must be non-zero"));
    }
    let is_component_field = alchemy_shared_sim::ALL_COMPONENT_SPECS
        .iter()
        .any(|spec| spec.field(field_id).is_some());
    if !is_component_field {
        return Err(anyhow!("field_id {field_id} is not a component field"));
    }
    let bytes = validate_and_encode_client_field(field_id, &value, &expected_value_hash)?;
    publish_signed_edit_with_pending(
        shared,
        zenoh,
        Some(PendingEditOp::SetComponentField {
            entity_id,
            component_id,
            field_id,
            value,
        }),
        |intent, room_id, base_rev| {
            intent.sign_edit_set_component_field(
                room_id,
                base_rev,
                entity_id,
                component_id,
                field_id,
                bytes,
                expected_value_hash,
            )
        },
    )
}

fn restore_undo_record_on_error(
    shared: &SharedState,
    kind: alchemy_client_core::undo_stack::UndoFlightKind,
    rec: alchemy_client_core::undo_stack::UndoRecord,
) {
    let mut stack = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
    match kind {
        alchemy_client_core::undo_stack::UndoFlightKind::Undo => stack.push_undo(rec),
        alchemy_client_core::undo_stack::UndoFlightKind::Redo => stack.push_redo(rec),
    }
}

fn publish_undo_or_redo_step(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    kind: alchemy_client_core::undo_stack::UndoFlightKind,
    rec: alchemy_client_core::undo_stack::UndoRecord,
    plan: alchemy_client_core::undo_stack::UndoDispatchPlan,
) -> Result<()> {
    use alchemy_client_core::undo_stack::{UndoDispatchPlan, UndoStepValue};
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::{EditAttachComponent, EditOp, EditSetComponentEnabled, EditSetField};

    match plan {
        UndoDispatchPlan::SetFields(ops) => {
            let mut entries: Vec<(EditSetField, Option<PendingEditOp>)> =
                Vec::with_capacity(ops.len());
            for step in ops {
                let expected_vec = step.expected_hash.to_vec();
                let (bytes, pend) = match step.value {
                    UndoStepValue::Prop(prop) => {
                        let b = match validate_and_encode_client_field(
                            step.field_id,
                            &prop,
                            &expected_vec,
                        ) {
                            Ok(b) => b,
                            Err(err) => {
                                restore_undo_record_on_error(shared, kind, rec);
                                return Err(err);
                            }
                        };
                        let p = if step.component_id > 0 {
                            PendingEditOp::SetComponentField {
                                entity_id: step.entity_id,
                                component_id: step.component_id,
                                field_id: step.field_id,
                                value: prop,
                            }
                        } else {
                            PendingEditOp::SetNodeField {
                                entity_id: step.entity_id,
                                field_id: step.field_id,
                                value: prop,
                            }
                        };
                        (b, Some(p))
                    }
                    UndoStepValue::PosF64(v) | UndoStepValue::ScaleF64(v) => {
                        (alchemy_protocol::encode_f64(v).to_vec(), None)
                    }
                    UndoStepValue::RotQuatF64(q) => {
                        (alchemy_protocol::encode_quat_f64(q).to_vec(), None)
                    }
                };
                entries.push((
                    EditSetField {
                        entity_id: step.entity_id,
                        field_id: step.field_id,
                        value: bytes,
                        expected_value_hash: expected_vec,
                        component_id: step.component_id,
                    },
                    pend,
                ));
            }
            if entries.is_empty() {
                return Ok(());
            }
            let chunks = chunk_set_field_pairs_by_entity(entries);
            let last_idx = chunks.len().saturating_sub(1);
            let mut in_flight_slot = Some((kind, rec));
            for (idx, (chunk_fields, chunk_pending)) in chunks.into_iter().enumerate() {
                let track = if idx == last_idx {
                    in_flight_slot.take()
                } else {
                    None
                };
                if let Err(err) = publish_signed_edit_inner(
                    shared,
                    zenoh,
                    chunk_pending,
                    track,
                    |intent, room_id, base_rev| {
                        intent.sign_edit_set_fields(room_id, base_rev, chunk_fields)
                    },
                ) {
                    if let Some((k, r)) = in_flight_slot.take() {
                        restore_undo_record_on_error(shared, k, r);
                    }
                    return Err(err);
                }
            }
            Ok(())
        }
        UndoDispatchPlan::Reparent {
            child_entity_id,
            expected_parent_entity_id,
            new_parent_entity_id,
        } => publish_signed_edit_inner(
            shared,
            zenoh,
            Vec::new(),
            Some((kind, rec)),
            |intent, room_id, base_rev| {
                intent.sign_edit_reparent(
                    room_id,
                    base_rev,
                    crate::sync::intent_session::EditReparentSpec {
                        child_entity_id,
                        expected_parent_entity_id,
                        new_parent_entity_id,
                    },
                )
            },
        )
        .map(|_| ()),
        UndoDispatchPlan::DespawnMany(entity_ids) => {
            if entity_ids.is_empty() {
                return Ok(());
            }
            // Use per-entity `EditDespawn` so Redo preserves mixed overlay / peer-leased resilience
            // matching `publish_despawn_nodes_batch` (S14).
            let last_idx = entity_ids.len().saturating_sub(1);
            let mut in_flight_slot = Some((kind, rec));
            for (idx, eid) in entity_ids.into_iter().enumerate() {
                let track = if idx == last_idx {
                    in_flight_slot.take()
                } else {
                    None
                };
                if let Err(err) = publish_signed_edit_inner(
                    shared,
                    zenoh,
                    Vec::new(),
                    track,
                    |intent, room_id, base_rev| intent.sign_edit_despawn(room_id, base_rev, eid),
                ) {
                    if let Some((k, r)) = in_flight_slot.take() {
                        restore_undo_record_on_error(shared, k, r);
                    }
                    return Err(err);
                }
            }
            Ok(())
        }
        UndoDispatchPlan::RestoreFromTrash {
            entity_id,
            restore_parent_entity_id,
        } => publish_signed_edit_inner(
            shared,
            zenoh,
            Vec::new(),
            Some((kind, rec)),
            |intent, room_id, base_rev| {
                intent.sign_edit_restore_from_trash(
                    room_id,
                    base_rev,
                    entity_id,
                    restore_parent_entity_id,
                )
            },
        )
        .map(|_| ()),
        UndoDispatchPlan::RestoreManyFromTrash(items) => {
            if items.is_empty() {
                return Ok(());
            }
            let last_idx = items.len().saturating_sub(1);
            let mut in_flight_slot = Some((kind, rec));
            for (idx, (entity_id, restore_parent_entity_id)) in items.into_iter().enumerate() {
                let track = if idx == last_idx {
                    in_flight_slot.take()
                } else {
                    None
                };
                if let Err(err) = publish_signed_edit_inner(
                    shared,
                    zenoh,
                    Vec::new(),
                    track,
                    |intent, room_id, base_rev| {
                        intent.sign_edit_restore_from_trash(
                            room_id,
                            base_rev,
                            entity_id,
                            restore_parent_entity_id,
                        )
                    },
                ) {
                    if let Some((k, r)) = in_flight_slot.take() {
                        restore_undo_record_on_error(shared, k, r);
                    }
                    return Err(err);
                }
            }
            Ok(())
        }
        UndoDispatchPlan::AttachComponentWithState {
            entity_id,
            component_id,
            kind: comp_kind,
            enabled,
            properties,
        } => {
            let mut ops = Vec::with_capacity(1 + usize::from(!enabled) + properties.len());
            ops.push(EditOp {
                op: Some(Op::AttachComponent(EditAttachComponent {
                    entity_id,
                    component_id,
                    component_kind: u32::from(comp_kind.as_u16()),
                })),
            });
            if !enabled {
                ops.push(EditOp {
                    op: Some(Op::SetComponentEnabled(EditSetComponentEnabled {
                        component_id,
                        enabled: false,
                    })),
                });
            }
            for (field_id, val) in properties {
                if let Ok(bytes) = validate_and_encode_client_field(field_id, &val, &[]) {
                    ops.push(EditOp {
                        op: Some(Op::SetField(EditSetField {
                            entity_id,
                            field_id,
                            value: bytes,
                            expected_value_hash: Vec::new(),
                            component_id,
                        })),
                    });
                }
            }
            publish_signed_edit_inner(
                shared,
                zenoh,
                Vec::new(),
                Some((kind, rec)),
                |intent, room_id, base_rev| {
                    if ops.len() == 1 {
                        intent.sign_edit_attach_component(
                            room_id,
                            base_rev,
                            entity_id,
                            component_id,
                            u32::from(comp_kind.as_u16()),
                        )
                    } else {
                        intent.sign_edit_batch(room_id, base_rev, ops)
                    }
                },
            )
            .map(|_| ())
        }
        UndoDispatchPlan::DetachComponent { component_id } => publish_signed_edit_inner(
            shared,
            zenoh,
            Vec::new(),
            Some((kind, rec)),
            |intent, room_id, base_rev| {
                intent.sign_edit_detach_component(room_id, base_rev, component_id)
            },
        )
        .map(|_| ()),
        UndoDispatchPlan::Duplicate {
            source_entity_id,
            offset_xyz,
        } => publish_signed_edit_inner(
            shared,
            zenoh,
            Vec::new(),
            Some((kind, rec)),
            |intent, room_id, base_rev| {
                intent.sign_edit_duplicate(room_id, base_rev, source_entity_id, offset_xyz)
            },
        )
        .map(|_| ()),
    }
}

/// Dispatch one collaborative Undo (32-byte CAS field/transform or structural op; S9 / S13).
pub fn publish_undo(shared: &SharedState, zenoh: &zenoh::Session) -> Result<&'static str> {
    use alchemy_client_core::undo_stack::UndoFlightKind;
    let actor_id = shared.local_actor_id();
    let popped = {
        let mut s = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
        s.set_local_actor_id(actor_id);
        s.pop_undo()
    };
    let Some((rec, plan)) = popped else {
        return Ok("Nothing to Undo");
    };
    publish_undo_or_redo_step(shared, zenoh, UndoFlightKind::Undo, rec, plan)?;
    Ok("Undo sent")
}

/// Dispatch one collaborative Redo (32-byte CAS field/transform or structural op; S9 / S13).
pub fn publish_redo(shared: &SharedState, zenoh: &zenoh::Session) -> Result<&'static str> {
    use alchemy_client_core::undo_stack::UndoFlightKind;
    let actor_id = shared.local_actor_id();
    let popped = {
        let mut s = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
        s.set_local_actor_id(actor_id);
        s.pop_redo()
    };
    let Some((rec, plan)) = popped else {
        return Ok("Nothing to Redo");
    };
    publish_undo_or_redo_step(shared, zenoh, UndoFlightKind::Redo, rec, plan)?;
    Ok("Redo sent")
}

/// Sign + put `EditDuplicate` on `…/edit` for a grabbed entity subtree (S11 / S13 Undo tracking).
pub fn publish_duplicate_entity(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    source_entity_id: u32,
    offset_xyz: [f64; 3],
) -> Result<u64> {
    if source_entity_id == 0 {
        return Err(anyhow!("source_entity_id must be non-zero"));
    }
    if !offset_xyz.iter().all(|v| v.is_finite()) {
        return Err(anyhow!("duplicate offset must be finite"));
    }
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| {
            intent.sign_edit_duplicate(room_id, base_rev, source_entity_id, offset_xyz)
        },
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.note_pending_duplicate(op_id, source_entity_id, offset_xyz);
    }
    Ok(op_id)
}

/// s-736 +B hierarchy slot names (**Create order** after root `box`).
///
/// Logical nesting (not Create order):
/// `box(ObjectRoot+Grabbable)` → `assets{mesh(BoxMesh), material(PBS)}` +
/// `view{render(MeshRenderer+BoxCollider)}`.
///
/// Create sequence (this array): `box` → `assets` → `view` → `mesh` → `material` → `render`.
pub const PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES: &[&str] =
    &["box", "assets", "view", "mesh", "material", "render"];

/// Kinds attached on the `box` root in the finalize EditBatch (s-736).
pub const PROCEDURAL_BOX_ROOT_KINDS: &[alchemy_shared_sim::ComponentKind] = &[
    alchemy_shared_sim::ComponentKind::ObjectRoot,
    alchemy_shared_sim::ComponentKind::Grabbable,
];

/// Kinds attached on the `mesh` asset slot in the finalize EditBatch (s-736).
pub const PROCEDURAL_BOX_MESH_KINDS: &[alchemy_shared_sim::ComponentKind] =
    &[alchemy_shared_sim::ComponentKind::BoxMesh];

/// Kinds attached on the `material` asset slot in the finalize EditBatch (s-736).
pub const PROCEDURAL_BOX_MATERIAL_KINDS: &[alchemy_shared_sim::ComponentKind] =
    &[alchemy_shared_sim::ComponentKind::Material];

/// Kinds attached on the `render` slot in the finalize EditBatch (s-736; MeshRenderer first).
pub const PROCEDURAL_BOX_RENDER_KINDS: &[alchemy_shared_sim::ComponentKind] = &[
    alchemy_shared_sim::ComponentKind::MeshRenderer,
    alchemy_shared_sim::ComponentKind::BoxCollider,
];

/// Flattened Kind list across the hierarchy (test / Feel parity with s-718 stacking).
pub const PROCEDURAL_BOX_ATTACH_KINDS: &[alchemy_shared_sim::ComponentKind] = &[
    alchemy_shared_sim::ComponentKind::ObjectRoot,
    alchemy_shared_sim::ComponentKind::Grabbable,
    alchemy_shared_sim::ComponentKind::BoxMesh,
    alchemy_shared_sim::ComponentKind::Material,
    alchemy_shared_sim::ComponentKind::MeshRenderer,
    alchemy_shared_sim::ComponentKind::BoxCollider,
];

/// Next Create Commit the +B macro is waiting on (s-736 host-ID chain).
///
/// Keyed in [`crate::scene::SharedState::pending_procedural_box_macro_ops`] by `op_id`.
#[derive(Debug, Clone)]
pub enum ProceduralBoxMacroAwait {
    /// Root `box` Empty Create.
    BoxRoot,
    Assets {
        box_eid: u32,
        spawn_xyz: [f64; 3],
    },
    View {
        box_eid: u32,
        assets_eid: u32,
        spawn_xyz: [f64; 3],
    },
    Mesh {
        box_eid: u32,
        assets_eid: u32,
        view_eid: u32,
        spawn_xyz: [f64; 3],
    },
    Material {
        box_eid: u32,
        assets_eid: u32,
        view_eid: u32,
        mesh_eid: u32,
        spawn_xyz: [f64; 3],
    },
    /// `render` Create Commit: attach all kinds + MeshRenderer refs in one EditBatch
    /// (host control rate is 8/10s — intermediate per-Kind Attaches blow the budget).
    Render {
        box_eid: u32,
        mesh_eid: u32,
        material_eid: u32,
        spawn_xyz: [f64; 3],
    },
}

/// Parent + child slot name for the Create that follows Commit of `eid` at `step` (s-736).
///
/// `None` on [`ProceduralBoxMacroAwait::Render`] (final Attach/Ref batch only).
pub fn procedural_box_macro_next_child(
    step: &ProceduralBoxMacroAwait,
    eid: u32,
) -> Option<(u32, &'static str)> {
    match step {
        ProceduralBoxMacroAwait::BoxRoot => {
            Some((eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[1])) // assets under box
        }
        ProceduralBoxMacroAwait::Assets { box_eid, .. } => {
            Some((*box_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[2])) // view under box
        }
        ProceduralBoxMacroAwait::View { assets_eid, .. } => {
            Some((*assets_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[3])) // mesh under assets
        }
        ProceduralBoxMacroAwait::Mesh { assets_eid, .. } => {
            Some((*assets_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[4])) // material under assets
        }
        ProceduralBoxMacroAwait::Material { view_eid, .. } => {
            Some((*view_eid, PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES[5])) // render under view
        }
        ProceduralBoxMacroAwait::Render { .. } => None,
    }
}

/// Sign + put `EditCreateNode` on `…/edit` and register pending Undo tracking (S13).
pub fn publish_create_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    publish_create_node_inner(shared, zenoh, op, None, false, None)
}

/// CreateNode for s-717 parent create: register `reparent_child` **before** Zenoh put so the
/// Commit hook cannot race ahead of `pending_parent_create_ops` insertion.
pub fn publish_create_node_then_reparent(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
    reparent_child: u32,
    attach_light: bool,
) -> Result<u64> {
    if reparent_child == 0 {
        return Err(anyhow!("reparent_child must be non-zero"));
    }
    publish_create_node_inner(shared, zenoh, op, Some(reparent_child), attach_light, None)
}

/// CreateNode with optional Light auto-attach pending (S13 `+L`).
pub fn publish_create_node_with_light(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    publish_create_node_inner(shared, zenoh, op, None, true, None)
}

/// CreateNode then run the s-736 assets/view hierarchy macro after Commit (`+B`).
pub fn publish_create_node_with_procedural_box(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    publish_create_node_inner(
        shared,
        zenoh,
        op,
        None,
        false,
        Some(ProceduralBoxMacroAwait::BoxRoot),
    )
}

/// Intermediate Create in the +B hierarchy chain (register next await **before** put).
pub fn publish_create_node_procedural_box_step(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
    next: ProceduralBoxMacroAwait,
) -> Result<u64> {
    publish_create_node_inner(shared, zenoh, op, None, false, Some(next))
}

/// Empty child Create payload co-located with the root spawn pose (s-736).
pub fn procedural_box_empty_child(
    parent_entity_id: u32,
    name: &str,
    spawn_xyz: [f64; 3],
) -> alchemy_protocol::EditCreateNode {
    alchemy_protocol::EditCreateNode {
        parent_entity_id,
        name: name.into(),
        flags: 0,
        x: spawn_xyz[0],
        y: spawn_xyz[1],
        z: spawn_xyz[2],
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        half_extent: 0.0,
        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
        new_entity_id: 0,
    }
}

/// One Attach planned for the +B finalize EditBatch (s-736).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProceduralBoxFinalizeAttach {
    pub owner: u32,
    pub component_id: u64,
    pub kind: ComponentKind,
}

/// Build finalize Attach list + MeshRenderer ComponentRef SetFields (no Zenoh put).
///
/// `alloc_cid` must return non-zero peer-partitioned component ids (same as Attach put path).
pub fn procedural_box_finalize_plan(
    box_eid: u32,
    mesh_eid: u32,
    material_eid: u32,
    render_eid: u32,
    mut alloc_cid: impl FnMut() -> Result<u64>,
) -> Result<(
    Vec<ProceduralBoxFinalizeAttach>,
    Vec<alchemy_protocol::EditOp>,
)> {
    use alchemy_protocol::edit_field_id;
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::{EditAttachComponent, EditOp, EditSetField};

    if box_eid == 0 || mesh_eid == 0 || material_eid == 0 || render_eid == 0 {
        return Err(anyhow!(
            "procedural-box finalize requires non-zero entity ids"
        ));
    }

    let mut attaches: Vec<ProceduralBoxFinalizeAttach> = Vec::with_capacity(6);
    let mut push_attach = |owner: u32, kind: ComponentKind| -> Result<u64> {
        let cid = alloc_cid()?;
        if cid == 0 {
            return Err(anyhow!("allocated component_id must be non-zero"));
        }
        attaches.push(ProceduralBoxFinalizeAttach {
            owner,
            component_id: cid,
            kind,
        });
        Ok(cid)
    };

    for &kind in PROCEDURAL_BOX_ROOT_KINDS {
        let _ = push_attach(box_eid, kind)?;
    }
    let mut mesh_cid = 0u64;
    for &kind in PROCEDURAL_BOX_MESH_KINDS {
        let cid = push_attach(mesh_eid, kind)?;
        if mesh_cid == 0 {
            mesh_cid = cid;
        }
    }
    let mut material_cid = 0u64;
    for &kind in PROCEDURAL_BOX_MATERIAL_KINDS {
        let cid = push_attach(material_eid, kind)?;
        if material_cid == 0 {
            material_cid = cid;
        }
    }
    let mut renderer_cid = 0u64;
    for &kind in PROCEDURAL_BOX_RENDER_KINDS {
        let cid = push_attach(render_eid, kind)?;
        if kind == ComponentKind::MeshRenderer {
            renderer_cid = cid;
        }
    }
    if mesh_cid == 0 || material_cid == 0 || renderer_cid == 0 {
        return Err(anyhow!(
            "procedural-box finalize missing mesh/material/renderer component id"
        ));
    }

    let mut ops: Vec<EditOp> = Vec::with_capacity(attaches.len() + 2);
    for a in &attaches {
        ops.push(EditOp {
            op: Some(Op::AttachComponent(EditAttachComponent {
                entity_id: a.owner,
                component_id: a.component_id,
                component_kind: u32::from(a.kind.as_u16()),
            })),
        });
    }
    for (field_id, target) in [
        (edit_field_id::MESH_RENDERER_MESH, mesh_cid),
        (edit_field_id::MESH_RENDERER_MATERIAL, material_cid),
    ] {
        let bytes =
            validate_and_encode_client_field(field_id, &PropValue::ComponentRef(target), &[])?;
        ops.push(EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: render_eid,
                field_id,
                value: bytes,
                expected_value_hash: Vec::new(),
                component_id: renderer_cid,
            })),
        });
    }
    debug_assert!(ops.len() <= alchemy_protocol::MAX_EDIT_BATCH_OPS);
    Ok((attaches, ops))
}

/// Final +B step: one EditBatch for all Kind Attaches + MeshRenderer ComponentRefs (s-736).
///
/// Keeps the host-ID Create chain at 6 proposals + this 1 batch (=7), under the shared
/// control rate of 8/10s. Intermediate per-Kind Attaches previously exhausted the budget
/// before `render` could be created.
pub fn publish_procedural_box_finalize_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    box_eid: u32,
    mesh_eid: u32,
    material_eid: u32,
    render_eid: u32,
) -> Result<u64> {
    let actor = shared.local_actor_id();
    let (attaches, ops) =
        procedural_box_finalize_plan(box_eid, mesh_eid, material_eid, render_eid, || {
            let cid = alchemy_client_core::undo_stack::allocate_undo_component_id(actor);
            if cid == 0 {
                Err(anyhow!("allocated component_id must be non-zero"))
            } else {
                Ok(cid)
            }
        })?;
    // One SoftLease EditBatch: Attaches + MeshRenderer Ref sets. Undo records Attaches only;
    // Ref fields reverse via host authority / Despawn of the macro subtree (not field-level Undo).
    let op_id = publish_edit_batch(shared, zenoh, ops)?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        for a in attaches {
            stack.record_attach_component(a.owner, a.component_id, a.kind);
        }
    }
    Ok(op_id)
}

fn publish_create_node_inner(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
    reparent_child: Option<u32>,
    attach_light: bool,
    procedural_box_await: Option<ProceduralBoxMacroAwait>,
) -> Result<u64> {
    if attach_light && procedural_box_await.is_some() {
        return Err(anyhow!(
            "attach_light and procedural_box_await are mutually exclusive"
        ));
    }
    let spec_clone = op.clone();
    let proposal = {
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
            intent.sign_edit_create_node(room_id.as_ref(), base_scene_rev, op)
        };
        let op_id = proposal.op_id;
        // Register Commit hooks before put so localhost Zenoh cannot deliver Accept first.
        if attach_light {
            shared
                .pending_light_attach_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id);
        }
        if let Some(await_step) = procedural_box_await.clone() {
            shared
                .pending_procedural_box_macro_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id, await_step);
        }
        if let Some(child) = reparent_child {
            shared
                .pending_parent_create_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id, child);
        }
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.note_pending_create_node(op_id, spec_clone);
        }
        if let Err(err) = publish_edit_proposal(
            zenoh,
            room_id.as_ref(),
            wire_cap.as_ref(),
            room_key.as_ref(),
            room_key_epoch,
            &proposal,
        ) {
            if attach_light {
                let _ = shared
                    .pending_light_attach_ops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&op_id);
            }
            if procedural_box_await.is_some() {
                let _ = shared
                    .pending_procedural_box_macro_ops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&op_id);
            }
            if reparent_child.is_some() {
                let _ = shared
                    .pending_parent_create_ops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&op_id);
            }
            if let Ok(mut stack) = shared.undo_stack.lock() {
                let _ = stack.discard_pending_origin(op_id);
            }
            return Err(err);
        }
        proposal
    };
    Ok(proposal.op_id)
}

/// Sign + put `EditDespawn` (Trash move) and record Undo step (S13).
pub fn publish_despawn_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
) -> Result<u64> {
    publish_despawn_node_inner(shared, zenoh, entity_id, true)
}

/// Despawn without recording Undo (parent-create orphan cleanup · s-717).
pub fn publish_despawn_node_no_undo(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
) -> Result<u64> {
    publish_despawn_node_inner(shared, zenoh, entity_id, false)
}

fn publish_despawn_node_inner(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    record_undo: bool,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    let prev_parent = shared.scene_store.load().parent(entity_id).unwrap_or(0);
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_despawn(room_id, base_rev, entity_id),
    )?;
    if record_undo {
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_despawn(entity_id, prev_parent);
        }
    }
    Ok(op_id)
}

/// Sign + put `EditReparent` with `expected_parent` CAS and record Undo step (S13).
pub fn publish_reparent_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    child_entity_id: u32,
    new_parent_entity_id: u32,
) -> Result<u64> {
    publish_reparent_node_inner(shared, zenoh, child_entity_id, new_parent_entity_id, None)
}

/// Parent-create follow-up Reparent: register `pending_parent_reparent_ops` **before** put (s-717).
pub fn publish_reparent_node_for_parent_create(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    child_entity_id: u32,
    new_parent_entity_id: u32,
    already_retried: bool,
) -> Result<u64> {
    publish_reparent_node_inner(
        shared,
        zenoh,
        child_entity_id,
        new_parent_entity_id,
        Some(already_retried),
    )
}

fn publish_reparent_node_inner(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    child_entity_id: u32,
    new_parent_entity_id: u32,
    parent_create_track: Option<bool>,
) -> Result<u64> {
    if child_entity_id == 0 || child_entity_id == new_parent_entity_id {
        return Err(anyhow!("invalid reparent ids"));
    }
    let expected_parent = shared
        .scene_store
        .load()
        .parent(child_entity_id)
        .unwrap_or(0);
    if expected_parent == new_parent_entity_id {
        return Ok(0);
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
        // Named fields: positional swap used to send expected=new Empty → host STALE and
        // orphan Empty at the prior parent / root (s-717 parent-create).
        intent.sign_edit_reparent(
            room_id.as_ref(),
            base_scene_rev,
            crate::sync::intent_session::EditReparentSpec {
                child_entity_id,
                expected_parent_entity_id: expected_parent,
                new_parent_entity_id,
            },
        )
    };
    let op_id = proposal.op_id;
    if let Some(already_retried) = parent_create_track {
        shared
            .pending_parent_reparent_ops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                op_id,
                (new_parent_entity_id, child_entity_id, already_retried),
            );
    }
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_reparent(child_entity_id, expected_parent, new_parent_entity_id);
    }
    if let Err(err) = publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        wire_cap.as_ref(),
        room_key.as_ref(),
        room_key_epoch,
        &proposal,
    ) {
        if parent_create_track.is_some() {
            let _ = shared
                .pending_parent_reparent_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&op_id);
        }
        if let Ok(mut stack) = shared.undo_stack.lock() {
            let _ = stack.discard_reparent_record(child_entity_id, new_parent_entity_id);
        }
        return Err(err);
    }
    Ok(op_id)
}

/// Sign + put `EditSetField(ROT_QUAT)` with 32-byte CAS and record Undo step (S13).
pub fn publish_set_node_rotation(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    before_quat: [f64; 4],
    after_quat: [f64; 4],
) -> Result<u64> {
    if entity_id == 0
        || !before_quat.iter().all(|v| v.is_finite())
        || !after_quat.iter().all(|v| v.is_finite())
    {
        return Err(anyhow!("invalid rotation commit arguments"));
    }
    let expected = alchemy_protocol::hash_quat_f64(before_quat).to_vec();
    let value = alchemy_protocol::encode_quat_f64(after_quat).to_vec();
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| {
            intent.sign_edit_set_field(
                room_id,
                base_rev,
                entity_id,
                alchemy_protocol::edit_field_id::ROT_QUAT,
                value,
                expected,
            )
        },
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_rot(entity_id, before_quat, after_quat);
    }
    Ok(op_id)
}

/// Sign + put `EditSetField(SCALE_{X,Y,Z})` with 32-byte CAS and record Undo step (S13).
pub fn publish_set_node_scale(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    entries: &[(u32, f64, f64)],
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    let mut fields = Vec::with_capacity(entries.len());
    for &(field_id, before, after) in entries {
        if !alchemy_protocol::is_scale_field_id(field_id)
            || !before.is_finite()
            || !after.is_finite()
            || before <= 0.0
            || after <= 0.0
            || before == after
        {
            continue;
        }
        fields.push(alchemy_protocol::EditSetField {
            entity_id,
            field_id,
            value: alchemy_protocol::encode_f64(after).to_vec(),
            expected_value_hash: alchemy_protocol::hash_f64(before).to_vec(),
            component_id: 0,
        });
    }
    if fields.is_empty() {
        return Ok(0);
    }
    // Pending overlay bridges draw/Inspector until EditCommit (Grab-release Scale · s-696).
    let pending_ops: Vec<PendingEditOp> = entries
        .iter()
        .filter(|&&(field_id, before, after)| {
            alchemy_protocol::is_scale_field_id(field_id)
                && before.is_finite()
                && after.is_finite()
                && before > 0.0
                && after > 0.0
                && before != after
        })
        .map(|&(field_id, _, after)| PendingEditOp::SetNodeField {
            entity_id,
            field_id,
            value: alchemy_shared_sim::PropValue::F32(after as f32),
        })
        .collect();
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        pending_ops,
        None,
        |intent, room_id, base_rev| intent.sign_edit_set_fields(room_id, base_rev, fields),
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_scale_axes(entity_id, entries);
    }
    Ok(op_id)
}

/// Sign + put an atomic multi-op `EditProposal` batch on `…/edit` (S13 / S14).
pub fn publish_edit_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    ops: Vec<alchemy_protocol::EditOp>,
) -> Result<u64> {
    if ops.is_empty() || ops.len() > alchemy_protocol::MAX_EDIT_BATCH_OPS {
        return Err(anyhow!("invalid batch op count"));
    }
    publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_batch(room_id, base_rev, ops),
    )
}

/// Sign + put volatile Transform (Pos / Rot / Scale) scrub preview on `…/scrub` (S14).
///
/// Used by 3D Gizmo drag (Desktop & OpenXR) and OpenXR two-hand manipulation.
pub fn publish_inspector_transform_volatile(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    xyz: [f64; 3],
    quat_xyzw: [f64; 4],
    scale: [f64; 3],
    dirty_mask: u32,
) -> Result<()> {
    if entity_id == 0 || dirty_mask == 0 {
        return Ok(());
    }
    if !xyz.iter().all(|v| v.is_finite())
        || !quat_xyzw.iter().all(|v| v.is_finite())
        || !scale.iter().all(|v| v.is_finite() && *v > 0.0)
    {
        return Ok(());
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
        intent.sign_inspector_transform_scrub(
            room_id.as_ref(),
            entity_id,
            xyz,
            quat_xyzw,
            scale,
            dirty_mask,
        )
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

/// Convert [`alchemy_client_core::gizmo::GizmoCommitEntry`] deltas into CAS-guarded `EditOp`s (S14).
pub fn build_gizmo_commit_ops(
    entries: &[alchemy_client_core::gizmo::GizmoCommitEntry],
) -> Vec<alchemy_protocol::EditOp> {
    use alchemy_protocol::{edit_field_id, edit_op::Op, EditOp, EditSetField};
    let mut ops = Vec::with_capacity(entries.len() * 3);
    for entry in entries {
        if entry.entity_id == 0 {
            continue;
        }
        if entry.pos_dirty {
            for axis in 0..3 {
                let before = entry.before.pos[axis];
                let after = entry.after.pos[axis];
                if !before.is_finite()
                    || !after.is_finite()
                    || (after - before).abs() <= alchemy_client_core::gizmo::GIZMO_POS_COMMIT_EPS
                {
                    continue;
                }
                if let Some(field_id) = pos_field_id_for_axis(axis) {
                    ops.push(EditOp {
                        op: Some(Op::SetField(EditSetField {
                            entity_id: entry.entity_id,
                            field_id,
                            value: alchemy_protocol::encode_f64(after).to_vec(),
                            expected_value_hash: hash_f64(before).to_vec(),
                            component_id: 0,
                        })),
                    });
                }
            }
        }
        if entry.rot_dirty {
            let bq = [
                entry.before.rot[0] as f64,
                entry.before.rot[1] as f64,
                entry.before.rot[2] as f64,
                entry.before.rot[3] as f64,
            ];
            let aq = [
                entry.after.rot[0] as f64,
                entry.after.rot[1] as f64,
                entry.after.rot[2] as f64,
                entry.after.rot[3] as f64,
            ];
            if bq.iter().all(|v| v.is_finite()) && aq.iter().all(|v| v.is_finite()) {
                ops.push(EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: entry.entity_id,
                        field_id: edit_field_id::ROT_QUAT,
                        value: alchemy_protocol::encode_quat_f64(aq).to_vec(),
                        expected_value_hash: alchemy_protocol::hash_quat_f64(bq).to_vec(),
                        component_id: 0,
                    })),
                });
            }
        }
        if entry.scale_dirty {
            let scale_fields = [
                edit_field_id::SCALE_X,
                edit_field_id::SCALE_Y,
                edit_field_id::SCALE_Z,
            ];
            for (axis, &field_id) in scale_fields.iter().enumerate() {
                let before = entry.before.scale[axis] as f64;
                let after = entry.after.scale[axis] as f64;
                if !before.is_finite()
                    || !after.is_finite()
                    || before <= 0.0
                    || after <= 0.0
                    || (after - before).abs()
                        <= alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS as f64
                {
                    continue;
                }
                ops.push(EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: entry.entity_id,
                        field_id,
                        value: alchemy_protocol::encode_f64(after).to_vec(),
                        expected_value_hash: hash_f64(before).to_vec(),
                        component_id: 0,
                    })),
                });
            }
        }
    }
    ops
}

/// Partition `(EditSetField, Option<PendingEditOp>)` items into batches of at most
/// `MAX_EDIT_BATCH_OPS` without splitting fields belonging to the same `entity_id` across
/// batches, keeping each chunk's pending overlays aligned with that chunk's Commit (S14).
fn chunk_set_field_pairs_by_entity(
    entries: Vec<(alchemy_protocol::EditSetField, Option<PendingEditOp>)>,
) -> Vec<(Vec<alchemy_protocol::EditSetField>, Vec<PendingEditOp>)> {
    let max_ops = alchemy_protocol::MAX_EDIT_BATCH_OPS.max(1);
    let mut chunks: Vec<(Vec<alchemy_protocol::EditSetField>, Vec<PendingEditOp>)> = Vec::new();
    let mut cur_fields: Vec<alchemy_protocol::EditSetField> = Vec::new();
    let mut cur_pending: Vec<PendingEditOp> = Vec::new();
    let mut iter = entries.into_iter().peekable();
    while let Some(first) = iter.next() {
        let eid = first.0.entity_id;
        let mut group = vec![first];
        while let Some((next_f, _)) = iter.peek() {
            if next_f.entity_id != eid {
                break;
            }
            group.push(iter.next().unwrap());
        }
        if group.len() > max_ops {
            if !cur_fields.is_empty() {
                chunks.push((
                    std::mem::take(&mut cur_fields),
                    std::mem::take(&mut cur_pending),
                ));
            }
            while !group.is_empty() {
                let take_n = group.len().min(max_ops);
                let mut sub_f = Vec::with_capacity(take_n);
                let mut sub_p = Vec::new();
                for (f, p) in group.drain(..take_n) {
                    sub_f.push(f);
                    if let Some(op) = p {
                        sub_p.push(op);
                    }
                }
                chunks.push((sub_f, sub_p));
            }
        } else {
            if !cur_fields.is_empty() && cur_fields.len() + group.len() > max_ops {
                chunks.push((
                    std::mem::take(&mut cur_fields),
                    std::mem::take(&mut cur_pending),
                ));
            }
            for (f, p) in group {
                cur_fields.push(f);
                if let Some(op) = p {
                    cur_pending.push(op);
                }
            }
        }
    }
    if !cur_fields.is_empty() {
        chunks.push((cur_fields, cur_pending));
    }
    chunks
}

/// Filter out selected descendants whose ancestor is already present in `entity_ids` (S14).
///
/// Prevents duplicate `NOT_FOUND` failures during batch Despawn and redundant subtree copies
/// during multi-Duplicate when both a parent and its child are selected simultaneously.
pub fn filter_topmost_selected(
    scene: &alchemy_shared_sim::SceneStore,
    entity_ids: &[u32],
) -> Vec<u32> {
    let mut unique: Vec<u32> = Vec::with_capacity(entity_ids.len());
    for &id in entity_ids {
        if id != 0 && !unique.contains(&id) {
            unique.push(id);
        }
    }
    unique
        .iter()
        .copied()
        .filter(|&id| {
            let mut cur = scene.parent(id).unwrap_or(0);
            let mut steps = 0usize;
            while cur != 0 && steps < alchemy_shared_sim::MAX_PARENT_HOPS + 1 {
                if unique.contains(&cur) {
                    return false;
                }
                cur = scene.parent(cur).unwrap_or(0);
                steps += 1;
            }
            true
        })
        .collect()
}

/// Partition Gizmo commit entries into batches of at most `MAX_EDIT_BATCH_OPS`
/// while keeping all Transform ops for each entity inside a single batch (S14).
pub fn chunk_gizmo_commit_ops(
    entries: &[alchemy_client_core::gizmo::GizmoCommitEntry],
) -> Vec<Vec<alchemy_protocol::EditOp>> {
    let max_ops = alchemy_protocol::MAX_EDIT_BATCH_OPS.max(1);
    let mut chunks: Vec<Vec<alchemy_protocol::EditOp>> = Vec::new();
    let mut current: Vec<alchemy_protocol::EditOp> = Vec::new();
    for entry in entries {
        let entity_ops = build_gizmo_commit_ops(std::slice::from_ref(entry));
        if entity_ops.is_empty() {
            continue;
        }
        if !current.is_empty() && current.len() + entity_ops.len() > max_ops {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend(entity_ops);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Sign + put Gizmo / VR two-hand transform commits on `…/edit` (atomic batches + 1-step Undo · S14).
pub fn publish_gizmo_commit(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entries: &[alchemy_client_core::gizmo::GizmoCommitEntry],
) -> Result<usize> {
    use alchemy_client_core::undo_stack::{UndoStepValue, UndoTransformPair};
    let chunks = chunk_gizmo_commit_ops(entries);
    if chunks.is_empty() {
        return Ok(0);
    }
    let total_ops: usize = chunks.iter().map(Vec::len).sum();
    for chunk in chunks {
        publish_edit_batch(shared, zenoh, chunk)?;
    }
    let mut undo_pairs = Vec::with_capacity(total_ops);
    for entry in entries {
        if entry.entity_id == 0 {
            continue;
        }
        if entry.pos_dirty {
            for axis in 0..3 {
                let b = entry.before.pos[axis];
                let a = entry.after.pos[axis];
                if !b.is_finite()
                    || !a.is_finite()
                    || (a - b).abs() <= alchemy_client_core::gizmo::GIZMO_POS_COMMIT_EPS
                {
                    continue;
                }
                if let Some(fid) = pos_field_id_for_axis(axis) {
                    undo_pairs.push(UndoTransformPair {
                        entity_id: entry.entity_id,
                        field_id: fid,
                        before: UndoStepValue::PosF64(b),
                        after: UndoStepValue::PosF64(a),
                        before_hash: hash_f64(b),
                        after_hash: hash_f64(a),
                    });
                }
            }
        }
        if entry.rot_dirty {
            let bq = [
                entry.before.rot[0] as f64,
                entry.before.rot[1] as f64,
                entry.before.rot[2] as f64,
                entry.before.rot[3] as f64,
            ];
            let aq = [
                entry.after.rot[0] as f64,
                entry.after.rot[1] as f64,
                entry.after.rot[2] as f64,
                entry.after.rot[3] as f64,
            ];
            if bq.iter().all(|v| v.is_finite()) && aq.iter().all(|v| v.is_finite()) {
                undo_pairs.push(UndoTransformPair {
                    entity_id: entry.entity_id,
                    field_id: alchemy_protocol::edit_field_id::ROT_QUAT,
                    before: UndoStepValue::RotQuatF64(bq),
                    after: UndoStepValue::RotQuatF64(aq),
                    before_hash: alchemy_protocol::hash_quat_f64(bq),
                    after_hash: alchemy_protocol::hash_quat_f64(aq),
                });
            }
        }
        if entry.scale_dirty {
            let scale_fields = [
                alchemy_protocol::edit_field_id::SCALE_X,
                alchemy_protocol::edit_field_id::SCALE_Y,
                alchemy_protocol::edit_field_id::SCALE_Z,
            ];
            for (axis, &fid) in scale_fields.iter().enumerate() {
                let b = entry.before.scale[axis] as f64;
                let a = entry.after.scale[axis] as f64;
                if !b.is_finite()
                    || !a.is_finite()
                    || b <= 0.0
                    || a <= 0.0
                    || (a - b).abs() <= alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS as f64
                {
                    continue;
                }
                undo_pairs.push(UndoTransformPair {
                    entity_id: entry.entity_id,
                    field_id: fid,
                    before: UndoStepValue::ScaleF64(b),
                    after: UndoStepValue::ScaleF64(a),
                    before_hash: hash_f64(b),
                    after_hash: hash_f64(a),
                });
            }
        }
    }
    if !undo_pairs.is_empty() {
        if let Ok(mut stack) = shared.undo_stack.lock() {
            stack.record_transform_batch(undo_pairs);
        }
    }
    Ok(total_ops)
}

/// Sign + put `EditDespawn` for multiple selected entities (S14).
///
/// Uses per-entity `EditDespawn` so mixed selections containing world-server overlay entities
/// (which reject inside `EditBatch`) or a peer-leased sibling do not fail the entire group.
pub fn publish_despawn_nodes_batch(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_ids: &[u32],
) -> Result<usize> {
    let scene = shared.scene_store.load();
    let topmost = filter_topmost_selected(&scene, entity_ids);
    if topmost.is_empty() {
        return Ok(0);
    }
    if topmost.len() == 1 {
        publish_despawn_node(shared, zenoh, topmost[0])?;
        return Ok(1);
    }
    let mut dispatched: Vec<(u32, u32)> = Vec::with_capacity(topmost.len());
    for id in topmost {
        let prev_parent = scene.parent(id).unwrap_or(0);
        publish_signed_edit_inner(
            shared,
            zenoh,
            Vec::new(),
            None,
            |intent, room_id, base_rev| intent.sign_edit_despawn(room_id, base_rev, id),
        )?;
        dispatched.push((id, prev_parent));
    }
    let count = dispatched.len();
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_multi_despawn(dispatched);
    }
    Ok(count)
}

/// Duplicate multiple selected entities in deterministic order (S14).
pub fn publish_duplicate_nodes_multi(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_ids: &[u32],
) -> Result<usize> {
    let scene = shared.scene_store.load();
    let topmost = filter_topmost_selected(&scene, entity_ids);
    let mut count = 0usize;
    for id in topmost {
        publish_duplicate_entity(shared, zenoh, id, [0.35, 0.0, 0.0])?;
        count += 1;
    }
    Ok(count)
}

/// Sign + put node-level `EditSetField` (`component_id == 0`) on `…/edit` and record
/// [`PendingEditOp::SetNodeField`] (S6).
pub fn publish_set_node_field(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
    field_id: u32,
    value: PropValue,
    expected_value_hash: Vec<u8>,
) -> Result<u64> {
    if entity_id == 0 {
        return Err(anyhow!("entity_id must be non-zero"));
    }
    if alchemy_protocol::is_pos_field_id(field_id) {
        return Err(anyhow!(
            "POS_* field_id {field_id} must use publish_pos_commit_axes"
        ));
    }
    let bytes = validate_and_encode_client_field(field_id, &value, &expected_value_hash)?;
    publish_signed_edit_with_pending(
        shared,
        zenoh,
        Some(PendingEditOp::SetNodeField {
            entity_id,
            field_id,
            value,
        }),
        |intent, room_id, base_rev| {
            intent.sign_edit_set_field(
                room_id,
                base_rev,
                entity_id,
                field_id,
                bytes,
                expected_value_hash,
            )
        },
    )
}

/// Test-only: build proposal without Zenoh (hash / field wiring).
///
/// Mirrors [`publish_inspector_pos_commit`]: empty dirty → `None` (no sign / no ops).
#[cfg(test)]
pub fn sign_inspector_pos_for_test(
    intent: &mut IntentSession,
    room_id: &str,
    scrub: &InspectorScrub,
) -> Option<EditProposal> {
    let axes = dirty_pos_commits(scrub);
    if axes.is_empty() {
        return None;
    }
    Some(intent.sign_edit_set_fields_pos(room_id, 0, scrub.entity_id, &axes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial_lens::extract::INSPECT_FIELD_POS_X;
    use alchemy_protocol::encode_f64;
    use alchemy_protocol::wire_crypto::verify_inspector_pos_scrub;

    fn scrub_xy_dirty() -> InspectorScrub {
        InspectorScrub {
            field_binding: INSPECT_FIELD_POS_X,
            row: 1,
            entity_id: 10,
            start_uv: [0.0, 0.0],
            last_uv: [0.0, 0.0],
            base_xyz: [1.0, 2.0, 3.0],
            draft_xyz: [2.5, 4.0, 3.0],
            dirty: [true, true, false],
            expected_hash: [hash_f64(1.0), hash_f64(2.0), hash_f64(3.0)],
        }
    }

    #[test]
    fn expected_hash_matches_encode() {
        let v = 1.5_f64;
        assert_eq!(expected_hash_for_axis(v), hash_f64(v));
        assert_eq!(
            expected_hash_for_axis(v),
            alchemy_protocol::field_value_hash(&encode_f64(v))
        );
    }

    #[test]
    fn dirty_pos_commits_skips_clean_axes() {
        let scrub = scrub_xy_dirty();
        let axes = dirty_pos_commits(&scrub);
        assert_eq!(axes.len(), 2);
        assert_eq!(axes[0].field_id, alchemy_protocol::edit_field_id::POS_X);
        assert_eq!(axes[1].field_id, alchemy_protocol::edit_field_id::POS_Y);
        assert_eq!(axes[0].value, 2.5);
        assert_eq!(axes[1].value, 4.0);
    }

    #[test]
    fn sign_set_fields_one_proposal_multi_ops() {
        let mut intent = IntentSession::new();
        let scrub = scrub_xy_dirty();
        let p = sign_inspector_pos_for_test(&mut intent, "room", &scrub).expect("dirty → proposal");
        assert_eq!(p.ops.len(), 2);
        assert_eq!(p.control_seq, 1);
        assert_eq!(p.op_id, 1);
        match p.ops[0].op.as_ref().unwrap() {
            alchemy_protocol::edit_op::Op::SetField(f) => {
                assert_eq!(f.entity_id, 10);
                assert_eq!(f.field_id, alchemy_protocol::edit_field_id::POS_X);
                assert_eq!(f.value, encode_f64(2.5).to_vec());
                assert_eq!(f.expected_value_hash, hash_f64(1.0).to_vec());
            }
            _ => panic!("expected SetField"),
        }
        match p.ops[1].op.as_ref().unwrap() {
            alchemy_protocol::edit_op::Op::SetField(f) => {
                assert_eq!(f.field_id, alchemy_protocol::edit_field_id::POS_Y);
                assert_eq!(f.value, encode_f64(4.0).to_vec());
            }
            _ => panic!("expected SetField"),
        }
        // Second call advances seq once more (proposal-unit).
        let p2 =
            sign_inspector_pos_for_test(&mut intent, "room", &scrub).expect("dirty → proposal");
        assert_eq!(p2.control_seq, 2);
        assert_eq!(p2.ops.len(), 2);
    }

    #[test]
    fn clean_scrub_yields_no_ops_contract() {
        // Mid-drag / no-delta release: dirty all false → 0 edit ops (no …/edit).
        let scrub = InspectorScrub {
            field_binding: INSPECT_FIELD_POS_X,
            row: 1,
            entity_id: 10,
            start_uv: [0.0, 0.0],
            last_uv: [0.0, 0.0],
            base_xyz: [1.0, 2.0, 3.0],
            draft_xyz: [1.0, 2.0, 3.0],
            dirty: [false; 3],
            expected_hash: [hash_f64(1.0), hash_f64(2.0), hash_f64(3.0)],
        };
        assert!(dirty_pos_commits(&scrub).is_empty());
        let mut intent = IntentSession::new();
        assert!(
            sign_inspector_pos_for_test(&mut intent, "room", &scrub).is_none(),
            "test helper matches publish early-return"
        );
    }

    #[test]
    fn sign_volatile_scrub_advances_scrub_seq_not_control() {
        let mut intent = IntentSession::new();
        let scrub = scrub_xy_dirty();
        let msg =
            intent.sign_inspector_pos_scrub("room", scrub.entity_id, scrub.draft_xyz, scrub.dirty);
        assert_eq!(msg.scrub_seq, 1);
        assert_eq!(
            msg.dirty_mask,
            alchemy_protocol::scrub_dirty::X | alchemy_protocol::scrub_dirty::Y
        );
        assert!(verify_inspector_pos_scrub(&msg).is_ok());
        let msg2 =
            intent.sign_inspector_pos_scrub("room", scrub.entity_id, scrub.draft_xyz, scrub.dirty);
        assert_eq!(msg2.scrub_seq, 2);
        // control_seq untouched (still 0 until edit).
        let p = sign_inspector_pos_for_test(&mut intent, "room", &scrub).expect("edit");
        assert_eq!(p.control_seq, 1);
    }

    #[test]
    fn grab_release_delta_emits_only_moved_finite_axes() {
        let unchanged = dirty_pos_commits_from_delta(
            [1.0, 2.0, 3.0],
            [1.0, 2.0 + 5e-5, 3.0],
            [1.0, 2.0 + 5e-5, 3.0],
            GRAB_RELEASE_COMMIT_EPS_M,
        );
        assert!(unchanged.is_empty());

        let moved = dirty_pos_commits_from_delta(
            [1.0, 2.0, 3.0],
            [1.5, 2.0, 3.25],
            [1.45, 2.0, 3.2],
            GRAB_RELEASE_COMMIT_EPS_M,
        );
        assert_eq!(moved.len(), 2);
        assert_eq!(moved[0].field_id, alchemy_protocol::edit_field_id::POS_X);
        assert_eq!(moved[0].value, 1.5);
        assert_eq!(moved[0].expected_hash, hash_f64(1.45));
        assert_eq!(moved[1].field_id, alchemy_protocol::edit_field_id::POS_Z);
        assert_eq!(moved[1].value, 3.25);
        assert_eq!(moved[1].expected_hash, hash_f64(3.2));

        let non_finite = dirty_pos_commits_from_delta(
            [1.0, f64::NAN, 3.0],
            [f64::INFINITY, 2.0, 4.0],
            [1.0, 2.0, 3.9],
            GRAB_RELEASE_COMMIT_EPS_M,
        );
        assert_eq!(non_finite.len(), 1);
        assert_eq!(
            non_finite[0].field_id,
            alchemy_protocol::edit_field_id::POS_Z
        );
    }

    #[test]
    fn sign_component_lifecycle_and_set_component_field_proposals() {
        use alchemy_protocol::edit_op::Op;
        use alchemy_protocol::wire_crypto::verify_edit_proposal;
        use alchemy_protocol::{edit_field_id, encode_f32};

        let mut intent = IntentSession::new();
        let p_attach = intent.sign_edit_attach_component(
            "room",
            0,
            10,
            1001,
            u32::from(ComponentKind::Light.as_u16()),
        );
        assert!(verify_edit_proposal(&p_attach).is_ok());
        assert!(matches!(
            p_attach.ops[0].op,
            Some(Op::AttachComponent(ref a)) if a.entity_id == 10 && a.component_id == 1001
        ));

        let p_set = intent.sign_edit_set_component_field(
            "room",
            1,
            10,
            1001,
            edit_field_id::LIGHT_RANGE,
            encode_f32(25.0).to_vec(),
            vec![],
        );
        assert!(verify_edit_proposal(&p_set).is_ok());
        assert!(matches!(
            p_set.ops[0].op,
            Some(Op::SetField(ref f))
                if f.entity_id == 10
                    && f.component_id == 1001
                    && f.field_id == edit_field_id::LIGHT_RANGE
        ));

        let p_en = intent.sign_edit_set_component_enabled("room", 2, 1001, false);
        assert!(verify_edit_proposal(&p_en).is_ok());
        assert!(matches!(
            p_en.ops[0].op,
            Some(Op::SetComponentEnabled(ref e)) if e.component_id == 1001 && !e.enabled
        ));

        let p_det = intent.sign_edit_detach_component("room", 3, 1001);
        assert!(verify_edit_proposal(&p_det).is_ok());
        assert!(matches!(
            p_det.ops[0].op,
            Some(Op::DetachComponent(ref d)) if d.component_id == 1001
        ));

        // Client pre-send validation rejects invalid values and bad hash lengths.
        assert!(validate_and_encode_client_field(
            edit_field_id::LIGHT_RANGE,
            &PropValue::F32(25.0),
            &[]
        )
        .is_ok());
        assert!(validate_and_encode_client_field(
            edit_field_id::LIGHT_RANGE,
            &PropValue::F32(0.0),
            &[]
        )
        .is_err());
        assert!(validate_and_encode_client_field(
            edit_field_id::LIGHT_RANGE,
            &PropValue::F32(25.0),
            &[0xAA; 16]
        )
        .is_err());
    }

    #[test]
    fn s14_gizmo_drag_scrub_and_commit_wire_convergence_desktop_and_xr() {
        use alchemy_protocol::wire_crypto::{verify_edit_proposal, verify_inspector_pos_scrub};
        use alchemy_protocol::{decode_f64, edit_field_id, edit_op::Op, scrub_dirty};
        use glam::Vec3;

        use alchemy_client_core::gizmo::{
            GizmoCommand, GizmoMode, GizmoRuntime, GizmoSpace, GizmoTargetPose, SnapConfig,
        };

        let mut intent = IntentSession::new();
        let target0 = GizmoTargetPose {
            entity_id: 14,
            pos: [0.0, 1.0, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        };
        let t0_ms: u64 = 0;
        let snap = SnapConfig {
            grid_step_m: 0.25,
            angle_step_deg: 15.0,
            scale_step: 0.25,
        };

        // ---- Path A: Desktop mouse-ray 3D Gizmo Translate drag -> scrub -> release commit ----
        let mut desktop_rt = GizmoRuntime::default();
        let cam_pos = Vec3::new(0.0, 1.0, 5.0);
        // Hover & press on +X arrow (at x=0.5, y=1.0, z=0.0).
        let cmds_press = desktop_rt.tick_pointer(
            &[target0],
            GizmoMode::Translate,
            GizmoSpace::World,
            snap,
            cam_pos,
            Some((Vec3::new(0.5, 1.0, 5.0), Vec3::NEG_Z)),
            true,
            false,
            false,
            t0_ms,
        );
        assert!(cmds_press.is_empty());
        assert!(desktop_rt.is_dragging());

        // Drag +1.30m along +X -> snapped to +1.25m -> emits VolatileScrub signed for `…/scrub`.
        let cmds_drag = desktop_rt.tick_pointer(
            &[target0],
            GizmoMode::Translate,
            GizmoSpace::World,
            snap,
            cam_pos,
            Some((Vec3::new(1.80, 1.0, 5.0), Vec3::NEG_Z)),
            true,
            false,
            false,
            t0_ms + 50,
        );
        assert_eq!(cmds_drag.len(), 1);
        match &cmds_drag[0] {
            GizmoCommand::VolatileScrub {
                entity_id,
                pos,
                rot,
                scale,
                dirty_mask,
            } => {
                assert_eq!(*entity_id, 14);
                assert!((pos[0] - 1.25).abs() < 1e-4);
                assert_ne!(*dirty_mask & scrub_dirty::X, 0);
                let signed_scrub = intent.sign_inspector_transform_scrub(
                    "local",
                    *entity_id,
                    *pos,
                    *rot,
                    *scale,
                    *dirty_mask,
                );
                assert!(verify_inspector_pos_scrub(&signed_scrub).is_ok());
                assert!((signed_scrub.x - 1.25).abs() < 1e-4);
            }
            other => panic!("expected VolatileScrub, got {other:?}"),
        }

        // Release -> emits Commit -> build_gizmo_commit_ops -> signed EditProposal batch.
        let cmds_rel = desktop_rt.tick_pointer(
            &[target0],
            GizmoMode::Translate,
            GizmoSpace::World,
            snap,
            cam_pos,
            Some((Vec3::new(1.80, 1.0, 5.0), Vec3::NEG_Z)),
            false,
            false,
            false,
            t0_ms + 90,
        );
        assert_eq!(cmds_rel.len(), 1);
        let entries = match &cmds_rel[0] {
            GizmoCommand::Commit(e) => e,
            other => panic!("expected Commit, got {other:?}"),
        };
        let ops = build_gizmo_commit_ops(entries);
        assert_eq!(ops.len(), 1);
        let proposal = intent.sign_edit_batch("local", 1, ops);
        assert!(verify_edit_proposal(&proposal).is_ok());
        match &proposal.ops[0].op {
            Some(Op::SetField(sf)) => {
                assert_eq!(sf.entity_id, 14);
                assert_eq!(sf.field_id, edit_field_id::POS_X);
                assert_eq!(sf.expected_value_hash, hash_f64(0.0).to_vec());
                assert!((decode_f64(&sf.value).unwrap() - 1.25).abs() < 1e-4);
            }
            other => panic!("expected POS_X SetField, got {other:?}"),
        }

        // ---- Path B: OpenXR two-hand manipulation -> scrub -> release atomic POS+ROT+SCALE commit ----
        let mut xr_rt = GizmoRuntime::default();
        assert!(xr_rt
            .tick_two_hand(
                &[target0],
                SnapConfig::default(),
                Some(Vec3::new(-0.25, 1.0, 0.0)),
                Some(Vec3::new(0.25, 1.0, 0.0)),
                true,
                false,
                t0_ms,
            )
            .is_empty());
        let xr_scrub = xr_rt.tick_two_hand(
            &[target0],
            SnapConfig::default(),
            Some(Vec3::new(0.0, 1.5, 0.5)),
            Some(Vec3::new(0.0, 1.5, -0.5)),
            true,
            false,
            t0_ms + 50,
        );
        assert_eq!(xr_scrub.len(), 1);
        match &xr_scrub[0] {
            GizmoCommand::VolatileScrub {
                entity_id,
                pos,
                rot,
                scale,
                dirty_mask,
            } => {
                assert_eq!(*entity_id, 14);
                assert_eq!(*dirty_mask, scrub_dirty::ANY);
                assert!((pos[1] - 1.5).abs() < 1e-4);
                assert!((scale[0] - 2.0).abs() < 1e-4);
                let signed = intent.sign_inspector_transform_scrub(
                    "local",
                    *entity_id,
                    *pos,
                    *rot,
                    *scale,
                    *dirty_mask,
                );
                assert!(verify_inspector_pos_scrub(&signed).is_ok());
            }
            other => panic!("expected XR VolatileScrub, got {other:?}"),
        }
        let xr_rel = xr_rt.tick_two_hand(
            &[target0],
            SnapConfig::default(),
            Some(Vec3::new(0.0, 1.5, 0.5)),
            Some(Vec3::new(0.0, 1.5, -0.5)),
            false,
            false,
            t0_ms + 90,
        );
        assert_eq!(xr_rel.len(), 1);
        let xr_entries = match &xr_rel[0] {
            GizmoCommand::Commit(e) => e,
            other => panic!("expected XR Commit, got {other:?}"),
        };
        let xr_ops = build_gizmo_commit_ops(xr_entries);
        // 1 POS_Y + 1 ROT_QUAT + 3 SCALE_{X,Y,Z} = 5 ops in 1 atomic EditProposal batch.
        assert_eq!(xr_ops.len(), 5);
        let xr_prop = intent.sign_edit_batch("local", 2, xr_ops);
        assert!(verify_edit_proposal(&xr_prop).is_ok());
    }

    #[test]
    fn s14_chunk_gizmo_commit_ops_keeps_entity_atomic_and_topmost_filter() {
        use alchemy_client_core::gizmo::{GizmoCommitEntry, GizmoTargetPose};
        use alchemy_protocol::edit_op::Op;
        use alchemy_shared_sim::SceneStore;

        // 5 entities * 7 ops (3 POS + 1 ROT + 3 SCALE) = 35 ops > MAX_EDIT_BATCH_OPS (32).
        // Must split cleanly at entity boundary: 4 entities (28 ops) + 1 entity (7 ops).
        let entries: Vec<GizmoCommitEntry> = (1..=5u32)
            .map(|id| GizmoCommitEntry {
                entity_id: id,
                before: GizmoTargetPose {
                    entity_id: id,
                    pos: [0.0, 0.0, 0.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                },
                after: GizmoTargetPose {
                    entity_id: id,
                    pos: [1.0, 2.0, 3.0],
                    rot: [0.0, 0.7071, 0.0, 0.7071],
                    scale: [2.0, 2.0, 2.0],
                },
                pos_dirty: true,
                rot_dirty: true,
                scale_dirty: true,
            })
            .collect();
        let chunks = chunk_gizmo_commit_ops(&entries);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 28);
        assert_eq!(chunks[1].len(), 7);
        // Entity 5 must appear exclusively in chunk 1 (never split across chunks).
        for op in &chunks[1] {
            match &op.op {
                Some(Op::SetField(sf)) => assert_eq!(sf.entity_id, 5),
                other => panic!("unexpected op: {other:?}"),
            }
        }

        // filter_topmost_selected drops descendants when an ancestor is also selected.
        let mut scene = SceneStore::new();
        assert!(scene.seed_node(10, None));
        assert!(scene.seed_node(20, Some(10)));
        assert!(scene.seed_node(30, Some(20)));
        assert!(scene.seed_node(40, None));
        assert_eq!(
            filter_topmost_selected(&scene, &[20, 10, 30, 40, 10]),
            vec![10, 40]
        );
    }

    /// s-719 / s-736: flattened Kind list still matches Feel / s-718 stacking order.
    #[test]
    fn s719_procedural_box_attach_kinds_match_stacking_order() {
        use alchemy_shared_sim::ComponentKind;
        assert_eq!(PROCEDURAL_BOX_ATTACH_KINDS.len(), 6);
        assert_eq!(
            PROCEDURAL_BOX_ATTACH_KINDS,
            &[
                ComponentKind::ObjectRoot,
                ComponentKind::Grabbable,
                ComponentKind::BoxMesh,
                ComponentKind::Material,
                ComponentKind::MeshRenderer,
                ComponentKind::BoxCollider,
            ]
        );
    }

    /// s-736: hierarchy slots + per-slot Kind partitions cover the flattened list.
    #[test]
    fn s736_procedural_box_hierarchy_slots_and_kinds() {
        use alchemy_shared_sim::ComponentKind;
        assert_eq!(
            PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES,
            &["box", "assets", "view", "mesh", "material", "render"]
        );
        assert_eq!(
            PROCEDURAL_BOX_ROOT_KINDS,
            &[ComponentKind::ObjectRoot, ComponentKind::Grabbable]
        );
        assert_eq!(PROCEDURAL_BOX_MESH_KINDS, &[ComponentKind::BoxMesh]);
        assert_eq!(PROCEDURAL_BOX_MATERIAL_KINDS, &[ComponentKind::Material]);
        assert_eq!(
            PROCEDURAL_BOX_RENDER_KINDS,
            &[ComponentKind::MeshRenderer, ComponentKind::BoxCollider]
        );
        let mut flat = Vec::new();
        flat.extend_from_slice(PROCEDURAL_BOX_ROOT_KINDS);
        flat.extend_from_slice(PROCEDURAL_BOX_MESH_KINDS);
        flat.extend_from_slice(PROCEDURAL_BOX_MATERIAL_KINDS);
        flat.extend_from_slice(PROCEDURAL_BOX_RENDER_KINDS);
        assert_eq!(flat.as_slice(), PROCEDURAL_BOX_ATTACH_KINDS);
        // s-788: Create Box macro must NOT attach RigidBody so freshly spawned boxes stay
        // airborne and can be placed freely in space until a user explicitly adds RigidBody.
        assert!(
            !PROCEDURAL_BOX_ATTACH_KINDS.contains(&ComponentKind::RigidBody),
            "Create Box macro must keep RigidBody unattached by default (s-788)"
        );
    }

    /// s-736: empty-child Create payloads wire the parent links of the target tree.
    #[test]
    fn s736_procedural_box_empty_child_parents() {
        let xyz = [1.0, 2.0, 3.0];
        let assets = procedural_box_empty_child(10, "assets", xyz);
        assert_eq!(assets.parent_entity_id, 10);
        assert_eq!(assets.name, "assets");
        assert_eq!(
            assets.primitive_kind,
            alchemy_protocol::primitive_kind::EMPTY
        );
        let view = procedural_box_empty_child(10, "view", xyz);
        assert_eq!(view.parent_entity_id, 10);
        let mesh = procedural_box_empty_child(20, "mesh", xyz);
        assert_eq!(mesh.parent_entity_id, 20);
        let material = procedural_box_empty_child(20, "material", xyz);
        assert_eq!(material.parent_entity_id, 20);
        let render = procedural_box_empty_child(30, "render", xyz);
        assert_eq!(render.parent_entity_id, 30);
        // Await state carries mesh entity through Material → Render finalize.
        let await_mat = ProceduralBoxMacroAwait::Material {
            box_eid: 10,
            assets_eid: 20,
            view_eid: 30,
            mesh_eid: 40,
            spawn_xyz: xyz,
        };
        if let ProceduralBoxMacroAwait::Material {
            box_eid,
            mesh_eid,
            spawn_xyz,
            ..
        } = await_mat
        {
            let await_render = ProceduralBoxMacroAwait::Render {
                box_eid,
                mesh_eid,
                material_eid: 50,
                spawn_xyz,
            };
            match await_render {
                ProceduralBoxMacroAwait::Render {
                    box_eid: 10,
                    mesh_eid: 40,
                    material_eid: 50,
                    ..
                } => {}
                other => panic!("unexpected await: {other:?}"),
            }
        } else {
            panic!("expected Material await");
        }
    }

    /// s-736: FSM next-Create parents match the target tree (view under box, mesh/material under assets, render under view).
    #[test]
    fn s736_procedural_box_macro_next_child_parents() {
        let xyz = [0.0, 1.2, -1.5];
        assert_eq!(
            procedural_box_macro_next_child(&ProceduralBoxMacroAwait::BoxRoot, 10),
            Some((10, "assets"))
        );
        assert_eq!(
            procedural_box_macro_next_child(
                &ProceduralBoxMacroAwait::Assets {
                    box_eid: 10,
                    spawn_xyz: xyz,
                },
                20
            ),
            Some((10, "view"))
        );
        assert_eq!(
            procedural_box_macro_next_child(
                &ProceduralBoxMacroAwait::View {
                    box_eid: 10,
                    assets_eid: 20,
                    spawn_xyz: xyz,
                },
                30
            ),
            Some((20, "mesh"))
        );
        assert_eq!(
            procedural_box_macro_next_child(
                &ProceduralBoxMacroAwait::Mesh {
                    box_eid: 10,
                    assets_eid: 20,
                    view_eid: 30,
                    spawn_xyz: xyz,
                },
                40
            ),
            Some((20, "material"))
        );
        assert_eq!(
            procedural_box_macro_next_child(
                &ProceduralBoxMacroAwait::Material {
                    box_eid: 10,
                    assets_eid: 20,
                    view_eid: 30,
                    mesh_eid: 40,
                    spawn_xyz: xyz,
                },
                50
            ),
            Some((30, "render"))
        );
        assert_eq!(
            procedural_box_macro_next_child(
                &ProceduralBoxMacroAwait::Render {
                    box_eid: 10,
                    mesh_eid: 40,
                    material_eid: 50,
                    spawn_xyz: xyz,
                },
                60
            ),
            None
        );
    }

    /// s-736: finalize plan wires owners + MeshRenderer refs and stays under rate/batch caps.
    #[test]
    fn s736_procedural_box_finalize_op_budget() {
        use alchemy_protocol::edit_field_id;
        use alchemy_protocol::edit_op::Op;
        let mut next_cid = 100u64;
        let (attaches, ops) = procedural_box_finalize_plan(10, 40, 50, 60, || {
            next_cid += 1;
            Ok(next_cid)
        })
        .expect("finalize plan");
        assert_eq!(attaches.len(), 6);
        assert_eq!(
            attaches
                .iter()
                .map(|a| (a.owner, a.kind))
                .collect::<Vec<_>>(),
            vec![
                (10, ComponentKind::ObjectRoot),
                (10, ComponentKind::Grabbable),
                (40, ComponentKind::BoxMesh),
                (50, ComponentKind::Material),
                (60, ComponentKind::MeshRenderer),
                (60, ComponentKind::BoxCollider),
            ]
        );
        assert_eq!(ops.len(), 8);
        assert!(ops.len() <= alchemy_protocol::MAX_EDIT_BATCH_OPS);
        let mesh_cid = attaches
            .iter()
            .find(|a| a.kind == ComponentKind::BoxMesh)
            .map(|a| a.component_id)
            .unwrap();
        let mat_cid = attaches
            .iter()
            .find(|a| a.kind == ComponentKind::Material)
            .map(|a| a.component_id)
            .unwrap();
        let renderer_cid = attaches
            .iter()
            .find(|a| a.kind == ComponentKind::MeshRenderer)
            .map(|a| a.component_id)
            .unwrap();
        let setfields: Vec<_> = ops
            .iter()
            .filter_map(|op| match op.op.as_ref() {
                Some(Op::SetField(f)) => Some(f),
                _ => None,
            })
            .collect();
        assert_eq!(setfields.len(), 2);
        assert!(setfields
            .iter()
            .all(|f| f.entity_id == 60 && f.component_id == renderer_cid));
        assert_eq!(setfields[0].field_id, edit_field_id::MESH_RENDERER_MESH);
        assert_eq!(setfields[1].field_id, edit_field_id::MESH_RENDERER_MATERIAL);
        let mesh_bytes = validate_and_encode_client_field(
            edit_field_id::MESH_RENDERER_MESH,
            &PropValue::ComponentRef(mesh_cid),
            &[],
        )
        .unwrap();
        let mat_bytes = validate_and_encode_client_field(
            edit_field_id::MESH_RENDERER_MATERIAL,
            &PropValue::ComponentRef(mat_cid),
            &[],
        )
        .unwrap();
        assert_eq!(setfields[0].value, mesh_bytes);
        assert_eq!(setfields[1].value, mat_bytes);
        // Create chain (6) + finalize batch (1) stays under SharedControlRate 8/10s.
        assert!(PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES.len() + 1 <= 8);
    }
}
