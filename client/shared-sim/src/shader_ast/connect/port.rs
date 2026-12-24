//! Port connection, disconnection, and static value-type pre-validation for `ShaderGraph` (s-1052).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;

use super::super::graph::{ShaderGraph, ShaderGraphNode};
use super::super::types::{ShaderOp, ShaderValueType};
use super::cycle::would_create_shader_cycle;
use super::{ShaderConnectPlan, ShaderConnectReject, ShaderInputPort, ShaderOutputPort};
use crate::scene_store::ComponentId;

/// Map `ShaderNode` input slot index (`0..=3`) to its `edit_field_id`.
#[inline]
pub const fn shader_input_field_id(slot: u8) -> Option<u32> {
    match slot {
        0 => Some(edit_field_id::SHADER_NODE_IN_A),
        1 => Some(edit_field_id::SHADER_NODE_IN_B),
        2 => Some(edit_field_id::SHADER_NODE_IN_C),
        3 => Some(edit_field_id::SHADER_NODE_IN_D),
        _ => None,
    }
}

/// Number of active input ports (`0..=4`) exposed by `op`.
#[inline]
pub const fn op_shader_input_count(op: ShaderOp) -> u8 {
    op.input_arity() as u8
}

/// True when `op` exposes an output port (all ops except terminal `SurfaceOut`).
#[inline]
pub const fn op_has_shader_data_out(op: ShaderOp) -> bool {
    !matches!(op, ShaderOp::SurfaceOut)
}

/// Validate whether connecting `src_cid::src_port -> dst_cid::dst_port` is legal in `graph`.
pub fn can_connect_shader_port(
    graph: &ShaderGraph,
    src_cid: ComponentId,
    src_port: ShaderOutputPort,
    dst_cid: ComponentId,
    dst_port: ShaderInputPort,
) -> Result<ShaderConnectPlan, ShaderConnectReject> {
    if graph.quarantined_nodes.binary_search(&src_cid).is_ok() {
        return Err(ShaderConnectReject::SourceQuarantined);
    }
    if graph.quarantined_nodes.binary_search(&dst_cid).is_ok() {
        return Err(ShaderConnectReject::TargetQuarantined);
    }
    let src = graph
        .find_node(src_cid)
        .ok_or(ShaderConnectReject::SourceNotFound)?;
    let dst = graph
        .find_node(dst_cid)
        .ok_or(ShaderConnectReject::TargetNotFound)?;

    if !src.enabled {
        return Err(ShaderConnectReject::SourceDisabled);
    }
    if !dst.enabled {
        return Err(ShaderConnectReject::TargetDisabled);
    }
    if src.root_entity_id != dst.root_entity_id {
        return Err(ShaderConnectReject::DifferentRoot);
    }
    if src_cid == dst_cid {
        return Err(ShaderConnectReject::SelfConnection);
    }

    let ShaderOutputPort::DataOut = src_port;
    let ShaderInputPort::DataIn(slot) = dst_port;

    if !op_has_shader_data_out(src.op) || !src.op.accepts_output_type(src.value_type) {
        return Err(ShaderConnectReject::UnsupportedSourcePort);
    }
    if slot >= op_shader_input_count(dst.op) || !dst.op.accepts_output_type(dst.value_type) {
        return Err(ShaderConnectReject::UnsupportedTargetPort);
    }
    let field_id = shader_input_field_id(slot).ok_or(ShaderConnectReject::UnsupportedTargetPort)?;

    validate_shader_input_type(graph, dst, slot, src.value_type)?;

    if would_create_shader_cycle(graph, src_cid, dst_cid) {
        return Err(ShaderConnectReject::CycleDetected);
    }

    Ok(ShaderConnectPlan {
        target_entity_id: dst.owner_entity_id,
        target_component_id: dst.component_id,
        field_id,
        value_component_id: src.component_id,
    })
}

/// Build a disconnect (`ComponentRef(0)`) plan for an existing connection on `node_cid::port`.
///
/// Returns `None` when the node does not exist, is out of range, or the port is already unset.
pub fn can_disconnect_shader_port(
    graph: &ShaderGraph,
    node_cid: ComponentId,
    port: ShaderInputPort,
) -> Option<ShaderConnectPlan> {
    let node = graph.find_node(node_cid)?;
    let ShaderInputPort::DataIn(slot) = port;
    if slot >= op_shader_input_count(node.op) {
        return None;
    }
    if node.inputs[slot as usize] == 0 {
        return None;
    }
    let field_id = shader_input_field_id(slot)?;
    Some(ShaderConnectPlan {
        target_entity_id: node.owner_entity_id,
        target_component_id: node.component_id,
        field_id,
        value_component_id: 0,
    })
}

fn check_eq(expected: ShaderValueType, actual: ShaderValueType) -> Result<(), ShaderConnectReject> {
    if actual == expected {
        Ok(())
    } else {
        Err(ShaderConnectReject::TypeMismatch {
            expected: expected.as_str(),
            actual,
        })
    }
}

fn check_same_or_float(
    expected: ShaderValueType,
    actual: ShaderValueType,
) -> Result<(), ShaderConnectReject> {
    if actual == expected || actual == ShaderValueType::Float {
        Ok(())
    } else {
        Err(ShaderConnectReject::TypeMismatch {
            expected: expected.as_str(),
            actual,
        })
    }
}

fn validate_shader_input_type(
    graph: &ShaderGraph,
    dst: &ShaderGraphNode,
    slot: u8,
    actual: ShaderValueType,
) -> Result<(), ShaderConnectReject> {
    let out_ty = dst.value_type;
    match dst.op {
        ShaderOp::ParamFloat
        | ShaderOp::ParamColor
        | ShaderOp::ParamVec4
        | ShaderOp::ParamTexture
        | ShaderOp::Const
        | ShaderOp::Uv0
        | ShaderOp::WorldNormal
        | ShaderOp::ViewDir
        | ShaderOp::WorldPos => Err(ShaderConnectReject::UnsupportedTargetPort),

        ShaderOp::Neg
        | ShaderOp::Abs
        | ShaderOp::Sin
        | ShaderOp::Cos
        | ShaderOp::Sqrt
        | ShaderOp::Floor
        | ShaderOp::Ceil
        | ShaderOp::Fract
        | ShaderOp::Saturate
        | ShaderOp::OneMinus
        | ShaderOp::Normalize => check_eq(out_ty, actual),

        ShaderOp::Add
        | ShaderOp::Sub
        | ShaderOp::Div
        | ShaderOp::Min
        | ShaderOp::Max
        | ShaderOp::Pow
        | ShaderOp::Step => check_eq(out_ty, actual),

        ShaderOp::Mul => {
            check_same_or_float(out_ty, actual)?;
            if actual == ShaderValueType::Float && out_ty != ShaderValueType::Float {
                let sibling_cid = if slot == 0 {
                    dst.inputs[1]
                } else {
                    dst.inputs[0]
                };
                if sibling_cid != 0
                    && graph
                        .find_node(sibling_cid)
                        .is_some_and(|s| s.enabled && s.value_type == ShaderValueType::Float)
                {
                    return Err(ShaderConnectReject::TypeMismatch {
                        expected: out_ty.as_str(),
                        actual,
                    });
                }
            }
            Ok(())
        }

        ShaderOp::Lerp => match slot {
            0 | 1 => check_eq(out_ty, actual),
            2 => check_same_or_float(out_ty, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::Clamp => match slot {
            0 => check_eq(out_ty, actual),
            1 | 2 => check_same_or_float(out_ty, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::Smoothstep => match slot {
            0 | 1 => check_same_or_float(out_ty, actual),
            2 => check_eq(out_ty, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::Dot => {
            if !actual.is_vector() {
                return Err(ShaderConnectReject::TypeMismatch {
                    expected: "Vec2|Vec3|Vec4",
                    actual,
                });
            }
            let sibling_cid = if slot == 0 {
                dst.inputs[1]
            } else {
                dst.inputs[0]
            };
            if sibling_cid != 0 {
                if let Some(sib) = graph.find_node(sibling_cid).filter(|s| s.enabled) {
                    if sib.value_type.is_vector() && sib.value_type != actual {
                        return Err(ShaderConnectReject::TypeMismatch {
                            expected: sib.value_type.as_str(),
                            actual,
                        });
                    }
                }
            }
            Ok(())
        }

        ShaderOp::Cross | ShaderOp::Reflect => check_eq(ShaderValueType::Vec3, actual),

        ShaderOp::Length => {
            if actual.is_vector() {
                Ok(())
            } else {
                Err(ShaderConnectReject::TypeMismatch {
                    expected: "Vec2|Vec3|Vec4",
                    actual,
                })
            }
        }

        ShaderOp::MakeVec2 | ShaderOp::MakeVec3 | ShaderOp::MakeVec4 => {
            check_eq(ShaderValueType::Float, actual)
        }

        ShaderOp::ExtractChannel => match actual.channel_count() {
            Some(lanes) if dst.param_u32 < lanes => Ok(()),
            Some(_) => Err(ShaderConnectReject::InvalidChannelIndex),
            None => Err(ShaderConnectReject::TypeMismatch {
                expected: "Vec2|Vec3|Vec4|Color",
                actual,
            }),
        },

        ShaderOp::SampleTex2D => match slot {
            0 => check_eq(ShaderValueType::Texture2D, actual),
            1 => check_eq(ShaderValueType::Vec2, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::ToonRamp => match slot {
            0 | 1 => check_eq(ShaderValueType::Color, actual),
            2 | 3 => check_eq(ShaderValueType::Float, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::RimLight => match slot {
            0 => check_eq(ShaderValueType::Color, actual),
            1..=3 => check_eq(ShaderValueType::Float, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::MatCap => match slot {
            0 => check_eq(ShaderValueType::Texture2D, actual),
            1 => check_eq(ShaderValueType::Color, actual),
            2 | 3 => check_eq(ShaderValueType::Float, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::PbrLighting => match slot {
            0 => check_eq(ShaderValueType::Color, actual),
            1 | 2 => check_eq(ShaderValueType::Float, actual),
            3 => check_eq(ShaderValueType::Vec3, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },

        ShaderOp::SurfaceOut => match slot {
            0 | 1 => check_eq(ShaderValueType::Color, actual),
            2 => check_eq(ShaderValueType::Float, actual),
            3 => check_eq(ShaderValueType::Vec3, actual),
            _ => Err(ShaderConnectReject::UnsupportedTargetPort),
        },
    }
}
