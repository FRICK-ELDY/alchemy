//! Deterministic canonical Shader text DSL formatter (s-1048).
//!
//! Guarantees:
//! - Always produces byte-identical canonical Shader DSL text for a given [`ShaderGraph`].
//! - Normalizes empty, invalid, reserved, or duplicate child-Slot `NODE_NAME`s into
//!   deterministic `n_<component_id>` identifiers (with collision-free suffix if needed).
//! - Section order (`param` -> `tex` -> Kahn-sorted `let` -> `surface`) mirrors
//!   [`super::typecheck`] so `parse_shader_dsl(&format_shader_dsl(&graph)) == Ok(graph)`
//!   for every canonical valid [`ShaderGraph`].
//!
//! Non-guarantees:
//! - Preserving user comments, custom whitespace, or original inline expression grouping.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::scene_store::ComponentId;

use super::super::graph::{ShaderGraph, ShaderGraphNode};
use super::super::schema::is_valid_shader_ident;
use super::super::types::{ShaderOp, ShaderValueType};
use super::parser::is_reserved_identifier;

const DEFAULT_PARAM_RANGE: [f32; 4] = [0.0, 1.0, 0.0, 0.0];

/// Format a [`ShaderGraph`] into deterministic canonical Shader text DSL.
#[must_use]
pub fn format_shader_dsl(graph: &ShaderGraph) -> String {
    let names = build_normalized_names(graph);
    let mut out = String::with_capacity(graph.nodes.len().saturating_mul(64));

    // Section 1: `param` (ParamFloat / ParamColor / ParamVec4) in ascending component_id order.
    for node in &graph.nodes {
        if !node.enabled || !node.op.is_value_param() {
            continue;
        }
        let name = name_of(&names, node.component_id);
        let default_str = format_const(node.value_type, node.const_f32x4);
        let range_str = format_param_range(node.op, node.param_range);
        let _ = writeln!(
            out,
            "param {name}: {} = {default_str}{range_str};",
            format_type(node.value_type)
        );
    }

    // Section 2: `tex` (ParamTexture) in ascending component_id order.
    for node in &graph.nodes {
        if !node.enabled || !node.op.is_texture_param() {
            continue;
        }
        let name = name_of(&names, node.component_id);
        if node.texture_ref != 0 {
            let _ = writeln!(out, "tex {name} = comp({});", node.texture_ref);
        } else {
            let _ = writeln!(out, "tex {name};");
        }
    }

    // Section 3: `let` (pure Dataflow nodes) in deterministic Kahn topological order.
    for &idx in &graph.topo_order {
        let Some(node) = graph.nodes.get(idx) else {
            continue;
        };
        if !node.enabled
            || node.op.is_value_param()
            || node.op.is_texture_param()
            || node.op == ShaderOp::SurfaceOut
        {
            continue;
        }
        let name = name_of(&names, node.component_id);
        let expr = format_dataflow_expr(node, &names);
        let _ = writeln!(
            out,
            "let {name}: {} = {expr};",
            format_type(node.value_type)
        );
    }

    // Section 4: `surface` (unique enabled SurfaceOut) if present.
    if let Some(surface_idx) = graph.surface_output_idx {
        if let Some(node) = graph.nodes.get(surface_idx) {
            if node.enabled && node.op == ShaderOp::SurfaceOut {
                let _ = writeln!(out, "surface {{");
                if node.inputs[0] != 0 {
                    let _ = writeln!(out, "    albedo: {},", name_of(&names, node.inputs[0]));
                }
                if node.inputs[1] != 0 {
                    let _ = writeln!(out, "    emission: {},", name_of(&names, node.inputs[1]));
                }
                if node.inputs[2] != 0 {
                    let _ = writeln!(out, "    alpha: {},", name_of(&names, node.inputs[2]));
                }
                if node.inputs[3] != 0 {
                    let _ = writeln!(out, "    normal: {},", name_of(&names, node.inputs[3]));
                }
                let _ = writeln!(out, "}}");
            }
        }
    }

    out
}

fn is_named_node(op: ShaderOp) -> bool {
    op != ShaderOp::SurfaceOut
}

fn build_normalized_names(graph: &ShaderGraph) -> BTreeMap<ComponentId, String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for node in &graph.nodes {
        if node.enabled && is_named_node(node.op) && is_valid_dsl_ident(&node.name) {
            *counts.entry(node.name.as_str()).or_insert(0) += 1;
        }
    }

    let mut assigned: BTreeMap<ComponentId, String> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();

    for node in &graph.nodes {
        if node.enabled
            && is_named_node(node.op)
            && is_valid_dsl_ident(&node.name)
            && counts.get(node.name.as_str()) == Some(&1)
        {
            assigned.insert(node.component_id, node.name.clone());
            taken.insert(node.name.clone());
        }
    }

    for node in &graph.nodes {
        if !node.enabled || !is_named_node(node.op) || assigned.contains_key(&node.component_id) {
            continue;
        }
        let mut candidate = format!("n_{}", node.component_id);
        if taken.contains(&candidate) {
            let mut suffix = 1u32;
            loop {
                let alt = format!("n_{}_{suffix}", node.component_id);
                if !taken.contains(&alt) {
                    candidate = alt;
                    break;
                }
                suffix = suffix.saturating_add(1);
            }
        }
        taken.insert(candidate.clone());
        assigned.insert(node.component_id, candidate);
    }

    assigned
}

fn is_valid_dsl_ident(s: &str) -> bool {
    is_valid_shader_ident(s) && !is_reserved_identifier(s)
}

fn name_of(names: &BTreeMap<ComponentId, String>, cid: ComponentId) -> String {
    names
        .get(&cid)
        .cloned()
        .unwrap_or_else(|| format!("n_{cid}"))
}

fn format_type(ty: ShaderValueType) -> &'static str {
    match ty {
        ShaderValueType::Float => "float",
        ShaderValueType::Vec2 => "vec2",
        ShaderValueType::Vec3 => "vec3",
        ShaderValueType::Vec4 => "vec4",
        ShaderValueType::Color => "color",
        ShaderValueType::Texture2D => "tex2d",
        ShaderValueType::SurfaceOutput => "surface",
    }
}

fn format_f32(v: f32) -> String {
    let norm = if v == 0.0 { 0.0 } else { v };
    let s = norm.to_string();
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

fn format_const(ty: ShaderValueType, v: [f32; 4]) -> String {
    match ty {
        ShaderValueType::Float => format_f32(v[0]),
        ShaderValueType::Vec2 => format!("vec2({}, {})", format_f32(v[0]), format_f32(v[1])),
        ShaderValueType::Vec3 => format!(
            "vec3({}, {}, {})",
            format_f32(v[0]),
            format_f32(v[1]),
            format_f32(v[2])
        ),
        ShaderValueType::Vec4 => format!(
            "vec4({}, {}, {}, {})",
            format_f32(v[0]),
            format_f32(v[1]),
            format_f32(v[2]),
            format_f32(v[3])
        ),
        ShaderValueType::Color => format!(
            "color({}, {}, {}, {})",
            format_f32(v[0]),
            format_f32(v[1]),
            format_f32(v[2]),
            format_f32(v[3])
        ),
        ShaderValueType::Texture2D | ShaderValueType::SurfaceOutput => format_f32(v[0]),
    }
}

fn format_param_range(op: ShaderOp, r: [f32; 4]) -> String {
    let is_default = r == DEFAULT_PARAM_RANGE;
    if op != ShaderOp::ParamFloat && is_default {
        return String::new();
    }
    if r[3] != 0.0 {
        format!(
            " range({}, {}, {}, {})",
            format_f32(r[0]),
            format_f32(r[1]),
            format_f32(r[2]),
            format_f32(r[3])
        )
    } else if r[2] != 0.0 {
        format!(
            " range({}, {}, {})",
            format_f32(r[0]),
            format_f32(r[1]),
            format_f32(r[2])
        )
    } else {
        format!(" range({}, {})", format_f32(r[0]), format_f32(r[1]))
    }
}

fn format_optional_call(
    func: &str,
    inputs: [ComponentId; 4],
    min_required: usize,
    max_ports: usize,
    names: &BTreeMap<ComponentId, String>,
) -> String {
    let mut last_non_zero = min_required;
    for (idx, &cid) in inputs.iter().enumerate().take(max_ports) {
        if cid != 0 && idx + 1 > last_non_zero {
            last_non_zero = idx + 1;
        }
    }
    let mut parts = Vec::with_capacity(last_non_zero);
    for &cid in inputs.iter().take(last_non_zero) {
        if cid == 0 {
            parts.push("_".to_owned());
        } else {
            parts.push(name_of(names, cid));
        }
    }
    format!("{func}({})", parts.join(", "))
}

fn format_dataflow_expr(node: &ShaderGraphNode, names: &BTreeMap<ComponentId, String>) -> String {
    let a = || name_of(names, node.inputs[0]);
    let b = || name_of(names, node.inputs[1]);
    let c = || name_of(names, node.inputs[2]);
    let d = || name_of(names, node.inputs[3]);

    match node.op {
        ShaderOp::Const => format_const(node.value_type, node.const_f32x4),
        ShaderOp::Uv0 => "uv0()".to_owned(),
        ShaderOp::WorldNormal => "world_normal()".to_owned(),
        ShaderOp::ViewDir => "view_dir()".to_owned(),
        ShaderOp::WorldPos => "world_pos()".to_owned(),
        ShaderOp::Add => format!("{} + {}", a(), b()),
        ShaderOp::Sub => format!("{} - {}", a(), b()),
        ShaderOp::Mul => format!("{} * {}", a(), b()),
        ShaderOp::Div => format!("{} / {}", a(), b()),
        ShaderOp::Neg => format!("-{}", a()),
        ShaderOp::Abs => format!("abs({})", a()),
        ShaderOp::Sin => format!("sin({})", a()),
        ShaderOp::Cos => format!("cos({})", a()),
        ShaderOp::Sqrt => format!("sqrt({})", a()),
        ShaderOp::Floor => format!("floor({})", a()),
        ShaderOp::Ceil => format!("ceil({})", a()),
        ShaderOp::Fract => format!("fract({})", a()),
        ShaderOp::Saturate => format!("saturate({})", a()),
        ShaderOp::OneMinus => format!("one_minus({})", a()),
        ShaderOp::Min => format!("min({}, {})", a(), b()),
        ShaderOp::Max => format!("max({}, {})", a(), b()),
        ShaderOp::Pow => format!("pow({}, {})", a(), b()),
        ShaderOp::Step => format!("step({}, {})", a(), b()),
        ShaderOp::Lerp => format!("lerp({}, {}, {})", a(), b(), c()),
        ShaderOp::Clamp => format!("clamp({}, {}, {})", a(), b(), c()),
        ShaderOp::Smoothstep => format!("smoothstep({}, {}, {})", a(), b(), c()),
        ShaderOp::Dot => format!("dot({}, {})", a(), b()),
        ShaderOp::Cross => format!("cross({}, {})", a(), b()),
        ShaderOp::Length => format!("length({})", a()),
        ShaderOp::Normalize => format!("normalize({})", a()),
        ShaderOp::Reflect => format!("reflect({}, {})", a(), b()),
        ShaderOp::MakeVec2 => format!("vec2({}, {})", a(), b()),
        ShaderOp::MakeVec3 => format!("vec3({}, {}, {})", a(), b(), c()),
        ShaderOp::MakeVec4 => {
            let ctor = if node.value_type == ShaderValueType::Color {
                "color"
            } else {
                "vec4"
            };
            format!("{ctor}({}, {}, {}, {})", a(), b(), c(), d())
        }
        ShaderOp::ExtractChannel => {
            let ch = match node.param_u32 {
                0 => "x",
                1 => "y",
                2 => "z",
                _ => "w",
            };
            format!("{}.{ch}", a())
        }
        ShaderOp::SampleTex2D => format_optional_call("sample_tex2d", node.inputs, 1, 2, names),
        ShaderOp::ToonRamp => format_optional_call("toon_ramp", node.inputs, 2, 4, names),
        ShaderOp::RimLight => format_optional_call("rim_light", node.inputs, 1, 4, names),
        ShaderOp::MatCap => format_optional_call("matcap", node.inputs, 1, 4, names),
        ShaderOp::PbrLighting => format_optional_call("pbr_lighting", node.inputs, 1, 4, names),
        ShaderOp::ParamFloat
        | ShaderOp::ParamColor
        | ShaderOp::ParamVec4
        | ShaderOp::ParamTexture
        | ShaderOp::SurfaceOut => format_const(node.value_type, node.const_f32x4),
    }
}
