//! Undo / Redo dispatch plan construction for [`UndoStack`].

use alchemy_protocol::{edit_field_id, field_value_hash};
use alchemy_shared_sim::lookup_field_spec;

use super::record::{
    allocate_undo_component_id, UndoDispatchPlan, UndoRecord, UndoStack, UndoStepOp, UndoStepValue,
};

impl UndoStack {
    /// Pop the latest edit step for Undo and compute `(record, dispatch_plan)` (S9 / S13).
    pub fn pop_undo(&mut self) -> Option<(UndoRecord, UndoDispatchPlan)> {
        let mut rec = self.undo.pop()?;
        let plan = match &mut rec {
            UndoRecord::Field(ch) => {
                let spec = lookup_field_spec(ch.field_id)?;
                let restore_val = ch.before.clone().unwrap_or_else(|| (spec.default_value)());
                UndoDispatchPlan::SetFields(vec![UndoStepOp {
                    entity_id: ch.entity_id,
                    component_id: ch.component_id,
                    field_id: ch.field_id,
                    value: UndoStepValue::Prop(restore_val),
                    expected_hash: ch.after_hash,
                }])
            }
            UndoRecord::PosAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::PosF64(a.before),
                        expected_hash: a.after_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Rot {
                entity_id,
                before,
                after_hash,
                ..
            } => UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: *entity_id,
                component_id: 0,
                field_id: edit_field_id::ROT_QUAT,
                value: UndoStepValue::RotQuatF64(*before),
                expected_hash: *after_hash,
            }]),
            UndoRecord::ScaleAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::ScaleF64(a.before),
                        expected_hash: a.after_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Reparent {
                child_entity_id,
                prev_parent_entity_id,
                new_parent_entity_id,
            } => UndoDispatchPlan::Reparent {
                child_entity_id: *child_entity_id,
                expected_parent_entity_id: *new_parent_entity_id,
                new_parent_entity_id: *prev_parent_entity_id,
            },
            UndoRecord::AttachComponent { component_id, .. } => UndoDispatchPlan::DetachComponent {
                component_id: *component_id,
            },
            UndoRecord::DetachComponent {
                entity_id,
                component_id,
                kind,
                enabled,
                properties,
            } => {
                // Detached component_id is tombstoned in SceneStore; allocate a fresh id on Undo
                // and update the record so Redo detaches the newly attached component.
                let new_id = allocate_undo_component_id(self.local_actor_id);
                *component_id = new_id;
                UndoDispatchPlan::AttachComponentWithState {
                    entity_id: *entity_id,
                    component_id: new_id,
                    kind: *kind,
                    enabled: *enabled,
                    properties: properties.clone(),
                }
            }
            UndoRecord::Despawn {
                entity_id,
                prev_parent_entity_id,
            } => UndoDispatchPlan::RestoreFromTrash {
                entity_id: *entity_id,
                restore_parent_entity_id: *prev_parent_entity_id,
            },
            UndoRecord::Duplicate {
                created_entity_ids, ..
            } => UndoDispatchPlan::DespawnMany(created_entity_ids.clone()),
            UndoRecord::CreateNode { entity_id, .. } => {
                UndoDispatchPlan::DespawnMany(vec![*entity_id])
            }
            UndoRecord::TransformBatch(pairs) => UndoDispatchPlan::SetFields(
                pairs
                    .iter()
                    .map(|p| UndoStepOp {
                        entity_id: p.entity_id,
                        component_id: 0,
                        field_id: p.field_id,
                        value: p.before.clone(),
                        expected_hash: p.after_hash,
                    })
                    .collect(),
            ),
            UndoRecord::MultiDespawn(items) => {
                UndoDispatchPlan::RestoreManyFromTrash(items.clone())
            }
        };
        Some((rec, plan))
    }

    /// Pop the latest undone edit step for Redo and compute `(record, dispatch_plan)` (S9 / S13).
    pub fn pop_redo(&mut self) -> Option<(UndoRecord, UndoDispatchPlan)> {
        let mut rec = self.redo.pop()?;
        let plan = match &mut rec {
            UndoRecord::Field(ch) => {
                let expected_hash = if ch.before.is_some() {
                    ch.before_hash
                } else if let Some(spec) = lookup_field_spec(ch.field_id) {
                    let def = (spec.default_value)();
                    spec.encode(&def)
                        .map(|b| field_value_hash(&b))
                        .unwrap_or(ch.before_hash)
                } else {
                    ch.before_hash
                };
                UndoDispatchPlan::SetFields(vec![UndoStepOp {
                    entity_id: ch.entity_id,
                    component_id: ch.component_id,
                    field_id: ch.field_id,
                    value: UndoStepValue::Prop(ch.after.clone()),
                    expected_hash,
                }])
            }
            UndoRecord::PosAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::PosF64(a.after),
                        expected_hash: a.before_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Rot {
                entity_id,
                after,
                before_hash,
                ..
            } => UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: *entity_id,
                component_id: 0,
                field_id: edit_field_id::ROT_QUAT,
                value: UndoStepValue::RotQuatF64(*after),
                expected_hash: *before_hash,
            }]),
            UndoRecord::ScaleAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::ScaleF64(a.after),
                        expected_hash: a.before_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Reparent {
                child_entity_id,
                prev_parent_entity_id,
                new_parent_entity_id,
            } => UndoDispatchPlan::Reparent {
                child_entity_id: *child_entity_id,
                expected_parent_entity_id: *prev_parent_entity_id,
                new_parent_entity_id: *new_parent_entity_id,
            },
            UndoRecord::AttachComponent {
                entity_id,
                component_id,
                kind,
            } => {
                // Previous component_id was tombstoned by Undo's Detach; allocate a fresh id.
                let new_id = allocate_undo_component_id(self.local_actor_id);
                *component_id = new_id;
                UndoDispatchPlan::AttachComponentWithState {
                    entity_id: *entity_id,
                    component_id: new_id,
                    kind: *kind,
                    enabled: true,
                    properties: Vec::new(),
                }
            }
            UndoRecord::DetachComponent { component_id, .. } => UndoDispatchPlan::DetachComponent {
                component_id: *component_id,
            },
            UndoRecord::Despawn { entity_id, .. } => {
                UndoDispatchPlan::DespawnMany(vec![*entity_id])
            }
            UndoRecord::Duplicate {
                source_entity_id,
                offset_xyz,
                ..
            } => UndoDispatchPlan::Duplicate {
                source_entity_id: *source_entity_id,
                offset_xyz: *offset_xyz,
            },
            UndoRecord::CreateNode {
                entity_id,
                parent_entity_id,
                ..
            } => UndoDispatchPlan::RestoreFromTrash {
                entity_id: *entity_id,
                restore_parent_entity_id: *parent_entity_id,
            },
            UndoRecord::TransformBatch(pairs) => UndoDispatchPlan::SetFields(
                pairs
                    .iter()
                    .map(|p| UndoStepOp {
                        entity_id: p.entity_id,
                        component_id: 0,
                        field_id: p.field_id,
                        value: p.after.clone(),
                        expected_hash: p.before_hash,
                    })
                    .collect(),
            ),
            UndoRecord::MultiDespawn(items) => {
                UndoDispatchPlan::DespawnMany(items.iter().map(|&(id, _)| id).collect())
            }
        };
        Some((rec, plan))
    }
}
