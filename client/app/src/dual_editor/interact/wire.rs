//! Port-to-port wire dragging and empty-space Input (`Const`) / `Display` auto-pull spawn (s-914 / s-1060).

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{
    can_connect_port, infer_data_input_value_type, plan_pull_input_const, plan_pull_output_display,
    FormulaConnectPlan, FormulaGraph, FormulaInputPort, FormulaOutputPort,
};
use alchemy_shared_sim::{PropValue, SceneStore};
use glam::Vec3;

use super::commands::is_entity_or_ancestor_locked;
use super::prefab::build_pull_spawn_prefab;
use super::{
    DualEditorCommand, DualEditorFeedback, DualEditorInteraction, DualEditorRejectReason, WireDrag,
    WireDragAnchor, WireDragHover, DEFAULT_WIRE_PREVIEW_DIST_M,
};
use crate::context_radial::HandSide;
use crate::dual_editor::colors::{op_port_layout, WireLane};
use crate::dual_editor::extract::extract_unpacked_graph_with_override;
use crate::dual_editor::pick::{pick_in_extracted, DualEditorHitKind, DualEditorPort};
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local_slot, port_world_pos, PoseSource,
};
use crate::world_hit::Ray;

impl DualEditorInteraction {
    /// Begin dragging a wire from an output port (`DataOut` / `ImpulseOut*`) hit by `ray`.
    #[cfg(test)]
    pub fn begin_wire_drag(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        hand: Option<HandSide>,
        read_only: bool,
    ) -> bool {
        self.begin_wire_drag_or_pull(store, pose_source, ray, hand, read_only, false)
    }

    /// Begin dragging a wire from an output port, or (when `allow_input_pull == true`, i.e.
    /// `FluxTool` equipped) from a `DataIn(slot)` input port for reverse wiring or `Const`
    /// pull-spawn (s-1060).
    pub fn begin_wire_drag_or_pull(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        hand: Option<HandSide>,
        read_only: bool,
        allow_input_pull: bool,
    ) -> bool {
        if !self.visible || self.is_active() {
            return false;
        }
        let (graph, extracted) = extract_unpacked_graph_with_override(store, pose_source, None);
        let Some(hit) = pick_in_extracted(&extracted, ray) else {
            return false;
        };
        let DualEditorHitKind::Port(port) = hit.kind else {
            return false;
        };
        let anchor = if let Some(out_port) = port.as_output() {
            WireDragAnchor::Output(out_port)
        } else if allow_input_pull {
            let Some(in_port @ FormulaInputPort::DataIn(_)) = port.as_input() else {
                return false;
            };
            WireDragAnchor::Input(in_port)
        } else {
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
        if is_entity_or_ancestor_locked(store, hit.owner_entity_id)
            || is_entity_or_ancestor_locked(store, hit.root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(hit.component_id),
                world_pos: hit.world_point,
            });
            return false;
        }
        let Some(anchor_node) = extracted
            .nodes
            .iter()
            .find(|n| n.component_id == hit.component_id)
        else {
            return false;
        };
        let layout = op_port_layout(anchor_node.op);
        let (local_offset, lane, value_type) = match anchor {
            WireDragAnchor::Output(FormulaOutputPort::DataOut) => (
                data_output_port_local(anchor_node.pose.scale),
                WireLane::Dataflow,
                anchor_node.value_type,
            ),
            WireDragAnchor::Output(
                out_port @ (FormulaOutputPort::ImpulseOut | FormulaOutputPort::ImpulseOutAlt),
            ) => (
                impulse_output_port_local_slot(
                    out_port.impulse_slot().unwrap_or(0),
                    layout.impulse_outputs,
                    anchor_node.pose.scale,
                ),
                WireLane::Impulse,
                anchor_node.value_type,
            ),
            WireDragAnchor::Input(FormulaInputPort::DataIn(slot)) => {
                let inferred = graph
                    .find_node(anchor_node.component_id)
                    .and_then(|gn| infer_data_input_value_type(&graph, gn, slot))
                    .unwrap_or(anchor_node.value_type);
                (
                    data_input_port_local(slot, layout.data_inputs, anchor_node.pose.scale),
                    WireLane::Dataflow,
                    inferred,
                )
            }
            WireDragAnchor::Input(FormulaInputPort::ImpulseIn) => return false,
        };
        let anchor_world_pos = port_world_pos(anchor_node.pose, local_offset);
        self.drag_wire = Some(WireDrag {
            anchor_component_id: anchor_node.component_id,
            anchor_owner_entity_id: anchor_node.owner_entity_id,
            anchor_root_entity_id: anchor_node.root_entity_id,
            anchor,
            hand,
            anchor_world_pos,
            anchor_rot: anchor_node.pose.rot,
            value_type,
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
        match drag.anchor {
            WireDragAnchor::Output(src_port) => {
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
                drag.hover_target = Some(WireDragHover::Input(hit.component_id, dst_port));
                drag.validation = Some(can_connect_port(
                    &graph,
                    drag.anchor_component_id,
                    src_port,
                    hit.component_id,
                    dst_port,
                ));
            }
            WireDragAnchor::Input(dst_port) => {
                let Some(src_port) = port.as_output() else {
                    return;
                };
                if let Some(src_node) = extracted
                    .nodes
                    .iter()
                    .find(|n| n.component_id == hit.component_id)
                {
                    let layout = op_port_layout(src_node.op);
                    let local = match src_port {
                        FormulaOutputPort::DataOut => data_output_port_local(src_node.pose.scale),
                        FormulaOutputPort::ImpulseOut | FormulaOutputPort::ImpulseOutAlt => {
                            impulse_output_port_local_slot(
                                src_port.impulse_slot().unwrap_or(0),
                                layout.impulse_outputs,
                                src_node.pose.scale,
                            )
                        }
                    };
                    drag.tip_world_pos = port_world_pos(src_node.pose, local);
                }
                drag.hover_target = Some(WireDragHover::Output(hit.component_id, src_port));
                drag.validation = Some(can_connect_port(
                    &graph,
                    hit.component_id,
                    src_port,
                    drag.anchor_component_id,
                    dst_port,
                ));
            }
        }
    }

    /// Finish the wire drag (port-to-port connection only, no empty-space pull-spawn).
    #[cfg(test)]
    pub fn end_wire_drag(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        self.end_wire_drag_with_pull(store, pose_source, ray, read_only, false)
    }

    /// Finish the wire drag:
    /// - When hovering a valid opposite-side port, emits `SetComponentField` / `SetComponentFieldPair`.
    /// - When releasing in empty space with `allow_pull_spawn == true` (`FluxTool` equipped),
    ///   spawns a typed `Const` (from `DataIn`) or `Display` (from `DataOut`) node (s-1060).
    pub fn end_wire_drag_with_pull(
        &mut self,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        ray: Ray,
        read_only: bool,
        allow_pull_spawn: bool,
    ) -> Option<DualEditorCommand> {
        self.update_wire_drag(store, pose_source, ray);
        let drag = self.drag_wire.take()?;
        let graph = FormulaGraph::from_scene_store(store);

        let Some(hover) = drag.hover_target else {
            if !allow_pull_spawn {
                return None;
            }
            return self.finish_empty_space_pull_spawn(store, &graph, drag, read_only);
        };

        let (src_cid, src_port, dst_cid, dst_port, feedback_cid) = match (drag.anchor, hover) {
            (WireDragAnchor::Output(sp), WireDragHover::Input(dc, dp)) => {
                (drag.anchor_component_id, sp, dc, dp, dc)
            }
            (WireDragAnchor::Input(dp), WireDragHover::Output(sc, sp)) => {
                (sc, sp, drag.anchor_component_id, dp, sc)
            }
            _ => return None,
        };

        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(feedback_cid),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }
        match can_connect_port(&graph, src_cid, src_port, dst_cid, dst_port) {
            Ok(plan) => {
                if is_entity_or_ancestor_locked(store, plan.target_entity_id)
                    || is_entity_or_ancestor_locked(store, drag.anchor_root_entity_id)
                {
                    self.last_feedback = Some(DualEditorFeedback {
                        reason: DualEditorRejectReason::Locked,
                        target_component_id: Some(feedback_cid),
                        world_pos: drag.tip_world_pos,
                    });
                    return None;
                }
                self.last_feedback = None;
                Some(plan_to_connect_command(&graph, plan))
            }
            Err(reject) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Connect(reject),
                    target_component_id: Some(feedback_cid),
                    world_pos: drag.tip_world_pos,
                });
                None
            }
        }
    }

    fn finish_empty_space_pull_spawn(
        &mut self,
        store: &SceneStore,
        graph: &FormulaGraph,
        drag: WireDrag,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(drag.anchor_component_id),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }
        if is_entity_or_ancestor_locked(store, drag.anchor_owner_entity_id)
            || is_entity_or_ancestor_locked(store, drag.anchor_root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(drag.anchor_component_id),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }
        let plan_res = match drag.anchor {
            WireDragAnchor::Input(in_port) => {
                plan_pull_input_const(graph, drag.anchor_component_id, in_port)
            }
            WireDragAnchor::Output(out_port) => {
                plan_pull_output_display(graph, drag.anchor_component_id, out_port)
            }
        };
        match plan_res {
            Ok(plan) => {
                let (prefab, pending_wire) =
                    build_pull_spawn_prefab(store, &plan, drag.tip_world_pos, read_only)?;
                self.last_feedback = None;
                Some(DualEditorCommand::SpawnFormulaNode {
                    prefab,
                    pending_wire,
                })
            }
            Err(reject) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::PullSpawn(reject),
                    target_component_id: Some(drag.anchor_component_id),
                    world_pos: drag.tip_world_pos,
                });
                None
            }
        }
    }
}

fn plan_to_connect_command(graph: &FormulaGraph, plan: FormulaConnectPlan) -> DualEditorCommand {
    let existing_slot = graph
        .nodes
        .iter()
        .find(|n| n.component_id == plan.target_component_id)
        .map_or(0, |n| n.impulse_in_slot);
    if let Some(slot) = plan.impulse_in_slot {
        if slot != 0 || existing_slot != slot {
            return DualEditorCommand::SetComponentFieldPair {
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
            };
        }
    }
    DualEditorCommand::SetComponentField {
        entity_id: plan.target_entity_id,
        component_id: plan.target_component_id,
        field_id: plan.field_id,
        value: PropValue::ComponentRef(plan.value_component_id),
    }
}
