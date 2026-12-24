//! 3D Bezier wire cutting, input port disconnect, and `s-905` `HeldRefGrab` node binding
//! for Unpacked `FormulaNode` and `ShaderNode` graphs (s-914 / s-1060 / s-1052).

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{
    can_bind_external_ref, can_disconnect_port, FormulaConnectPlan, FormulaExternalRef,
    FormulaGraph, FormulaInputPort,
};
use alchemy_shared_sim::shader_ast::{
    can_bind_shader_external_ref, can_disconnect_shader_port, ShaderExternalRef, ShaderInputPort,
};
use alchemy_shared_sim::{PropValue, SceneStore};

use super::commands::{is_entity_or_ancestor_locked, shader_graph_for_root};
use super::{DualEditorCommand, DualEditorFeedback, DualEditorInteraction, DualEditorRejectReason};
use crate::dual_editor::colors::{DualNodeDomain, WireLane};
use crate::dual_editor::extract::extract_unpacked_graph_with_override;
use crate::dual_editor::pick::{pick_in_extracted, pick_wire_in_extracted, DualEditorHitKind};
use crate::dual_editor::pose::PoseSource;
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

impl DualEditorInteraction {
    /// Cut a 3D Bezier wire intersected by `ray` with one action (clears target input port to `0`; s-1060, s-1052).
    pub fn try_cut_wire_at_ray(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        if !self.visible {
            return None;
        }
        let (graph, extracted) =
            extract_unpacked_graph_with_override(store, pose_source, self.preview_node_override());
        let hit = pick_wire_in_extracted(&extracted, ray)?;
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(hit.dst_component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        if hit.domain == DualNodeDomain::Shader {
            let FormulaInputPort::DataIn(slot) = hit.dst_port else {
                return None;
            };
            let sgraph = shader_graph_for_root(store, hit.dst_root_entity_id)?;
            let plan = can_disconnect_shader_port(
                &sgraph,
                hit.dst_component_id,
                ShaderInputPort::DataIn(slot),
            )?;
            if is_entity_or_ancestor_locked(store, plan.target_entity_id)
                || is_entity_or_ancestor_locked(store, hit.dst_root_entity_id)
            {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Locked,
                    target_component_id: Some(plan.target_component_id),
                    world_pos: hit.world_point,
                });
                return None;
            }
            self.last_feedback = None;
            return Some(DualEditorCommand::SetComponentField {
                entity_id: plan.target_entity_id,
                component_id: plan.target_component_id,
                field_id: plan.field_id,
                value: PropValue::ComponentRef(0),
            });
        }

        let plan = if hit.lane == WireLane::Feedback {
            let writer = graph.find_node(hit.src_component_id)?;
            if writer.target_component != hit.dst_component_id {
                return None;
            }
            FormulaConnectPlan {
                target_entity_id: writer.owner_entity_id,
                target_component_id: writer.component_id,
                field_id: alchemy_protocol::edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                value_component_id: 0,
                is_feedback_edge: true,
                impulse_in_slot: None,
            }
        } else {
            can_disconnect_port(&graph, hit.dst_component_id, hit.dst_port)?
        };
        if is_entity_or_ancestor_locked(store, plan.target_entity_id)
            || is_entity_or_ancestor_locked(store, hit.dst_root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(plan.target_component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        self.last_feedback = None;
        Some(plan_to_disconnect_command(&graph, plan))
    }

    /// Disconnect an existing wire on an Unpacked input port under `ray` (Formula or Shader).
    pub fn try_disconnect_port_at_ray(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        if !self.visible {
            return None;
        }
        let (graph, extracted) =
            extract_unpacked_graph_with_override(store, pose_source, self.preview_node_override());
        let hit = pick_in_extracted(&extracted, ray)?;
        let DualEditorHitKind::Port(port) = hit.kind else {
            return None;
        };
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        if hit.domain == DualNodeDomain::Shader {
            let shader_in = port.as_shader_input()?;
            let sgraph = shader_graph_for_root(store, hit.root_entity_id)?;
            let plan = can_disconnect_shader_port(&sgraph, hit.component_id, shader_in)?;
            if is_entity_or_ancestor_locked(store, plan.target_entity_id)
                || is_entity_or_ancestor_locked(store, hit.root_entity_id)
            {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Locked,
                    target_component_id: Some(hit.component_id),
                    world_pos: hit.world_point,
                });
                return None;
            }
            self.last_feedback = None;
            return Some(DualEditorCommand::SetComponentField {
                entity_id: plan.target_entity_id,
                component_id: plan.target_component_id,
                field_id: plan.field_id,
                value: PropValue::ComponentRef(0),
            });
        }

        let input_port = port.as_input()?;
        let plan = can_disconnect_port(&graph, hit.component_id, input_port)?;
        if is_entity_or_ancestor_locked(store, plan.target_entity_id)
            || is_entity_or_ancestor_locked(store, hit.root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        self.last_feedback = None;
        Some(plan_to_disconnect_command(&graph, plan))
    }

    /// Apply a `s-905` [`HeldRefGrab`] onto an Unpacked `FormulaNode` or `ShaderNode` hit by `ray`.
    ///
    /// Fail-closed on `read_only`, `SCENE_FLAG_LOCKED`, incompatible ref type, or Logic self-rewrite.
    pub fn try_apply_held_ref_at_ray(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        held: HeldRefGrab,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        if !self.visible {
            return None;
        }
        let (graph, extracted) =
            extract_unpacked_graph_with_override(store, pose_source, self.preview_node_override());
        let hit = pick_in_extracted(&extracted, ray)?;
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        if is_entity_or_ancestor_locked(store, hit.owner_entity_id)
            || is_entity_or_ancestor_locked(store, hit.root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
        }

        if hit.domain == DualNodeDomain::Shader {
            let sgraph = shader_graph_for_root(store, hit.root_entity_id)?;
            let shader_ref = match held.payload {
                GrabbedRefPayload::Entity { entity_id } => ShaderExternalRef::Entity(entity_id),
                GrabbedRefPayload::Component {
                    owner_entity_id,
                    component_id,
                    kind,
                } => ShaderExternalRef::Component {
                    owner_entity_id,
                    component_id,
                    kind,
                },
            };
            return match can_bind_shader_external_ref(store, &sgraph, hit.component_id, shader_ref)
            {
                Ok(plan) => {
                    self.last_feedback = None;
                    Some(DualEditorCommand::SetComponentField {
                        entity_id: plan.target_entity_id,
                        component_id: plan.target_component_id,
                        field_id: plan.field_id,
                        value: plan.value,
                    })
                }
                Err(reject) => {
                    self.last_feedback = Some(DualEditorFeedback {
                        reason: DualEditorRejectReason::ShaderExternalRef(reject),
                        target_component_id: Some(hit.component_id),
                        world_pos: hit.world_point,
                    });
                    None
                }
            };
        }

        let external_ref = match held.payload {
            GrabbedRefPayload::Entity { entity_id } => FormulaExternalRef::Entity(entity_id),
            GrabbedRefPayload::Component {
                owner_entity_id,
                component_id,
                kind,
            } => FormulaExternalRef::Component {
                owner_entity_id,
                component_id,
                kind,
            },
        };
        match can_bind_external_ref(store, &graph, hit.component_id, external_ref) {
            Ok(plan) => {
                self.last_feedback = None;
                Some(DualEditorCommand::SetComponentField {
                    entity_id: plan.target_entity_id,
                    component_id: plan.target_component_id,
                    field_id: plan.field_id,
                    value: plan.value,
                })
            }
            Err(reject) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::ExternalRef(reject),
                    target_component_id: Some(hit.component_id),
                    world_pos: hit.world_point,
                });
                None
            }
        }
    }
}

fn plan_to_disconnect_command(graph: &FormulaGraph, plan: FormulaConnectPlan) -> DualEditorCommand {
    let existing_slot = graph
        .nodes
        .iter()
        .find(|n| n.component_id == plan.target_component_id)
        .map_or(0, |n| n.impulse_in_slot);
    if let Some(slot) = plan.impulse_in_slot {
        if existing_slot != slot {
            return DualEditorCommand::SetComponentFieldPair {
                entity_id: plan.target_entity_id,
                component_id: plan.target_component_id,
                first: (
                    alchemy_protocol::edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
                    PropValue::U32(u32::from(slot)),
                ),
                second: (plan.field_id, PropValue::ComponentRef(0)),
            };
        }
    }
    DualEditorCommand::SetComponentField {
        entity_id: plan.target_entity_id,
        component_id: plan.target_component_id,
        field_id: plan.field_id,
        value: PropValue::ComponentRef(0),
    }
}
