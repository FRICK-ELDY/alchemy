//! Recording and discarding field, transform, and structural edit steps on [`UndoStack`].

use alchemy_protocol::{
    edit_field_id, field_value_hash, hash_f64, hash_quat_f64, EditCreateNode, UNSET_FIELD_HASH,
};
use alchemy_shared_sim::{lookup_field_spec, ComponentKind, PropValue};

use super::record::{UndoFieldChange, UndoPosAxis, UndoRecord, UndoStack, UndoTransformPair};

impl UndoStack {
    /// Record a completed single-field Inspector edit. Clears the Redo stack.
    ///
    /// Returns `false` if `field_id` has no `FieldSpec`, encoding fails, or `before == Some(after)`.
    pub fn record(
        &mut self,
        entity_id: u32,
        component_id: u64,
        field_id: u32,
        before: Option<PropValue>,
        after: PropValue,
    ) -> bool {
        if before.as_ref() == Some(&after) {
            return false;
        }
        let Some(spec) = lookup_field_spec(field_id) else {
            return false;
        };
        let Some(after_bytes) = spec.encode(&after) else {
            return false;
        };
        let after_hash = field_value_hash(&after_bytes);
        let before_hash = match &before {
            Some(v) => {
                let Some(bytes) = spec.encode(v) else {
                    return false;
                };
                field_value_hash(&bytes)
            }
            None => UNSET_FIELD_HASH,
        };
        self.push_undo_new(UndoRecord::Field(UndoFieldChange {
            entity_id,
            component_id,
            field_id,
            before,
            after,
            before_hash,
            after_hash,
        }));
        true
    }

    /// Record a completed Grab-release `POS_{X,Y,Z}` move as one atomic Undo step.
    ///
    /// Expects `(field_id, before_f64, after_f64)` entries. Skips non-finite or unchanged axes.
    pub fn record_pos_axes(&mut self, entity_id: u32, entries: &[(u32, f64, f64)]) -> bool {
        if entity_id == 0 {
            return false;
        }
        let mut axes = Vec::with_capacity(entries.len());
        for &(field_id, before, after) in entries {
            if !matches!(
                field_id,
                edit_field_id::POS_X | edit_field_id::POS_Y | edit_field_id::POS_Z
            ) {
                return false;
            }
            if !before.is_finite() || !after.is_finite() || before == after {
                continue;
            }
            axes.push(UndoPosAxis {
                field_id,
                before,
                after,
                before_hash: hash_f64(before),
                after_hash: hash_f64(after),
            });
        }
        if axes.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::PosAxes { entity_id, axes });
        true
    }

    /// Record a rotation (`ROT_QUAT`) commit with 32-byte CAS hashes (S13).
    ///
    /// Values are quantized through `f32 -> f64` to match `PhysicsWorld`'s `f32` rotation storage.
    pub fn record_rot(&mut self, entity_id: u32, before: [f64; 4], after: [f64; 4]) -> bool {
        if entity_id == 0
            || !before.iter().all(|v| v.is_finite())
            || !after.iter().all(|v| v.is_finite())
        {
            return false;
        }
        let before = before.map(|v| f64::from(v as f32));
        let after = after.map(|v| f64::from(v as f32));
        if before == after {
            return false;
        }
        self.push_undo_new(UndoRecord::Rot {
            entity_id,
            before,
            after,
            before_hash: hash_quat_f64(before),
            after_hash: hash_quat_f64(after),
        });
        true
    }

    /// Record `SCALE_{X,Y,Z}` axis changes with 32-byte CAS hashes (S13).
    ///
    /// Values are quantized through `f32 -> f64` to match `PhysicsWorld`'s `f32` scale storage.
    pub fn record_scale_axes(&mut self, entity_id: u32, entries: &[(u32, f64, f64)]) -> bool {
        if entity_id == 0 {
            return false;
        }
        let mut axes = Vec::with_capacity(entries.len());
        for &(field_id, before, after) in entries {
            if !alchemy_protocol::is_scale_field_id(field_id) {
                return false;
            }
            if !before.is_finite() || !after.is_finite() || before <= 0.0 || after <= 0.0 {
                continue;
            }
            let before = f64::from(before as f32);
            let after = f64::from(after as f32);
            if before <= 0.0 || after <= 0.0 || before == after {
                continue;
            }
            axes.push(UndoPosAxis {
                field_id,
                before,
                after,
                before_hash: hash_f64(before),
                after_hash: hash_f64(after),
            });
        }
        if axes.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::ScaleAxes { entity_id, axes });
        true
    }

    /// Record a structural Reparent (S13).
    pub fn record_reparent(
        &mut self,
        child_entity_id: u32,
        prev_parent_entity_id: u32,
        new_parent_entity_id: u32,
    ) -> bool {
        if child_entity_id == 0 || prev_parent_entity_id == new_parent_entity_id {
            return false;
        }
        self.push_undo_new(UndoRecord::Reparent {
            child_entity_id,
            prev_parent_entity_id,
            new_parent_entity_id,
        });
        true
    }

    /// Drop a Reparent that moves `child` under `new_parent` (any depth · s-717).
    pub fn discard_reparent_record(
        &mut self,
        child_entity_id: u32,
        new_parent_entity_id: u32,
    ) -> bool {
        if let Some(idx) = self.undo.iter().rposition(|r| {
            matches!(
                r,
                UndoRecord::Reparent {
                    child_entity_id: c,
                    new_parent_entity_id: p,
                    ..
                } if *c == child_entity_id && *p == new_parent_entity_id
            )
        }) {
            self.undo.remove(idx);
            true
        } else {
            false
        }
    }

    /// Remove a CreateNode record for `entity_id` from the undo stack (any depth · s-717).
    pub fn discard_create_node_record(&mut self, entity_id: u32) -> bool {
        if let Some(idx) = self.undo.iter().rposition(
            |r| matches!(r, UndoRecord::CreateNode { entity_id: e, .. } if *e == entity_id),
        ) {
            self.undo.remove(idx);
            true
        } else {
            false
        }
    }

    /// Record a structural AttachComponent (S13).
    pub fn record_attach_component(
        &mut self,
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
    ) -> bool {
        if entity_id == 0 || component_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::AttachComponent {
            entity_id,
            component_id,
            kind,
        });
        true
    }

    /// Record a structural DetachComponent with its prior enabled state & properties (S13).
    pub fn record_detach_component(
        &mut self,
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
        enabled: bool,
        properties: Vec<(u32, PropValue)>,
    ) -> bool {
        if entity_id == 0 || component_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::DetachComponent {
            entity_id,
            component_id,
            kind,
            enabled,
            properties,
        });
        true
    }

    /// Record a Despawn (Trash move) for Undo restore (S13).
    pub fn record_despawn(&mut self, entity_id: u32, prev_parent_entity_id: u32) -> bool {
        if entity_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::Despawn {
            entity_id,
            prev_parent_entity_id,
        });
        true
    }

    /// Record a single-step multi-entity / multi-field transform batch (3D Gizmo / two-hand · S14).
    pub fn record_transform_batch(&mut self, pairs: Vec<UndoTransformPair>) -> bool {
        if pairs.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::TransformBatch(pairs));
        true
    }

    /// Record a single-step multi-entity Despawn batch for Undo restore (S14).
    pub fn record_multi_despawn(&mut self, items: Vec<(u32, u32)>) -> bool {
        let valid: Vec<(u32, u32)> = items.into_iter().filter(|&(id, _)| id != 0).collect();
        if valid.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::MultiDespawn(valid));
        true
    }

    /// Record a confirmed Duplicate (entity_ids should be ordered children-before-parent; S13).
    pub fn record_duplicate(
        &mut self,
        source_entity_id: u32,
        offset_xyz: [f64; 3],
        created_entity_ids: Vec<u32>,
    ) -> bool {
        if source_entity_id == 0 || created_entity_ids.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::Duplicate {
            source_entity_id,
            offset_xyz,
            created_entity_ids,
        });
        true
    }

    /// Record a confirmed CreateNode (S13).
    pub fn record_create_node(&mut self, entity_id: u32, spec: EditCreateNode) -> bool {
        if entity_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::CreateNode {
            entity_id,
            parent_entity_id: spec.parent_entity_id,
            spec,
        });
        true
    }
}
