//! Collaborative Undo / Redo dispatch over signed `…/edit` proposals (S9 / S13 / S14).
//!
//! Guarantees: restores popped `UndoRecord` onto its stack on encoding or send failure, and
//! chunks multi-entity field sets without splitting an entity across batches.
//! Non-guarantees: Undo stack recording during forward edits (done by each publisher).

use alchemy_client_core::pending_edits::PendingEditOp;
use anyhow::Result;

use super::gizmo_commit::chunk_set_field_pairs_by_entity;
use super::signing::{publish_signed_edit_inner, validate_and_encode_client_field};
use crate::scene::SharedState;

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
