//! Port connection, disconnection, and value-type pre-validation for `FormulaGraph` (s-914).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;

use super::super::formula_graph::{FormulaGraph, FormulaGraphNode};
use super::super::formula_types::{FormulaFieldChannel, FormulaOp, FormulaValueType};
use super::cycle::{would_create_dataflow_cycle, would_create_impulse_cycle};
use super::{FormulaConnectPlan, FormulaConnectReject, FormulaInputPort, FormulaOutputPort};
use crate::scene_store::ComponentId;

/// Map Dataflow input slot index (`0..=2`) to its `edit_field_id`.
#[inline]
pub const fn data_input_field_id(slot: u8) -> Option<u32> {
    match slot {
        0 => Some(edit_field_id::FORMULA_NODE_IN_A),
        1 => Some(edit_field_id::FORMULA_NODE_IN_B),
        2 => Some(edit_field_id::FORMULA_NODE_IN_C),
        _ => None,
    }
}

/// Number of pure Dataflow input ports (`in_a..=in_c`) exposed by `op`.
#[inline]
pub const fn op_data_input_count(op: FormulaOp) -> u8 {
    match op {
        FormulaOp::Const
        | FormulaOp::StateVar
        | FormulaOp::ReadComponentField
        | FormulaOp::ElapsedTime
        | FormulaOp::DeltaTime
        | FormulaOp::OnButtonPress
        | FormulaOp::OnTimer
        | FormulaOp::OnGrabStart
        | FormulaOp::OnGrabEnd
        | FormulaOp::OnPulse
        | FormulaOp::OnContactEnter
        | FormulaOp::OnContactExit
        | FormulaOp::OnGazeEnter
        | FormulaOp::OnGazeExit
        | FormulaOp::Sequence => 0,
        FormulaOp::Neg
        | FormulaOp::Not
        | FormulaOp::ExtractChannel
        | FormulaOp::Sin
        | FormulaOp::Cos
        | FormulaOp::Abs
        | FormulaOp::Sqrt
        | FormulaOp::Floor
        | FormulaOp::Ceil
        | FormulaOp::Length
        | FormulaOp::Normalize
        | FormulaOp::SetVar
        | FormulaOp::DriveField
        | FormulaOp::SetField
        | FormulaOp::SetNodeActive
        | FormulaOp::If
        | FormulaOp::Delay
        | FormulaOp::Display => 1,
        FormulaOp::Add
        | FormulaOp::Sub
        | FormulaOp::Mul
        | FormulaOp::Div
        | FormulaOp::Min
        | FormulaOp::Max
        | FormulaOp::Pow
        | FormulaOp::Mod
        | FormulaOp::Dot
        | FormulaOp::Cross
        | FormulaOp::Distance
        | FormulaOp::Eq
        | FormulaOp::Ne
        | FormulaOp::Lt
        | FormulaOp::Le
        | FormulaOp::Gt
        | FormulaOp::Ge
        | FormulaOp::And
        | FormulaOp::Or
        | FormulaOp::DriveTransformDelta => 2,
        FormulaOp::Lerp
        | FormulaOp::Clamp
        | FormulaOp::Smoothstep
        | FormulaOp::Select
        | FormulaOp::MakeVec3
        | FormulaOp::MakeQuat => 3,
    }
}

/// True when `op` exposes a Dataflow output port.
#[inline]
pub const fn op_has_data_out(op: FormulaOp) -> bool {
    !op.is_impulse_trigger()
        && !op.is_impulse_sink()
        && !op.is_impulse_flow_control()
        && !matches!(
            op,
            FormulaOp::DriveField | FormulaOp::DriveTransformDelta | FormulaOp::Display
        )
}

/// Number of discrete Impulse output slots exposed by `op` (`0`, `1`, or `2` · s-1057).
#[inline]
pub const fn op_impulse_output_count(op: FormulaOp) -> u8 {
    op.impulse_output_count()
}

/// True when `op` exposes at least one Impulse output port.
#[inline]
pub const fn op_has_impulse_out(op: FormulaOp) -> bool {
    op.impulse_output_count() > 0
}

/// True when `op` exposes an Impulse input port (including `StateVar` feedback target).
#[inline]
pub const fn op_has_impulse_in(op: FormulaOp) -> bool {
    op.accepts_impulse_in() || matches!(op, FormulaOp::StateVar)
}

/// Validate whether connecting `src_cid::src_port -> dst_cid::dst_port` is legal in `graph`.
pub fn can_connect_port(
    graph: &FormulaGraph,
    src_cid: ComponentId,
    src_port: FormulaOutputPort,
    dst_cid: ComponentId,
    dst_port: FormulaInputPort,
) -> Result<FormulaConnectPlan, FormulaConnectReject> {
    if graph.quarantined_nodes.binary_search(&src_cid).is_ok() {
        return Err(FormulaConnectReject::SourceQuarantined);
    }
    if graph.quarantined_nodes.binary_search(&dst_cid).is_ok() {
        return Err(FormulaConnectReject::TargetQuarantined);
    }
    let src = graph
        .find_node(src_cid)
        .ok_or(FormulaConnectReject::SourceNotFound)?;
    let dst = graph
        .find_node(dst_cid)
        .ok_or(FormulaConnectReject::TargetNotFound)?;

    if src.root_entity_id != dst.root_entity_id {
        return Err(FormulaConnectReject::DifferentRoot);
    }
    if src_cid == dst_cid {
        return Err(FormulaConnectReject::SelfConnection);
    }

    match (src_port, dst_port) {
        (FormulaOutputPort::DataOut, FormulaInputPort::DataIn(slot)) => {
            if !op_has_data_out(src.op) {
                return Err(FormulaConnectReject::UnsupportedSourcePort);
            }
            if slot >= op_data_input_count(dst.op) {
                return Err(FormulaConnectReject::UnsupportedTargetPort);
            }
            let field_id =
                data_input_field_id(slot).ok_or(FormulaConnectReject::UnsupportedTargetPort)?;
            validate_data_input_type(graph, dst, slot, src.value_type)?;
            if would_create_dataflow_cycle(graph, src_cid, dst_cid) {
                return Err(FormulaConnectReject::CycleDetected);
            }
            Ok(FormulaConnectPlan {
                target_entity_id: dst.owner_entity_id,
                target_component_id: dst.component_id,
                field_id,
                value_component_id: src.component_id,
                is_feedback_edge: false,
                impulse_in_slot: None,
            })
        }
        (
            FormulaOutputPort::ImpulseOut | FormulaOutputPort::ImpulseOutAlt,
            FormulaInputPort::ImpulseIn,
        ) => {
            let slot = src_port.impulse_slot().unwrap_or(0);
            if slot >= op_impulse_output_count(src.op) {
                return Err(FormulaConnectReject::UnsupportedSourcePort);
            }
            // Feedback edge: SetVar -> StateVar (excluded from pure Dataflow Kahn cycles).
            if src.op == FormulaOp::SetVar && dst.op == FormulaOp::StateVar {
                if src.value_type != dst.value_type {
                    return Err(FormulaConnectReject::TypeMismatch {
                        expected: dst.value_type,
                        actual: src.value_type,
                    });
                }
                return Ok(FormulaConnectPlan {
                    target_entity_id: src.owner_entity_id,
                    target_component_id: src.component_id,
                    field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                    value_component_id: dst.component_id,
                    is_feedback_edge: true,
                    impulse_in_slot: None,
                });
            }
            if dst.op == FormulaOp::StateVar {
                return Err(FormulaConnectReject::FeedbackSourceNotSetVar);
            }
            if !dst.op.accepts_impulse_in() {
                return Err(FormulaConnectReject::UnsupportedTargetPort);
            }
            if would_create_impulse_cycle(graph, src_cid, dst_cid) {
                return Err(FormulaConnectReject::CycleDetected);
            }
            Ok(FormulaConnectPlan {
                target_entity_id: dst.owner_entity_id,
                target_component_id: dst.component_id,
                field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
                value_component_id: src.component_id,
                is_feedback_edge: false,
                impulse_in_slot: Some(slot),
            })
        }
        (FormulaOutputPort::DataOut, FormulaInputPort::ImpulseIn)
        | (
            FormulaOutputPort::ImpulseOut | FormulaOutputPort::ImpulseOutAlt,
            FormulaInputPort::DataIn(_),
        ) => Err(FormulaConnectReject::LaneMismatch),
    }
}

/// Build a disconnect (`ComponentRef(0)`) plan for an existing connection on `node_cid::port`.
///
/// Returns `None` when the node does not exist or the port is already disconnected.
pub fn can_disconnect_port(
    graph: &FormulaGraph,
    node_cid: ComponentId,
    port: FormulaInputPort,
) -> Option<FormulaConnectPlan> {
    let node = graph.find_node(node_cid)?;
    match port {
        FormulaInputPort::DataIn(slot) => {
            if slot >= op_data_input_count(node.op) {
                return None;
            }
            let current = match slot {
                0 => node.in_a,
                1 => node.in_b,
                2 => node.in_c,
                _ => 0,
            };
            if current == 0 {
                return None;
            }
            let field_id = data_input_field_id(slot)?;
            Some(FormulaConnectPlan {
                target_entity_id: node.owner_entity_id,
                target_component_id: node.component_id,
                field_id,
                value_component_id: 0,
                is_feedback_edge: false,
                impulse_in_slot: None,
            })
        }
        FormulaInputPort::ImpulseIn => {
            if node.op == FormulaOp::StateVar {
                let writer = graph.feedback_edges.iter().find_map(|e| {
                    let sv = graph.nodes.get(e.state_var_idx)?;
                    if sv.component_id == node_cid {
                        graph.nodes.get(e.writer_idx)
                    } else {
                        None
                    }
                })?;
                return Some(FormulaConnectPlan {
                    target_entity_id: writer.owner_entity_id,
                    target_component_id: writer.component_id,
                    field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                    value_component_id: 0,
                    is_feedback_edge: true,
                    impulse_in_slot: None,
                });
            }
            if !node.op.accepts_impulse_in() || node.impulse_in == 0 {
                return None;
            }
            Some(FormulaConnectPlan {
                target_entity_id: node.owner_entity_id,
                target_component_id: node.component_id,
                field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
                value_component_id: 0,
                is_feedback_edge: false,
                impulse_in_slot: Some(0),
            })
        }
    }
}

fn validate_data_input_type(
    graph: &FormulaGraph,
    dst: &FormulaGraphNode,
    slot: u8,
    actual: FormulaValueType,
) -> Result<(), FormulaConnectReject> {
    let check_eq = |expected: FormulaValueType| -> Result<(), FormulaConnectReject> {
        if actual == expected {
            Ok(())
        } else {
            Err(FormulaConnectReject::TypeMismatch { expected, actual })
        }
    };
    match dst.op {
        FormulaOp::Add
        | FormulaOp::Sub
        | FormulaOp::Mul
        | FormulaOp::Div
        | FormulaOp::Neg
        | FormulaOp::Abs
        | FormulaOp::Min
        | FormulaOp::Max => {
            if !matches!(
                dst.value_type,
                FormulaValueType::F32 | FormulaValueType::I32 | FormulaValueType::Vec3
            ) {
                return Err(FormulaConnectReject::TypeMismatch {
                    expected: FormulaValueType::F32,
                    actual,
                });
            }
            check_eq(dst.value_type)
        }
        FormulaOp::Sin
        | FormulaOp::Cos
        | FormulaOp::Pow
        | FormulaOp::Sqrt
        | FormulaOp::Floor
        | FormulaOp::Ceil
        | FormulaOp::Smoothstep => check_eq(FormulaValueType::F32),
        FormulaOp::Mod => {
            if !matches!(
                dst.value_type,
                FormulaValueType::F32 | FormulaValueType::I32
            ) {
                return Err(FormulaConnectReject::TypeMismatch {
                    expected: FormulaValueType::F32,
                    actual,
                });
            }
            check_eq(dst.value_type)
        }
        FormulaOp::Dot
        | FormulaOp::Cross
        | FormulaOp::Length
        | FormulaOp::Normalize
        | FormulaOp::Distance => check_eq(FormulaValueType::Vec3),
        FormulaOp::Lerp => match slot {
            0 | 1 => {
                if !matches!(
                    dst.value_type,
                    FormulaValueType::F32 | FormulaValueType::Vec3
                ) {
                    return Err(FormulaConnectReject::TypeMismatch {
                        expected: FormulaValueType::F32,
                        actual,
                    });
                }
                check_eq(dst.value_type)
            }
            2 => check_eq(FormulaValueType::F32),
            _ => Err(FormulaConnectReject::UnsupportedTargetPort),
        },
        FormulaOp::Clamp => {
            if !matches!(
                dst.value_type,
                FormulaValueType::F32 | FormulaValueType::I32
            ) {
                return Err(FormulaConnectReject::TypeMismatch {
                    expected: FormulaValueType::F32,
                    actual,
                });
            }
            check_eq(dst.value_type)
        }
        FormulaOp::Select => match slot {
            0 => check_eq(FormulaValueType::Bool),
            1 | 2 => check_eq(dst.value_type),
            _ => Err(FormulaConnectReject::UnsupportedTargetPort),
        },
        FormulaOp::Eq | FormulaOp::Ne => {
            let sibling_cid = if slot == 0 { dst.in_b } else { dst.in_a };
            if sibling_cid != 0 {
                if let Some(sib) = graph.find_node(sibling_cid) {
                    return check_eq(sib.value_type);
                }
            }
            Ok(())
        }
        FormulaOp::Lt | FormulaOp::Le | FormulaOp::Gt | FormulaOp::Ge => {
            if !matches!(actual, FormulaValueType::F32 | FormulaValueType::I32) {
                return Err(FormulaConnectReject::TypeMismatch {
                    expected: FormulaValueType::F32,
                    actual,
                });
            }
            let sibling_cid = if slot == 0 { dst.in_b } else { dst.in_a };
            if sibling_cid != 0 {
                if let Some(sib) = graph.find_node(sibling_cid) {
                    return check_eq(sib.value_type);
                }
            }
            Ok(())
        }
        FormulaOp::And | FormulaOp::Or | FormulaOp::Not => check_eq(FormulaValueType::Bool),
        FormulaOp::MakeVec3 => check_eq(FormulaValueType::F32),
        FormulaOp::MakeQuat => match slot {
            0 => {
                if matches!(actual, FormulaValueType::Vec3 | FormulaValueType::F32) {
                    Ok(())
                } else {
                    Err(FormulaConnectReject::TypeMismatch {
                        expected: FormulaValueType::Vec3,
                        actual,
                    })
                }
            }
            1 | 2 => check_eq(FormulaValueType::F32),
            _ => Err(FormulaConnectReject::UnsupportedTargetPort),
        },
        FormulaOp::ExtractChannel => {
            let ok = match dst.field_channel {
                FormulaFieldChannel::W => actual == FormulaValueType::Quat,
                FormulaFieldChannel::X | FormulaFieldChannel::Y | FormulaFieldChannel::Z => {
                    matches!(actual, FormulaValueType::Vec3 | FormulaValueType::Quat)
                }
                FormulaFieldChannel::Whole => false,
            };
            if ok {
                Ok(())
            } else {
                Err(FormulaConnectReject::TypeMismatch {
                    expected: if dst.field_channel == FormulaFieldChannel::W {
                        FormulaValueType::Quat
                    } else {
                        FormulaValueType::Vec3
                    },
                    actual,
                })
            }
        }
        FormulaOp::SetVar | FormulaOp::DriveField | FormulaOp::SetField => check_eq(dst.value_type),
        FormulaOp::SetNodeActive | FormulaOp::If => check_eq(FormulaValueType::Bool),
        FormulaOp::Delay => check_eq(FormulaValueType::F32),
        // Pure read-only observer accepts any typed Dataflow value (s-1057).
        FormulaOp::Display => Ok(()),
        // Matches DualAstKernel (`formula_registry.rs`): in_a accepts F32 or Vec3 (delta_pos_y),
        // in_b accepts F32 (delta_yaw_rad).
        FormulaOp::DriveTransformDelta => match slot {
            0 => {
                if matches!(actual, FormulaValueType::F32 | FormulaValueType::Vec3) {
                    Ok(())
                } else {
                    Err(FormulaConnectReject::TypeMismatch {
                        expected: FormulaValueType::Vec3,
                        actual,
                    })
                }
            }
            1 => check_eq(FormulaValueType::F32),
            _ => Err(FormulaConnectReject::UnsupportedTargetPort),
        },
        _ => Err(FormulaConnectReject::UnsupportedTargetPort),
    }
}
