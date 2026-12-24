//! CRDT `apply` dispatch and node-level LWW / cycle-checked mutations on [`SceneStore`].

use std::collections::HashMap;

use super::super::registry::{ComponentKind, ComponentRole};
use super::super::trash::is_trash_entity_id;
use super::super::{CrdtOp, EntityId, OpTimestamp, PropValue, SimPatch};
use super::state::{
    entity_as_slot, valid_parent_id, valid_spawn_id, ApplyOutcome, LwwValue, NodeRecord, SceneStore,
};

impl SceneStore {
    /// Apply one host-ordered op. Successful Spawn / Move enqueue [`SimPatch`].
    /// Reject outcomes leave the store unchanged and do **not** enqueue.
    pub fn apply(&mut self, op: CrdtOp) -> ApplyOutcome {
        self.apply_inner(op, true)
    }

    /// Sparse LWW only — **no** [`SimPatch`] enqueue.
    ///
    /// Host LiveEdit facade uses this while FrameBridge owns the dense
    /// Reparent/SetField path. When Arena drain is wired from the ledger SSoT,
    /// switch facade callers to [`Self::apply`] (or drain this queue) so patches
    /// are not double-applied.
    pub fn apply_sparse(&mut self, op: CrdtOp) -> ApplyOutcome {
        self.apply_inner(op, false)
    }

    fn apply_inner(&mut self, op: CrdtOp, enqueue_patches: bool) -> ApplyOutcome {
        let ts = op.timestamp();
        if !ts.within_drift(self.max_lamport) {
            return ApplyOutcome::RejectedClockDrift;
        }
        let (out, affects_logic, affects_projection, affects_shader) = match op {
            CrdtOp::SpawnNode { node, parent, .. } => {
                let affects_shader = parent.is_some_and(|p| self.entity_has_shader_root(p))
                    || self.entity_has_shader_component(node);
                (
                    self.apply_spawn(ts, node, parent, enqueue_patches),
                    true,
                    false,
                    affects_shader,
                )
            }
            CrdtOp::MoveNode {
                node, new_parent, ..
            } => {
                let old_parent = self.parent(node);
                let affects_shader = self.entity_has_shader_component(node)
                    || old_parent.is_some_and(|p| self.entity_has_shader_root(p))
                    || new_parent.is_some_and(|p| self.entity_has_shader_root(p));
                (
                    self.apply_move(ts, node, new_parent, enqueue_patches),
                    true,
                    true,
                    affects_shader,
                )
            }
            CrdtOp::SetProperty {
                node,
                prop_key,
                value,
                ..
            } => {
                let is_node_name = prop_key == alchemy_protocol::edit_field_id::NODE_NAME;
                let is_formula_name = is_node_name
                    && self
                        .entity_components(node)
                        .any(|c| c.kind == ComponentKind::FormulaNode);
                let is_shader_name = is_node_name && self.entity_has_shader_component(node);
                (
                    self.apply_set_property(ts, node, prop_key, value),
                    is_formula_name,
                    false,
                    is_shader_name,
                )
            }
            CrdtOp::AttachComponent {
                component_id,
                owner,
                kind,
                ..
            } => (
                self.apply_attach_component(ts, component_id, owner, kind, enqueue_patches),
                matches!(
                    kind,
                    ComponentKind::Logic
                        | ComponentKind::FormulaRoot
                        | ComponentKind::FormulaNode
                        | ComponentKind::Button
                        | ComponentKind::Checkbox
                        | ComponentKind::Slider
                ),
                kind.role().is_spatial_authoring() || kind == ComponentKind::Canvas,
                matches!(kind, ComponentKind::ShaderRoot | ComponentKind::ShaderNode),
            ),
            CrdtOp::DetachComponent { component_id, .. } => {
                let kind = self.components.get(&component_id).map(|c| c.kind);
                (
                    self.apply_detach_component(ts, component_id, enqueue_patches),
                    matches!(
                        kind,
                        Some(
                            ComponentKind::Logic
                                | ComponentKind::FormulaRoot
                                | ComponentKind::FormulaNode
                                | ComponentKind::Button
                                | ComponentKind::Checkbox
                                | ComponentKind::Slider
                        )
                    ),
                    kind.is_some_and(|k| {
                        k.role().is_spatial_authoring() || k == ComponentKind::Canvas
                    }),
                    matches!(
                        kind,
                        Some(ComponentKind::ShaderRoot | ComponentKind::ShaderNode)
                    ),
                )
            }
            CrdtOp::SetComponentEnabled {
                component_id,
                enabled,
                ..
            } => {
                let kind = self.components.get(&component_id).map(|c| c.kind);
                (
                    self.apply_set_component_enabled(ts, component_id, enabled, enqueue_patches),
                    matches!(
                        kind,
                        Some(
                            ComponentKind::Logic
                                | ComponentKind::FormulaRoot
                                | ComponentKind::FormulaNode
                                | ComponentKind::Button
                                | ComponentKind::Checkbox
                                | ComponentKind::Slider
                        )
                    ),
                    kind.is_some_and(|k| {
                        k.role().is_spatial_authoring() || k == ComponentKind::Canvas
                    }),
                    matches!(
                        kind,
                        Some(ComponentKind::ShaderRoot | ComponentKind::ShaderNode)
                    ),
                )
            }
            CrdtOp::SetComponentProperty {
                component_id,
                prop_key,
                value,
                ..
            } => {
                let kind = self.components.get(&component_id).map(|c| c.kind);
                (
                    self.apply_set_component_property(
                        ts,
                        component_id,
                        prop_key,
                        value,
                        enqueue_patches,
                    ),
                    matches!(
                        kind,
                        Some(
                            ComponentKind::Logic
                                | ComponentKind::FormulaRoot
                                | ComponentKind::FormulaNode
                        )
                    ) || (matches!(kind, Some(ComponentKind::Button))
                        && prop_key == alchemy_protocol::edit_field_id::UI_BUTTON_PULSE)
                        || (matches!(kind, Some(ComponentKind::Checkbox))
                            && prop_key == alchemy_protocol::edit_field_id::CHECKBOX_CHECKED)
                        || (matches!(kind, Some(ComponentKind::Slider))
                            && matches!(
                                prop_key,
                                alchemy_protocol::edit_field_id::SLIDER_VALUE
                                    | alchemy_protocol::edit_field_id::SLIDER_MIN
                                    | alchemy_protocol::edit_field_id::SLIDER_MAX
                                    | alchemy_protocol::edit_field_id::SLIDER_WHOLE_NUMBERS
                            )),
                    kind.is_some_and(|k| {
                        matches!(
                            k.role(),
                            ComponentRole::Mesh
                                | ComponentRole::Collider
                                | ComponentRole::PhysicsBody
                        ) || (k == ComponentKind::Canvas
                            && matches!(
                                prop_key,
                                alchemy_protocol::edit_field_id::UI_CANVAS_WIDTH_M
                                    | alchemy_protocol::edit_field_id::UI_CANVAS_HEIGHT_M
                                    | alchemy_protocol::edit_field_id::UI_CANVAS_COLLIDER
                            ))
                    }),
                    matches!(
                        kind,
                        Some(ComponentKind::ShaderRoot | ComponentKind::ShaderNode)
                    ),
                )
            }
        };
        if out.is_success() {
            if affects_logic {
                self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
            }
            if affects_projection {
                self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
            }
            if affects_shader {
                self.shader_mutation_rev = self.shader_mutation_rev.wrapping_add(1);
            }
        }
        out
    }

    #[inline]
    pub(super) fn entity_has_shader_root(&self, entity_id: EntityId) -> bool {
        self.entity_components(entity_id)
            .any(|c| c.kind == ComponentKind::ShaderRoot)
    }

    #[inline]
    pub(super) fn entity_has_shader_component(&self, entity_id: EntityId) -> bool {
        self.entity_components(entity_id).any(|c| {
            matches!(
                c.kind,
                ComponentKind::ShaderRoot | ComponentKind::ShaderNode
            )
        })
    }

    fn apply_spawn(
        &mut self,
        ts: OpTimestamp,
        node: EntityId,
        parent: Option<EntityId>,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if !valid_spawn_id(node) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if let Some(p) = parent {
            if !valid_parent_id(p) {
                return ApplyOutcome::RejectedInvalidId;
            }
            if p == node {
                return ApplyOutcome::RejectedCycle;
            }
            if !self.nodes.contains(p) || self.is_trashed(p) {
                return ApplyOutcome::RejectedMissing;
            }
        }

        if let Some(existing) = self.nodes.get(node) {
            if self.is_trashed(node) {
                return ApplyOutcome::RejectedMissing;
            }
            if ts <= existing.parent_ts {
                return ApplyOutcome::RejectedStale;
            }
            // Live re-Spawn ≠ regenerate: parent LWW only; props stay.
            // Phase 1b provisional (host resend / newer parent ts); dedicated
            // "already live" hard-error remains optional for a later slice.
            return match self.apply_move(ts, node, parent, enqueue_patches) {
                ApplyOutcome::Applied => ApplyOutcome::AppliedAsReparent,
                other => other,
            };
        }

        self.nodes.insert(
            node,
            NodeRecord {
                parent_ts: ts,
                parent,
                props: HashMap::new(),
                component_ids: Vec::new(),
            },
        );
        self.index_insert_child(parent, node);
        self.note_lamport(ts);
        if enqueue_patches {
            self.patches.push(SimPatch::AllocateSlot {
                slot: entity_as_slot(node),
                parent: parent.map(entity_as_slot),
            });
        }
        ApplyOutcome::Applied
    }

    pub(super) fn apply_move(
        &mut self,
        ts: OpTimestamp,
        node: EntityId,
        new_parent: Option<EntityId>,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if !valid_spawn_id(node) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !self.nodes.contains(node) {
            return ApplyOutcome::RejectedMissing;
        }
        if let Some(p) = new_parent {
            if is_trash_entity_id(p) {
                // Virtual trash parent: no sparse row, no descendant cycle walk.
                if p == node {
                    return ApplyOutcome::RejectedCycle;
                }
            } else {
                if !valid_parent_id(p) {
                    return ApplyOutcome::RejectedInvalidId;
                }
                if !self.nodes.contains(p) {
                    return ApplyOutcome::RejectedMissing;
                }
                // Refuse parenting under a logically deleted node (GC would
                // orphan grandchildren to world root).
                if self.is_trashed(p) {
                    return ApplyOutcome::RejectedMissing;
                }
                match self.cycle_check(node, p) {
                    Ok(()) => {}
                    Err(outcome) => return outcome,
                }
            }
        }

        let old_parent = {
            let Some(record) = self.nodes.get(node) else {
                return ApplyOutcome::RejectedMissing;
            };
            if ts <= record.parent_ts {
                return ApplyOutcome::RejectedStale;
            }
            record.parent
        };
        if let Some(record) = self.nodes.get_mut(node) {
            record.parent_ts = ts;
            record.parent = new_parent;
        }
        self.index_move_child(old_parent, new_parent, node);
        self.note_lamport(ts);
        if enqueue_patches {
            // Arena has no trash slot — emit SetParent with None (detached) for
            // trash, matching logical hide until FreeSlot on GC.
            let patch_parent = new_parent.filter(|p| !is_trash_entity_id(*p));
            self.patches.push(SimPatch::SetParent {
                slot: entity_as_slot(node),
                parent: patch_parent.map(entity_as_slot),
            });
        }
        ApplyOutcome::Applied
    }

    fn apply_set_property(
        &mut self,
        ts: OpTimestamp,
        node: EntityId,
        prop_key: u32,
        value: PropValue,
    ) -> ApplyOutcome {
        if !valid_spawn_id(node) {
            return ApplyOutcome::RejectedInvalidId;
        }
        {
            let Some(record) = self.nodes.get(node) else {
                return ApplyOutcome::RejectedMissing;
            };
            if let Some(prev) = record.props.get(&prop_key) {
                if ts <= prev.ts {
                    return ApplyOutcome::RejectedStale;
                }
            }
        }
        if let Some(record) = self.nodes.get_mut(node) {
            record.props.insert(prop_key, LwwValue { ts, value });
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }
}
