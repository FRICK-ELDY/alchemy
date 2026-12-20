//! Component-level CRDT mutations (Attach / Detach / Enabled / SetProperty) on [`SceneStore`].

use std::collections::HashMap;

use super::super::registry::{ComponentKind, ComponentRole};
use super::super::{ComponentId, EntityId, OpTimestamp, PropValue};
use super::state::{
    node_is_live, valid_spawn_id, ApplyOutcome, ComponentRecord, LwwValue, SceneStore,
};

impl SceneStore {
    fn canvas_referenced_box_collider_owner(&self, canvas_id: ComponentId) -> Option<EntityId> {
        let Some(PropValue::ComponentRef(target_cid)) = self.component_property(
            canvas_id,
            alchemy_protocol::edit_field_id::UI_CANVAS_COLLIDER,
        ) else {
            return None;
        };
        if *target_cid == 0 {
            return None;
        }
        let target = self.components.get(target_cid)?;
        (target.attached
            && target.kind == ComponentKind::BoxCollider
            && node_is_live(&self.nodes, target.owner))
        .then_some(target.owner)
    }

    pub(super) fn apply_attach_component(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        owner: EntityId,
        kind: ComponentKind,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 || !valid_spawn_id(owner) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !self.is_live(owner) {
            return ApplyOutcome::RejectedMissing;
        }
        if let Some(existing) = self.components.get(&component_id) {
            // ComponentId is globally unique and never reused after Detach.
            if !existing.attached || existing.owner != owner || existing.kind != kind {
                return ApplyOutcome::RejectedInvalidId;
            }
            return ApplyOutcome::RejectedStale;
        }

        let (before_att, before_en) = if enqueue_patches {
            (
                self.summary_attached_bits(owner),
                self.summary_enabled_bits(owner),
            )
        } else {
            (0, 0)
        };

        let record = ComponentRecord {
            id: component_id,
            owner,
            kind,
            attached: true,
            attach_ts: ts,
            enabled: true,
            enabled_ts: ts,
            props: HashMap::new(),
        };
        self.components.insert(component_id, record);
        self.kind_index_insert(kind, component_id);
        if let Some(node) = self.nodes.get_mut(owner) {
            node.component_ids.push(component_id);
        }
        if enqueue_patches {
            self.enqueue_summary_bit_diff(owner, before_att, before_en);
            if matches!(kind.role(), ComponentRole::Mesh | ComponentRole::Collider) {
                self.enqueue_procedural_bounds_projection(owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    pub(super) fn apply_detach_component(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        let (owner, kind) = {
            let Some(record) = self.components.get(&component_id) else {
                return ApplyOutcome::RejectedMissing;
            };
            if !record.attached || !node_is_live(&self.nodes, record.owner) {
                return ApplyOutcome::RejectedMissing;
            }
            if ts <= record.attach_ts {
                return ApplyOutcome::RejectedStale;
            }
            (record.owner, record.kind)
        };
        let (before_att, before_en) = if enqueue_patches {
            (
                self.summary_attached_bits(owner),
                self.summary_enabled_bits(owner),
            )
        } else {
            (0, 0)
        };
        let prev_driven_owner = (enqueue_patches && kind == ComponentKind::Canvas)
            .then(|| self.canvas_referenced_box_collider_owner(component_id))
            .flatten();
        if let Some(record) = self.components.get_mut(&component_id) {
            record.attached = false;
            record.attach_ts = ts;
        }
        self.kind_index_remove(kind, component_id);
        if enqueue_patches {
            self.enqueue_summary_bit_diff(owner, before_att, before_en);
            if matches!(kind.role(), ComponentRole::Mesh | ComponentRole::Collider) {
                self.enqueue_procedural_bounds_projection(owner);
            }
            if let Some(target_owner) = prev_driven_owner {
                self.enqueue_procedural_bounds_projection(target_owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    pub(super) fn apply_set_component_enabled(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        enabled: bool,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        let owner = {
            let Some(record) = self.components.get(&component_id) else {
                return ApplyOutcome::RejectedMissing;
            };
            if !record.attached || !node_is_live(&self.nodes, record.owner) {
                return ApplyOutcome::RejectedMissing;
            }
            if ts <= record.enabled_ts {
                return ApplyOutcome::RejectedStale;
            }
            record.owner
        };
        let (before_att, before_en) = if enqueue_patches {
            (
                self.summary_attached_bits(owner),
                self.summary_enabled_bits(owner),
            )
        } else {
            (0, 0)
        };
        let kind = self.components.get(&component_id).map(|c| c.kind);
        let driven_owner = (enqueue_patches && kind == Some(ComponentKind::Canvas))
            .then(|| self.canvas_referenced_box_collider_owner(component_id))
            .flatten();
        if let Some(record) = self.components.get_mut(&component_id) {
            record.enabled = enabled;
            record.enabled_ts = ts;
        }
        if enqueue_patches {
            self.enqueue_summary_bit_diff(owner, before_att, before_en);
            if kind
                .is_some_and(|k| matches!(k.role(), ComponentRole::Mesh | ComponentRole::Collider))
            {
                self.enqueue_procedural_bounds_projection(owner);
            }
            if let Some(target_owner) = driven_owner {
                self.enqueue_procedural_bounds_projection(target_owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    pub(super) fn apply_set_component_property(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        prop_key: u32,
        value: PropValue,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        let (owner, kind) = {
            let Some(record) = self.components.get(&component_id) else {
                return ApplyOutcome::RejectedMissing;
            };
            if !record.attached || !node_is_live(&self.nodes, record.owner) {
                return ApplyOutcome::RejectedMissing;
            }
            if let Some(prev) = record.props.get(&prop_key) {
                if ts <= prev.ts {
                    return ApplyOutcome::RejectedStale;
                }
            }
            (record.owner, record.kind)
        };
        let track_bounds =
            enqueue_patches && matches!(kind.role(), ComponentRole::Mesh | ComponentRole::Collider);
        let before_bounds = track_bounds.then(|| {
            super::super::projection::entity_procedural_bounds_with_offset_projection(self, owner)
        });
        let track_canvas_drive = enqueue_patches
            && kind == ComponentKind::Canvas
            && matches!(
                prop_key,
                alchemy_protocol::edit_field_id::UI_CANVAS_WIDTH_M
                    | alchemy_protocol::edit_field_id::UI_CANVAS_HEIGHT_M
                    | alchemy_protocol::edit_field_id::UI_CANVAS_COLLIDER
            );
        let prev_driven_owner = track_canvas_drive
            .then(|| self.canvas_referenced_box_collider_owner(component_id))
            .flatten();
        let prev_driven_bounds = prev_driven_owner.map(|target_owner| {
            super::super::projection::entity_procedural_bounds_with_offset_projection(
                self,
                target_owner,
            )
        });
        if let Some(record) = self.components.get_mut(&component_id) {
            record.props.insert(prop_key, LwwValue { ts, value });
        }
        if let Some(before) = before_bounds {
            let after = super::super::projection::entity_procedural_bounds_with_offset_projection(
                self, owner,
            );
            if after != before {
                self.enqueue_procedural_bounds_projection(owner);
            }
        }
        if track_canvas_drive {
            let next_driven_owner = self.canvas_referenced_box_collider_owner(component_id);
            if let Some(prev_owner) = prev_driven_owner {
                let after =
                    super::super::projection::entity_procedural_bounds_with_offset_projection(
                        self, prev_owner,
                    );
                if Some(after) != prev_driven_bounds {
                    self.enqueue_procedural_bounds_projection(prev_owner);
                }
            }
            if let Some(next_owner) = next_driven_owner {
                if Some(next_owner) != prev_driven_owner {
                    self.enqueue_procedural_bounds_projection(next_owner);
                }
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }
}
