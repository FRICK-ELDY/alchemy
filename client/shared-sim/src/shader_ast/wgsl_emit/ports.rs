//! Port resolution, type naming, and constant formatting helpers for WGSL emission (s-1049).
//!
//! Guarantees:
//! - Deterministic `-0.0` normalization and finite-only constant emission.
//! - Fail-closed `WgslEmitError` on unresolved upstream node IDs or non-finite constants.
//!
//! Non-guarantees:
//! - High-level DAG traversal or `fs_main` emission (see [`super::body`]).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use crate::scene_store::ComponentId;

use super::super::graph::{ShaderGraph, ShaderGraphNode};
use super::super::types::ShaderValueType;
use super::WgslEmitError;

pub(crate) fn emit_const_expr(node: &ShaderGraphNode) -> Result<String, WgslEmitError> {
    let lanes = match node.value_type {
        ShaderValueType::Float => 1,
        ShaderValueType::Vec2 => 2,
        ShaderValueType::Vec3 => 3,
        ShaderValueType::Vec4 | ShaderValueType::Color => 4,
        _ => {
            return Err(WgslEmitError::UnresolvedNode {
                node_id: node.component_id,
                referenced_id: node.component_id,
            });
        }
    };
    for &v in &node.const_f32x4[..lanes] {
        if !v.is_finite() {
            return Err(WgslEmitError::NonFiniteConstant {
                node_id: node.component_id,
            });
        }
    }
    let c = node.const_f32x4;
    Ok(match lanes {
        1 => fmt_f32(c[0]),
        2 => format!("vec2<f32>({}, {})", fmt_f32(c[0]), fmt_f32(c[1])),
        3 => format!(
            "vec3<f32>({}, {}, {})",
            fmt_f32(c[0]),
            fmt_f32(c[1]),
            fmt_f32(c[2])
        ),
        _ => format!(
            "vec4<f32>({}, {}, {}, {})",
            fmt_f32(c[0]),
            fmt_f32(c[1]),
            fmt_f32(c[2]),
            fmt_f32(c[3])
        ),
    })
}

pub(crate) fn req_input(
    graph: &ShaderGraph,
    id_to_idx: &BTreeMap<ComponentId, usize>,
    node: &ShaderGraphNode,
    port: usize,
) -> Result<String, WgslEmitError> {
    let src_id = node.inputs[port];
    let Some(&src_idx) = id_to_idx.get(&src_id) else {
        return Err(WgslEmitError::UnresolvedNode {
            node_id: node.component_id,
            referenced_id: src_id,
        });
    };
    if graph.nodes.get(src_idx).is_none() {
        return Err(WgslEmitError::UnresolvedNode {
            node_id: node.component_id,
            referenced_id: src_id,
        });
    }
    Ok(format!("n_{src_idx}"))
}

pub(crate) fn req_input_promoted(
    graph: &ShaderGraph,
    id_to_idx: &BTreeMap<ComponentId, usize>,
    node: &ShaderGraphNode,
    port: usize,
    target_ty: ShaderValueType,
) -> Result<String, WgslEmitError> {
    let src_id = node.inputs[port];
    let Some(&src_idx) = id_to_idx.get(&src_id) else {
        return Err(WgslEmitError::UnresolvedNode {
            node_id: node.component_id,
            referenced_id: src_id,
        });
    };
    let Some(src_node) = graph.nodes.get(src_idx) else {
        return Err(WgslEmitError::UnresolvedNode {
            node_id: node.component_id,
            referenced_id: src_id,
        });
    };
    if src_node.value_type == ShaderValueType::Float && target_ty != ShaderValueType::Float {
        Ok(format!("{}(n_{src_idx})", wgsl_type_name(target_ty)))
    } else {
        Ok(format!("n_{src_idx}"))
    }
}

pub(crate) fn opt_input(
    graph: &ShaderGraph,
    id_to_idx: &BTreeMap<ComponentId, usize>,
    node: &ShaderGraphNode,
    port: usize,
) -> Result<Option<String>, WgslEmitError> {
    let src_id = node.inputs[port];
    if src_id == 0 {
        return Ok(None);
    }
    req_input(graph, id_to_idx, node, port).map(Some)
}

pub(crate) fn resolve_tex_slot(
    tex_node_to_slot: &BTreeMap<ComponentId, u32>,
    node: &ShaderGraphNode,
    port: usize,
) -> Result<u32, WgslEmitError> {
    let src_id = node.inputs[port];
    tex_node_to_slot
        .get(&src_id)
        .copied()
        .ok_or(WgslEmitError::UnresolvedNode {
            node_id: node.component_id,
            referenced_id: src_id,
        })
}

pub(crate) fn wgsl_type_name(ty: ShaderValueType) -> &'static str {
    match ty {
        ShaderValueType::Float => "f32",
        ShaderValueType::Vec2 => "vec2<f32>",
        ShaderValueType::Vec3 => "vec3<f32>",
        ShaderValueType::Vec4 | ShaderValueType::Color => "vec4<f32>",
        ShaderValueType::Texture2D | ShaderValueType::SurfaceOutput => "vec4<f32>",
    }
}

pub(crate) fn helper_suffix(ty: ShaderValueType) -> &'static str {
    match ty {
        ShaderValueType::Float => "f32",
        ShaderValueType::Vec2 => "vec2",
        ShaderValueType::Vec3 => "vec3",
        ShaderValueType::Vec4 | ShaderValueType::Color => "vec4",
        ShaderValueType::Texture2D | ShaderValueType::SurfaceOutput => "vec4",
    }
}

pub(crate) fn splat_literal(ty: ShaderValueType, scalar: &str) -> String {
    match ty {
        ShaderValueType::Float => scalar.to_owned(),
        ShaderValueType::Vec2 => format!("vec2<f32>({scalar})"),
        ShaderValueType::Vec3 => format!("vec3<f32>({scalar})"),
        ShaderValueType::Vec4 | ShaderValueType::Color => format!("vec4<f32>({scalar})"),
        ShaderValueType::Texture2D | ShaderValueType::SurfaceOutput => {
            format!("vec4<f32>({scalar})")
        }
    }
}

fn fmt_f32(v: f32) -> String {
    // Normalize -0.0 -> 0.0 for deterministic WGSL output.
    let v = if v == 0.0 { 0.0 } else { v };
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}
