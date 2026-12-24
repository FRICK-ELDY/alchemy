//! Port-to-port wire dragging and empty-space Input (`Const`) / `Display` auto-pull spawn
//! for Unpacked `FormulaNode` and `ShaderNode` graphs (s-914 / s-1060 / s-1052).

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{
    can_connect_port, infer_data_input_value_type, plan_pull_input_const, plan_pull_output_display,
    FormulaConnectPlan, FormulaConnectReject, FormulaGraph, FormulaInputPort, FormulaOutputPort,
};
use alchemy_shared_sim::shader_ast::{
    can_connect_shader_port, infer_shader_input_value_type, ShaderConnectReject, ShaderInputPort,
    ShaderOutputPort,
};
use alchemy_shared_sim::{ComponentId, PropValue, SceneStore};
use glam::Vec3;

use super::commands::{is_entity_or_ancestor_locked, shader_graph_for_root};
use super::prefab::build_pull_spawn_prefab;
use super::{
    DualEditorCommand, DualEditorFeedback, DualEditorInteraction, DualEditorRejectReason, WireDrag,
    WireDragAnchor, WireDragHover, WireDragValidation, DEFAULT_WIRE_PREVIEW_DIST_M,
};
use crate::context_radial::HandSide;
use crate::dual_editor::colors::{DualNodeDomain, DualValueType, WireLane};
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
    /// pull-spawn (s-1060, s-1052).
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
        let layout = anchor_node.port_layout;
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
                let inferred = match anchor_node.domain {
                    DualNodeDomain::Formula => graph
                        .find_node(anchor_node.component_id)
                        .and_then(|gn| infer_data_input_value_type(&graph, gn, slot))
                        .map(DualValueType::Formula)
                        .unwrap_or(anchor_node.value_type),
                    DualNodeDomain::Shader => {
                        shader_graph_for_root(store, anchor_node.root_entity_id)
                            .and_then(|sg| {
                                sg.find_node(anchor_node.component_id)
                                    .and_then(|gn| infer_shader_input_value_type(&sg, gn, slot))
                            })
                            .map(DualValueType::Shader)
                            .unwrap_or(anchor_node.value_type)
                    }
                };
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
            domain: anchor_node.domain,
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

    /// Update the local wire preview tip and live port validation under `ray`.
    pub fn update_wire_drag(&mut self, store: &SceneStore, pose_source: PoseSource<'_>, ray: Ray) {
        let Some(drag) = self.drag_wire.as_mut() else {
            return;
        };
        if !ray.origin.is_finite() || !ray.dir.is_finite() || ray.dir.length_squared() <= 1e-6 {
            return;
        }
        let dir = ray.dir.normalize_or_zero();
        let (graph, extracted) = extract_unpacked_graph_with_override(store, pose_source, None);
        drag.tip_world_pos = ray.origin + dir * DEFAULT_WIRE_PREVIEW_DIST_M;
        drag.hover_target = None;
        drag.validation = None;

        let Some(hit) = pick_in_extracted(&extracted, ray) else {
            return;
        };
        let DualEditorHitKind::Port(port) = hit.kind else {
            return;
        };
        let Some(target_node) = extracted
            .nodes
            .iter()
            .find(|n| n.component_id == hit.component_id)
        else {
            return;
        };
        let layout = target_node.port_layout;

        match drag.anchor {
            WireDragAnchor::Output(src_port) => {
                let Some(dst_port) = port.as_input() else {
                    return;
                };
                let local = match port {
                    DualEditorPort::DataIn(slot) => {
                        data_input_port_local(slot, layout.data_inputs, target_node.pose.scale)
                    }
                    DualEditorPort::ImpulseIn => impulse_input_port_local(target_node.pose.scale),
                    _ => Vec3::ZERO,
                };
                drag.tip_world_pos = port_world_pos(target_node.pose, local);
                drag.hover_target = Some(WireDragHover::Input(hit.component_id, dst_port));
                drag.validation = Some(validate_drag_pair(
                    store,
                    &graph,
                    drag.domain,
                    hit.domain,
                    drag.anchor_root_entity_id,
                    hit.root_entity_id,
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
                let local = match src_port {
                    FormulaOutputPort::DataOut => data_output_port_local(target_node.pose.scale),
                    FormulaOutputPort::ImpulseOut | FormulaOutputPort::ImpulseOutAlt => {
                        impulse_output_port_local_slot(
                            src_port.impulse_slot().unwrap_or(0),
                            layout.impulse_outputs,
                            target_node.pose.scale,
                        )
                    }
                };
                drag.tip_world_pos = port_world_pos(target_node.pose, local);
                drag.hover_target = Some(WireDragHover::Output(hit.component_id, src_port));
                drag.validation = Some(validate_drag_pair(
                    store,
                    &graph,
                    drag.domain,
                    hit.domain,
                    drag.anchor_root_entity_id,
                    hit.root_entity_id,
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
    /// - When releasing in empty space with `allow_pull_spawn == true` (`FluxTool` equipped,
    ///   Formula domain), spawns a typed `Const` or `Display` node (s-1060).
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
            return match drag.domain {
                DualNodeDomain::Formula => {
                    self.finish_empty_space_pull_spawn(store, &graph, drag, read_only)
                }
                DualNodeDomain::Shader => {
                    self.finish_shader_empty_space_pull_spawn(store, drag, read_only)
                }
            };
        };

        let feedback_cid = match hover {
            WireDragHover::Input(dc, _) => dc,
            WireDragHover::Output(sc, _) => sc,
        };

        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(feedback_cid),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }

        match drag.validation? {
            WireDragValidation::Formula(Ok(plan)) => {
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
            WireDragValidation::Formula(Err(reject)) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Connect(reject),
                    target_component_id: Some(feedback_cid),
                    world_pos: drag.tip_world_pos,
                });
                None
            }
            WireDragValidation::Shader(Ok(plan)) => {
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
                Some(DualEditorCommand::SetComponentField {
                    entity_id: plan.target_entity_id,
                    component_id: plan.target_component_id,
                    field_id: plan.field_id,
                    value: PropValue::ComponentRef(plan.value_component_id),
                })
            }
            WireDragValidation::Shader(Err(reject)) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::ShaderConnect(reject),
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

#[allow(clippy::too_many_arguments)]
fn validate_drag_pair(
    store: &SceneStore,
    formula_graph: &FormulaGraph,
    anchor_domain: DualNodeDomain,
    target_domain: DualNodeDomain,
    anchor_root_eid: alchemy_shared_sim::EntityId,
    target_root_eid: alchemy_shared_sim::EntityId,
    src_cid: ComponentId,
    src_port: FormulaOutputPort,
    dst_cid: ComponentId,
    dst_port: FormulaInputPort,
) -> WireDragValidation {
    match (anchor_domain, target_domain) {
        (DualNodeDomain::Formula, DualNodeDomain::Formula) => WireDragValidation::Formula(
            can_connect_port(formula_graph, src_cid, src_port, dst_cid, dst_port),
        ),
        (DualNodeDomain::Shader, DualNodeDomain::Shader) => {
            if anchor_root_eid != target_root_eid {
                return WireDragValidation::Shader(Err(ShaderConnectReject::DifferentRoot));
            }
            let Some(sgraph) = shader_graph_for_root(store, anchor_root_eid) else {
                return WireDragValidation::Shader(Err(ShaderConnectReject::SourceNotFound));
            };
            let FormulaOutputPort::DataOut = src_port else {
                return WireDragValidation::Shader(Err(ShaderConnectReject::UnsupportedSourcePort));
            };
            let FormulaInputPort::DataIn(slot) = dst_port else {
                return WireDragValidation::Shader(Err(ShaderConnectReject::UnsupportedTargetPort));
            };
            WireDragValidation::Shader(can_connect_shader_port(
                &sgraph,
                src_cid,
                ShaderOutputPort::DataOut,
                dst_cid,
                ShaderInputPort::DataIn(slot),
            ))
        }
        (DualNodeDomain::Formula, DualNodeDomain::Shader) => {
            WireDragValidation::Formula(Err(FormulaConnectReject::DifferentRoot))
        }
        (DualNodeDomain::Shader, DualNodeDomain::Formula) => {
            WireDragValidation::Shader(Err(ShaderConnectReject::DifferentRoot))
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
