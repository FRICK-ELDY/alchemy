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
use crate::pending_edits::PendingEditOp;
use crate::scene::SharedState;
use crate::spatial_lens::extract::{pos_field_id_for_axis, InspectorScrub};
use alchemy_shared_sim::{lookup_field_spec, ComponentKind, PropValue};

#[cfg(test)]
use crate::intent_session::IntentSession;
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
        &mut crate::intent_session::IntentSession,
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
        crate::spatial_lens::undo_stack::UndoFlightKind,
        crate::spatial_lens::undo_stack::UndoRecord,
    )>,
    build_proposal: F,
) -> Result<u64>
where
    F: FnOnce(
        &mut crate::intent_session::IntentSession,
        &str,
        u64,
    ) -> alchemy_protocol::EditProposal,
{
    let rollback_flight = |flight: Option<(
        crate::spatial_lens::undo_stack::UndoFlightKind,
        crate::spatial_lens::undo_stack::UndoRecord,
    )>| {
        if let Some((kind, rec)) = flight {
            let mut stack = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
            match kind {
                crate::spatial_lens::undo_stack::UndoFlightKind::Undo => stack.push_undo(rec),
                crate::spatial_lens::undo_stack::UndoFlightKind::Redo => stack.push_redo(rec),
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
#[allow(dead_code)] // Wired from Inspector UI actions in S7.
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
#[allow(dead_code)] // Wired from Inspector UI actions in S7.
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
    let is_component_field = [ComponentKind::Material, ComponentKind::Light]
        .iter()
        .any(|&kind| {
            alchemy_shared_sim::ComponentSpec::lookup(kind)
                .field(field_id)
                .is_some()
        });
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
    kind: crate::spatial_lens::undo_stack::UndoFlightKind,
    rec: crate::spatial_lens::undo_stack::UndoRecord,
) {
    let mut stack = shared.undo_stack.lock().unwrap_or_else(|e| e.into_inner());
    match kind {
        crate::spatial_lens::undo_stack::UndoFlightKind::Undo => stack.push_undo(rec),
        crate::spatial_lens::undo_stack::UndoFlightKind::Redo => stack.push_redo(rec),
    }
}

fn publish_undo_or_redo_step(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    kind: crate::spatial_lens::undo_stack::UndoFlightKind,
    rec: crate::spatial_lens::undo_stack::UndoRecord,
    plan: crate::spatial_lens::undo_stack::UndoDispatchPlan,
) -> Result<()> {
    use crate::spatial_lens::undo_stack::{UndoDispatchPlan, UndoStepValue};
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::{
        EditAttachComponent, EditDespawn, EditOp, EditSetComponentEnabled, EditSetField,
    };

    match plan {
        UndoDispatchPlan::SetFields(ops) => {
            let mut wire_fields = Vec::with_capacity(ops.len());
            let mut pending_ops = Vec::with_capacity(ops.len());
            for step in ops {
                let expected_vec = step.expected_hash.to_vec();
                let bytes = match step.value {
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
                        pending_ops.push(if step.component_id > 0 {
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
                        });
                        b
                    }
                    UndoStepValue::PosF64(v) | UndoStepValue::ScaleF64(v) => {
                        alchemy_protocol::encode_f64(v).to_vec()
                    }
                    UndoStepValue::RotQuatF64(q) => alchemy_protocol::encode_quat_f64(q).to_vec(),
                };
                wire_fields.push(EditSetField {
                    entity_id: step.entity_id,
                    field_id: step.field_id,
                    value: bytes,
                    expected_value_hash: expected_vec,
                    component_id: step.component_id,
                });
            }
            if wire_fields.is_empty() {
                return Ok(());
            }
            publish_signed_edit_inner(
                shared,
                zenoh,
                pending_ops,
                Some((kind, rec)),
                |intent, room_id, base_rev| {
                    intent.sign_edit_set_fields(room_id, base_rev, wire_fields)
                },
            )
            .map(|_| ())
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
                    child_entity_id,
                    new_parent_entity_id,
                    expected_parent_entity_id,
                )
            },
        )
        .map(|_| ()),
        UndoDispatchPlan::DespawnMany(entity_ids) => {
            if entity_ids.is_empty() {
                return Ok(());
            }
            let max_ops = alchemy_protocol::MAX_EDIT_BATCH_OPS;
            let chunks: Vec<&[u32]> = entity_ids.chunks(max_ops).collect();
            let last_idx = chunks.len().saturating_sub(1);
            let mut in_flight_slot = Some((kind, rec));
            for (idx, chunk) in chunks.into_iter().enumerate() {
                let track = if idx == last_idx {
                    in_flight_slot.take()
                } else {
                    None
                };
                if chunk.len() == 1 {
                    let eid = chunk[0];
                    publish_signed_edit_inner(
                        shared,
                        zenoh,
                        Vec::new(),
                        track,
                        |intent, room_id, base_rev| {
                            intent.sign_edit_despawn(room_id, base_rev, eid)
                        },
                    )?;
                } else {
                    let ops: Vec<EditOp> = chunk
                        .iter()
                        .map(|&entity_id| EditOp {
                            op: Some(Op::Despawn(EditDespawn { entity_id })),
                        })
                        .collect();
                    publish_signed_edit_inner(
                        shared,
                        zenoh,
                        Vec::new(),
                        track,
                        |intent, room_id, base_rev| intent.sign_edit_batch(room_id, base_rev, ops),
                    )?;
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
    use crate::spatial_lens::undo_stack::UndoFlightKind;
    let popped = shared
        .undo_stack
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_undo();
    let Some((rec, plan)) = popped else {
        return Ok("Nothing to Undo");
    };
    publish_undo_or_redo_step(shared, zenoh, UndoFlightKind::Undo, rec, plan)?;
    Ok("Undo sent")
}

/// Dispatch one collaborative Redo (32-byte CAS field/transform or structural op; S9 / S13).
pub fn publish_redo(shared: &SharedState, zenoh: &zenoh::Session) -> Result<&'static str> {
    use crate::spatial_lens::undo_stack::UndoFlightKind;
    let popped = shared
        .undo_stack
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_redo();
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

/// Sign + put `EditCreateNode` on `…/edit` and register pending Undo tracking (S13).
pub fn publish_create_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    op: alchemy_protocol::EditCreateNode,
) -> Result<u64> {
    let spec_clone = op.clone();
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_create_node(room_id, base_rev, op),
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.note_pending_create_node(op_id, spec_clone);
    }
    Ok(op_id)
}

/// Sign + put `EditDespawn` (Trash move) and record Undo step (S13).
pub fn publish_despawn_node(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    entity_id: u32,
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
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_despawn(entity_id, prev_parent);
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
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| {
            intent.sign_edit_reparent(
                room_id,
                base_rev,
                child_entity_id,
                new_parent_entity_id,
                expected_parent,
            )
        },
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_reparent(child_entity_id, expected_parent, new_parent_entity_id);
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
    let op_id = publish_signed_edit_inner(
        shared,
        zenoh,
        Vec::new(),
        None,
        |intent, room_id, base_rev| intent.sign_edit_set_fields(room_id, base_rev, fields),
    )?;
    if let Ok(mut stack) = shared.undo_stack.lock() {
        stack.record_scale_axes(entity_id, entries);
    }
    Ok(op_id)
}

/// Sign + put an atomic multi-op `EditProposal` batch on `…/edit` (S13).
#[allow(dead_code)]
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

/// Sign + put node-level `EditSetField` (`component_id == 0`) on `…/edit` and record
/// [`PendingEditOp::SetNodeField`] (S6).
#[allow(dead_code)] // Wired from Inspector UI actions in S7.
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
}
