//! Port-to-port wire dragging, input port disconnect, and `s-905` `HeldRefGrab` binding (s-914).

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{
    can_bind_external_ref, can_connect_port, can_disconnect_port, FormulaExternalRef, FormulaGraph,
    FormulaOutputPort,
};
use alchemy_shared_sim::{PropValue, SceneStore};
use glam::Vec3;

use super::commands::is_entity_or_root_locked;
use super::{
    DualEditorCommand, DualEditorFeedback, DualEditorInteraction, DualEditorRejectReason, WireDrag,
    DEFAULT_WIRE_PREVIEW_DIST_M,
};
use crate::context_radial::HandSide;
use crate::dual_editor::colors::{op_port_layout, WireLane};
use crate::dual_editor::extract::{extract_unpacked_graph, extract_unpacked_graph_with_override};
use crate::dual_editor::pick::{pick_in_extracted, DualEditorHitKind, DualEditorPort};
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local_slot, port_world_pos, PoseSource,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

impl DualEditorInteraction {
    /// Begin dragging a wire from an output port (`DataOut` or `ImpulseOut`) hit by `ray`.
    pub fn begin_wire_drag(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        hand: Option<HandSide>,
        read_only: bool,
    ) -> bool {
        if !self.visible || self.is_active() {
            return false;
        }
        let extracted = extract_unpacked_graph(store, pose_source);
        let Some(hit) = pick_in_extracted(&extracted, ray) else {
            return false;
        };
        let DualEditorHitKind::Port(port) = hit.kind else {
            return false;
        };
        let Some(src_port) = port.as_output() else {
            return false;
        };
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return false;
        }
        if is_entity_or_root_locked(store, hit.owner_entity_id, hit.root_entity_id) {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return false;
        }
        let Some(src_node) = extracted
            .nodes
            .iter()
            .find(|n| n.component_id == hit.component_id)
        else {
            return false;
        };
        let src_layout = op_port_layout(src_node.op);
        let (local_offset, lane) = match src_port {
            FormulaOutputPort::DataOut => (
                data_output_port_local(src_node.pose.scale),
                WireLane::Dataflow,
            ),
            FormulaOutputPort::ImpulseOut | FormulaOutputPort::ImpulseOutAlt => (
                impulse_output_port_local_slot(
                    src_port.impulse_slot().unwrap_or(0),
                    src_layout.impulse_outputs,
                    src_node.pose.scale,
                ),
                WireLane::Impulse,
            ),
        };
        let src_world_pos = port_world_pos(src_node.pose, local_offset);
        self.drag_wire = Some(WireDrag {
            src_component_id: src_node.component_id,
            src_owner_entity_id: src_node.owner_entity_id,
            src_root_entity_id: src_node.root_entity_id,
            src_port,
            hand,
            src_world_pos,
            src_rot: src_node.pose.rot,
            value_type: src_node.value_type,
            lane,
            tip_world_pos: hit.world_point,
            hover_target: None,
            validation: None,
        });
        self.last_feedback = None;
        true
    }

    /// Update the local wire preview tip and live `can_connect_port` validation under `ray`.
    pub fn update_wire_drag(&mut self, store: &SceneStore, pose_source: PoseSource<'_>, ray: Ray) {
        let Some(drag) = self.drag_wire.as_mut() else {
            return;
        };
        if !ray.origin.is_finite() || !ray.dir.is_finite() || ray.dir.length_squared() <= 1e-6 {
            return;
        }
        let dir = ray.dir.normalize_or_zero();
        let (graph, extracted) = extract_unpacked_graph_with_override(store, pose_source, None);
        let fallback_tip = ray.origin + dir * DEFAULT_WIRE_PREVIEW_DIST_M;
        drag.tip_world_pos = fallback_tip;
        drag.hover_target = None;
        drag.validation = None;

        let Some(hit) = pick_in_extracted(&extracted, ray) else {
            return;
        };
        let DualEditorHitKind::Port(port) = hit.kind else {
            return;
        };
        let Some(dst_port) = port.as_input() else {
            return;
        };
        if let Some(dst_node) = extracted
            .nodes
            .iter()
            .find(|n| n.component_id == hit.component_id)
        {
            let layout = op_port_layout(dst_node.op);
            let local = match port {
                DualEditorPort::DataIn(slot) => {
                    data_input_port_local(slot, layout.data_inputs, dst_node.pose.scale)
                }
                DualEditorPort::ImpulseIn => impulse_input_port_local(dst_node.pose.scale),
                _ => Vec3::ZERO,
            };
            drag.tip_world_pos = port_world_pos(dst_node.pose, local);
        }
        drag.hover_target = Some((hit.component_id, dst_port));
        drag.validation = Some(can_connect_port(
            &graph,
            drag.src_component_id,
            drag.src_port,
            hit.component_id,
            dst_port,
        ));
    }

    /// Finish the wire drag: emit `SetComponentField` on valid connection or record local feedback.
    pub fn end_wire_drag(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        self.update_wire_drag(store, pose_source, ray);
        let drag = self.drag_wire.take()?;
        let (dst_cid, dst_port) = drag.hover_target?;
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(dst_cid),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }
        let graph = FormulaGraph::from_scene_store(store);
        match can_connect_port(
            &graph,
            drag.src_component_id,
            drag.src_port,
            dst_cid,
            dst_port,
        ) {
            Ok(plan) => {
                if is_entity_or_root_locked(store, plan.target_entity_id, drag.src_root_entity_id) {
                    self.last_feedback = Some(DualEditorFeedback {
                        reason: DualEditorRejectReason::Locked,
                        target_component_id: Some(dst_cid),
                        world_pos: drag.tip_world_pos,
                    });
                    return None;
                }
                self.last_feedback = None;
                let existing_slot = graph
                    .nodes
                    .iter()
                    .find(|n| n.component_id == plan.target_component_id)
                    .map_or(0, |n| n.impulse_in_slot);
                if let Some(slot) = plan.impulse_in_slot {
                    if slot != 0 || existing_slot != slot {
                        return Some(DualEditorCommand::SetComponentFieldPair {
                            entity_id: plan.target_entity_id,
                            component_id: plan.target_component_id,
                            first: (
                                alchemy_protocol::edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
                                PropValue::U32(u32::from(slot)),
                            ),
                            second: (
                                plan.field_id,
                                PropValue::ComponentRef(plan.value_component_id),
                            ),
                        });
                    }
                }
                Some(DualEditorCommand::SetComponentField {
                    entity_id: plan.target_entity_id,
                    component_id: plan.target_component_id,
                    field_id: plan.field_id,
                    value: PropValue::ComponentRef(plan.value_component_id),
                })
            }
            Err(reject) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Connect(reject),
                    target_component_id: Some(dst_cid),
                    world_pos: drag.tip_world_pos,
                });
                None
            }
        }
    }

    /// Disconnect an existing wire on an Unpacked input port under `ray`.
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
        let input_port = port.as_input()?;
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        let plan = can_disconnect_port(&graph, hit.component_id, input_port)?;
        if is_entity_or_root_locked(store, plan.target_entity_id, hit.root_entity_id) {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
        }
        self.last_feedback = None;
        let existing_slot = graph
            .nodes
            .iter()
            .find(|n| n.component_id == plan.target_component_id)
            .map_or(0, |n| n.impulse_in_slot);
        if let Some(slot) = plan.impulse_in_slot {
            if existing_slot != slot {
                return Some(DualEditorCommand::SetComponentFieldPair {
                    entity_id: plan.target_entity_id,
                    component_id: plan.target_component_id,
                    first: (
                        alchemy_protocol::edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
                        PropValue::U32(u32::from(slot)),
                    ),
                    second: (plan.field_id, PropValue::ComponentRef(0)),
                });
            }
        }
        Some(DualEditorCommand::SetComponentField {
            entity_id: plan.target_entity_id,
            component_id: plan.target_component_id,
            field_id: plan.field_id,
            value: PropValue::ComponentRef(0),
        })
    }

    /// Apply a `s-905` [`HeldRefGrab`] onto an Unpacked `FormulaNode` hit by `ray` (Primary interact).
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
        if is_entity_or_root_locked(store, hit.owner_entity_id, hit.root_entity_id) {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return None;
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
