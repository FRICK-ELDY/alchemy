//! Port auto-pull (`Const`) type inference and `Texture2D` -> `ParamTexture` drop planning
//! for `FluxTool` spatial Shader editing (s-1063).
//!
//! Guarantees:
//! - Single-source-of-truth input port type inference aligned with [`super::port::can_connect_shader_port`].
//! - Default constant values are strictly finite (`[1, 1, 1, 1]` for `Color`, `[0, 0, 0, 0]` otherwise).
//! - Rejects quarantined/disabled nodes, out-of-range ports, and non-arithmetic ports (`Texture2D`,
//!   `SurfaceOutput`) fail-closed when pulling a `ShaderOp::Const`.
//! - Validates `s-905` `Texture2D` (`ComponentRole::Texture`) drops for `ShaderOp::ParamTexture`
//!   fail-closed on non-live, detached, disabled, or non-Texture references.
//!
//! Non-guarantees:
//! - 3D pose computation or `EditSpawnPrefab` encoding (see `client/app/src/dual_editor/`).

#![forbid(unsafe_code)]

use super::super::graph::{ShaderGraph, ShaderGraphNode};
use super::super::types::{ShaderOp, ShaderValueType};
use super::port::{op_shader_input_count, shader_input_field_id};
use super::{ShaderExternalRef, ShaderExternalRefReject, ShaderInputPort};
use crate::scene_store::{ComponentId, ComponentRole, EntityId, SceneStore};

/// Validated `ShaderOp::Const` pull-spawn plan produced by [`plan_shader_pull_input_const`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShaderPullSpawnPlan {
    pub root_entity_id: EntityId,
    pub target_entity_id: EntityId,
    pub target_component_id: ComponentId,
    pub field_id: u32,
    pub value_type: ShaderValueType,
    pub default_const: [f32; 4],
}

/// Fail-closed rejection reason from [`plan_shader_pull_input_const`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderPullSpawnReject {
    NodeNotFound,
    NodeQuarantined,
    NodeDisabled,
    UnsupportedPort,
    InvalidPortType,
}

/// Validated `ShaderOp::ParamTexture` spawn spec produced by [`plan_shader_texture_ref_spawn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderTextureRefSpawnSpec {
    pub texture_component_id: ComponentId,
}

/// Return a finite, type-matching default `SHADER_NODE_CONST_F32X4` for a pulled `Const` node.
#[inline]
#[must_use]
pub const fn default_shader_const_f32x4(value_type: ShaderValueType) -> [f32; 4] {
    match value_type {
        ShaderValueType::Color => [1.0, 1.0, 1.0, 1.0],
        ShaderValueType::Float
        | ShaderValueType::Vec2
        | ShaderValueType::Vec3
        | ShaderValueType::Vec4
        | ShaderValueType::Texture2D
        | ShaderValueType::SurfaceOutput => [0.0, 0.0, 0.0, 0.0],
    }
}

/// Infer the expected [`ShaderValueType`] for input `slot` on `dst` (aligned 1:1 with
/// [`super::port::can_connect_shader_port`]).
#[must_use]
pub fn infer_shader_input_value_type(
    graph: &ShaderGraph,
    dst: &ShaderGraphNode,
    slot: u8,
) -> Option<ShaderValueType> {
    if slot >= op_shader_input_count(dst.op) || !dst.op.accepts_output_type(dst.value_type) {
        return None;
    }
    match dst.op {
        ShaderOp::ParamFloat
        | ShaderOp::ParamColor
        | ShaderOp::ParamVec4
        | ShaderOp::ParamTexture
        | ShaderOp::Const
        | ShaderOp::Uv0
        | ShaderOp::WorldNormal
        | ShaderOp::ViewDir
        | ShaderOp::WorldPos => None,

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
        | ShaderOp::Add
        | ShaderOp::Sub
        | ShaderOp::Mul
        | ShaderOp::Div
        | ShaderOp::Min
        | ShaderOp::Max
        | ShaderOp::Pow
        | ShaderOp::Step => dst.value_type.is_arithmetic().then_some(dst.value_type),

        ShaderOp::Normalize => dst.value_type.is_vector().then_some(dst.value_type),

        ShaderOp::Lerp => match slot {
            0 | 1 => dst.value_type.is_arithmetic().then_some(dst.value_type),
            2 => Some(ShaderValueType::Float),
            _ => None,
        },

        ShaderOp::Clamp | ShaderOp::Smoothstep => {
            dst.value_type.is_arithmetic().then_some(dst.value_type)
        }

        ShaderOp::Dot => {
            let sibling_cid = if slot == 0 {
                dst.inputs[1]
            } else {
                dst.inputs[0]
            };
            if sibling_cid != 0 {
                if let Some(sib) = graph.find_node(sibling_cid).filter(|s| s.enabled) {
                    if sib.value_type.is_vector() {
                        return Some(sib.value_type);
                    }
                }
            }
            Some(ShaderValueType::Vec3)
        }

        ShaderOp::Cross | ShaderOp::Reflect | ShaderOp::Length => Some(ShaderValueType::Vec3),

        ShaderOp::MakeVec2 | ShaderOp::MakeVec3 | ShaderOp::MakeVec4 => {
            Some(ShaderValueType::Float)
        }

        ShaderOp::ExtractChannel => match dst.param_u32 {
            0 | 1 => Some(ShaderValueType::Vec2),
            2 => Some(ShaderValueType::Vec3),
            3 => Some(ShaderValueType::Vec4),
            _ => None,
        },

        ShaderOp::SampleTex2D => match slot {
            0 => Some(ShaderValueType::Texture2D),
            1 => Some(ShaderValueType::Vec2),
            _ => None,
        },

        ShaderOp::ToonRamp => match slot {
            0 | 1 => Some(ShaderValueType::Color),
            2 | 3 => Some(ShaderValueType::Float),
            _ => None,
        },

        ShaderOp::RimLight => match slot {
            0 => Some(ShaderValueType::Color),
            1..=3 => Some(ShaderValueType::Float),
            _ => None,
        },

        ShaderOp::MatCap => match slot {
            0 => Some(ShaderValueType::Texture2D),
            1 => Some(ShaderValueType::Color),
            2 | 3 => Some(ShaderValueType::Float),
            _ => None,
        },

        ShaderOp::PbrLighting => match slot {
            0 => Some(ShaderValueType::Color),
            1 | 2 => Some(ShaderValueType::Float),
            3 => Some(ShaderValueType::Vec3),
            _ => None,
        },

        ShaderOp::SurfaceOut => match slot {
            0 | 1 => Some(ShaderValueType::Color),
            2 => Some(ShaderValueType::Float),
            3 => Some(ShaderValueType::Vec3),
            _ => None,
        },
    }
}

/// Plan spawning a typed `ShaderOp::Const` node when dragging a `ShaderNode` input port into empty
/// space (s-1063). Fails closed on non-arithmetic ports (e.g. `Texture2D`).
pub fn plan_shader_pull_input_const(
    graph: &ShaderGraph,
    dst_cid: ComponentId,
    port: ShaderInputPort,
) -> Result<ShaderPullSpawnPlan, ShaderPullSpawnReject> {
    if graph.quarantined_nodes.binary_search(&dst_cid).is_ok() {
        return Err(ShaderPullSpawnReject::NodeQuarantined);
    }
    let dst = graph
        .find_node(dst_cid)
        .ok_or(ShaderPullSpawnReject::NodeNotFound)?;
    if !dst.enabled {
        return Err(ShaderPullSpawnReject::NodeDisabled);
    }
    let ShaderInputPort::DataIn(slot) = port;
    if slot >= op_shader_input_count(dst.op) {
        return Err(ShaderPullSpawnReject::UnsupportedPort);
    }
    let field_id = shader_input_field_id(slot).ok_or(ShaderPullSpawnReject::UnsupportedPort)?;
    let value_type = infer_shader_input_value_type(graph, dst, slot)
        .ok_or(ShaderPullSpawnReject::InvalidPortType)?;
    if !ShaderOp::Const.accepts_output_type(value_type) {
        return Err(ShaderPullSpawnReject::InvalidPortType);
    }
    Ok(ShaderPullSpawnPlan {
        root_entity_id: dst.root_entity_id,
        target_entity_id: dst.owner_entity_id,
        target_component_id: dst.component_id,
        field_id,
        value_type,
        default_const: default_shader_const_f32x4(value_type),
    })
}

/// Validate spawning a `ShaderOp::ParamTexture` node from a `s-905` `HeldRefGrab` dropped into
/// empty space while `FluxTool` is targeting a `ShaderRoot` (s-1063).
pub fn plan_shader_texture_ref_spawn(
    store: &SceneStore,
    external_ref: ShaderExternalRef,
) -> Result<ShaderTextureRefSpawnSpec, ShaderExternalRefReject> {
    match external_ref {
        ShaderExternalRef::Entity(_) => Err(ShaderExternalRefReject::TypeMismatch),
        ShaderExternalRef::Component {
            owner_entity_id,
            component_id,
            kind,
        } => {
            if owner_entity_id == 0 || component_id == 0 || !store.is_live(owner_entity_id) {
                return Err(ShaderExternalRefReject::ReferenceNotLive);
            }
            let Some(comp) = store.component(component_id) else {
                return Err(ShaderExternalRefReject::ReferenceNotLive);
            };
            if !comp.attached || comp.owner != owner_entity_id || comp.kind != kind {
                return Err(ShaderExternalRefReject::ComponentNotAttached);
            }
            if !comp.enabled {
                return Err(ShaderExternalRefReject::ComponentDisabled);
            }
            if comp.kind.role() != ComponentRole::Texture {
                return Err(ShaderExternalRefReject::TypeMismatch);
            }
            Ok(ShaderTextureRefSpawnSpec {
                texture_component_id: component_id,
            })
        }
    }
}
