//! Fragment shader body emission from validated [`ShaderGraph`] DAG (s-1049).
//!
//! Guarantees:
//! - Emits all topological DAG nodes (including every `textureSample` from `SampleTex2D` and
//!   `MatCap`) inside strictly uniform control flow BEFORE any screen-door `discard`.
//! - Covers all 45 [`ShaderOp`] variants deterministically without panicking.
//! - Defends final outputs against NaN / Inf via `sanitize_f32` / `sanitize_vec3` and
//!   `aces_tonemap` before optional Linear -> sRGB encoding.
//!
//! Non-guarantees:
//! - Graph validity or budget checking (caller must verify via [`super::emit_wgsl`]).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::scene_store::ComponentId;

use super::super::graph::{ShaderGraph, ShaderGraphNode};
use super::super::types::ShaderOp;
use super::layout::ShaderUniformLayout;
use super::ports::{
    emit_const_expr, helper_suffix, opt_input, req_input, req_input_promoted, resolve_tex_slot,
    splat_literal, wgsl_type_name,
};
use super::WgslEmitError;

/// Write `@group(1)` bindings (`dual_sampler`, `dual_params`, and declared `tex_0..tex_N`).
pub(crate) fn write_group1_bindings(
    graph: &ShaderGraph,
    layout: &ShaderUniformLayout,
    out: &mut String,
) {
    layout.write_wgsl_struct(out);
    out.push_str("@group(1) @binding(0) var dual_sampler: sampler;\n");
    out.push_str("@group(1) @binding(1) var<uniform> dual_params: DualAstParams;\n");
    for tex in &graph.param_schema.textures {
        let binding = 2u32 + tex.tex_slot;
        let _ = writeln!(
            out,
            "@group(1) @binding({binding}) var tex_{}: texture_2d<f32>;",
            tex.tex_slot
        );
    }
    out.push('\n');
}

/// Write `@fragment fn fs_main(...)` evaluating all DAG nodes before `discard`.
pub(crate) fn write_fragment_body(
    graph: &ShaderGraph,
    layout: &ShaderUniformLayout,
    out: &mut String,
) -> Result<(), WgslEmitError> {
    let mut id_to_idx: BTreeMap<ComponentId, usize> = BTreeMap::new();
    for (idx, node) in graph.nodes.iter().enumerate() {
        if node.enabled {
            id_to_idx.insert(node.component_id, idx);
        }
    }

    let mut tex_node_to_slot: BTreeMap<ComponentId, u32> = BTreeMap::new();
    for tex in &graph.param_schema.textures {
        tex_node_to_slot.insert(tex.node_id, tex.tex_slot);
    }

    out.push_str(
        "@fragment\n\
         fn fs_main(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {\n\
         \x20   let n_raw = safe_normalize_vec3(in.world_normal);\n\
         \x20   let in_n = select(-n_raw, n_raw, is_front);\n\
         \x20   let in_v = safe_normalize_vec3(uniforms.camera_pos.xyz - in.world_pos);\n\
         \x20   // Uniform control flow: evaluate entire DAG (including all textureSample calls) before discard.\n",
    );

    let mut surface_albedo: Option<String> = None;
    let mut surface_emission: Option<String> = None;
    let mut surface_alpha: Option<String> = None;

    for &node_idx in &graph.topo_order {
        let Some(node) = graph.nodes.get(node_idx) else {
            return Err(WgslEmitError::UnresolvedNode {
                node_id: 0,
                referenced_id: node_idx as u64,
            });
        };
        if !node.enabled || node.op == ShaderOp::ParamTexture {
            continue;
        }
        if node.op == ShaderOp::SurfaceOut {
            surface_albedo = Some(req_input(graph, &id_to_idx, node, 0)?);
            surface_emission = opt_input(graph, &id_to_idx, node, 1)?;
            surface_alpha = opt_input(graph, &id_to_idx, node, 2)?;
            // Optional normal override is validated by IR; currently evaluated for side-effect-free DAG completeness.
            let _ = opt_input(graph, &id_to_idx, node, 3)?;
            continue;
        }

        let expr = emit_node_expr(graph, layout, &id_to_idx, &tex_node_to_slot, node)?;
        let wgsl_ty = wgsl_type_name(node.value_type);
        let _ = writeln!(out, "    let n_{node_idx}: {wgsl_ty} = {expr};");
    }

    let Some(albedo_expr) = surface_albedo else {
        return Err(WgslEmitError::MissingSurfaceOutput);
    };
    let emission_expr =
        surface_emission.unwrap_or_else(|| "vec4<f32>(0.0, 0.0, 0.0, 0.0)".to_owned());
    let alpha_expr = surface_alpha.unwrap_or_else(|| format!("({albedo_expr}).a"));

    // Non-uniform screen-door opacity dither discard happens strictly AFTER all textureSample calls.
    out.push_str(
        "    let opacity = uniforms.opacity.x;\n\
         \x20   if (opacity < 1.0) {\n\
         \x20       let p = vec2<u32>(u32(in.clip_position.x), u32(in.clip_position.y));\n\
         \x20       if (opacity <= bayer4(p)) {\n\
         \x20           discard;\n\
         \x20       }\n\
         \x20   }\n",
    );

    let _ = writeln!(
        out,
        "    let out_albedo = max(sanitize_vec3(({albedo_expr}).rgb * uniforms.color.rgb), vec3<f32>(0.0));\n\
         \x20   let out_emission = max(sanitize_vec3(({emission_expr}).rgb), vec3<f32>(0.0));\n\
         \x20   var out_rgb = aces_tonemap(out_albedo + out_emission);\n\
         \x20   if (uniforms.opacity.y > 0.5) {{\n\
         \x20       out_rgb = linear_to_srgb(out_rgb);\n\
         \x20   }}\n\
         \x20   let out_alpha = clamp(sanitize_f32({alpha_expr}) * uniforms.color.a, 0.0, 1.0);\n\
         \x20   return vec4<f32>(out_rgb, out_alpha);\n\
         }}"
    );
    Ok(())
}

fn emit_node_expr(
    graph: &ShaderGraph,
    layout: &ShaderUniformLayout,
    id_to_idx: &BTreeMap<ComponentId, usize>,
    tex_node_to_slot: &BTreeMap<ComponentId, u32>,
    node: &ShaderGraphNode,
) -> Result<String, WgslEmitError> {
    let out_ty = node.value_type;
    match node.op {
        ShaderOp::ParamFloat | ShaderOp::ParamColor | ShaderOp::ParamVec4 => {
            let field =
                layout
                    .find_field(&node.name)
                    .ok_or_else(|| WgslEmitError::UnresolvedParam {
                        node_id: node.component_id,
                        name: node.name.clone(),
                    })?;
            Ok(format!("dual_params.{}", field.wgsl_member))
        }
        ShaderOp::ParamTexture | ShaderOp::SurfaceOut => Err(WgslEmitError::UnresolvedNode {
            node_id: node.component_id,
            referenced_id: node.component_id,
        }),
        ShaderOp::Const => emit_const_expr(node),
        ShaderOp::Uv0 => Ok("in.uv0".to_owned()),
        ShaderOp::WorldNormal => Ok("in_n".to_owned()),
        ShaderOp::ViewDir => Ok("in_v".to_owned()),
        ShaderOp::WorldPos => Ok("in.world_pos".to_owned()),

        ShaderOp::Neg => Ok(format!("(-({}))", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Abs => Ok(format!("abs({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Sin => Ok(format!("sin({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Cos => Ok(format!("cos({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Sqrt => Ok(format!(
            "sqrt(max({}, {}))",
            req_input(graph, id_to_idx, node, 0)?,
            splat_literal(out_ty, "0.0")
        )),
        ShaderOp::Floor => Ok(format!("floor({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Ceil => Ok(format!("ceil({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Fract => Ok(format!("fract({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Saturate => Ok(format!(
            "clamp({}, {}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            splat_literal(out_ty, "0.0"),
            splat_literal(out_ty, "1.0")
        )),
        ShaderOp::OneMinus => Ok(format!(
            "({} - ({}))",
            splat_literal(out_ty, "1.0"),
            req_input(graph, id_to_idx, node, 0)?
        )),

        ShaderOp::Add => Ok(format!(
            "({} + {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Sub => Ok(format!(
            "({} - {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Mul => Ok(format!(
            "({} * {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Div => Ok(format!(
            "safe_div_{}({}, {})",
            helper_suffix(out_ty),
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Min => Ok(format!(
            "min({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Max => Ok(format!(
            "max({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Pow => Ok(format!(
            "pow(max({}, {}), clamp({}, {}, {}))",
            req_input(graph, id_to_idx, node, 0)?,
            splat_literal(out_ty, "1e-6"),
            req_input(graph, id_to_idx, node, 1)?,
            splat_literal(out_ty, "-64.0"),
            splat_literal(out_ty, "64.0")
        )),
        ShaderOp::Step => Ok(format!(
            "step({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Lerp => Ok(format!(
            "mix({}, {}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?,
            req_input(graph, id_to_idx, node, 2)?
        )),
        ShaderOp::Clamp => {
            let x = req_input(graph, id_to_idx, node, 0)?;
            let lo = req_input_promoted(graph, id_to_idx, node, 1, out_ty)?;
            let hi = req_input_promoted(graph, id_to_idx, node, 2, out_ty)?;
            Ok(format!("clamp({x}, {lo}, max({lo}, {hi}))"))
        }
        ShaderOp::Smoothstep => {
            let e0 = req_input_promoted(graph, id_to_idx, node, 0, out_ty)?;
            let e1 = req_input_promoted(graph, id_to_idx, node, 1, out_ty)?;
            let x = req_input(graph, id_to_idx, node, 2)?;
            Ok(format!(
                "safe_smoothstep_{}({e0}, {e1}, {x})",
                helper_suffix(out_ty)
            ))
        }

        ShaderOp::Dot => Ok(format!(
            "dot({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Cross => Ok(format!(
            "cross({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::Length => Ok(format!("length({})", req_input(graph, id_to_idx, node, 0)?)),
        ShaderOp::Normalize => Ok(format!(
            "safe_normalize_{}({})",
            helper_suffix(out_ty),
            req_input(graph, id_to_idx, node, 0)?
        )),
        ShaderOp::Reflect => Ok(format!(
            "reflect({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::MakeVec2 => Ok(format!(
            "vec2<f32>({}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?
        )),
        ShaderOp::MakeVec3 => Ok(format!(
            "vec3<f32>({}, {}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?,
            req_input(graph, id_to_idx, node, 2)?
        )),
        ShaderOp::MakeVec4 => Ok(format!(
            "vec4<f32>({}, {}, {}, {})",
            req_input(graph, id_to_idx, node, 0)?,
            req_input(graph, id_to_idx, node, 1)?,
            req_input(graph, id_to_idx, node, 2)?,
            req_input(graph, id_to_idx, node, 3)?
        )),
        ShaderOp::ExtractChannel => {
            let src = req_input(graph, id_to_idx, node, 0)?;
            let swizzle = match node.param_u32 {
                0 => "x",
                1 => "y",
                2 => "z",
                3 => "w",
                _ => {
                    return Err(WgslEmitError::InvalidChannel {
                        node_id: node.component_id,
                        channel: node.param_u32,
                    });
                }
            };
            Ok(format!("({src}).{swizzle}"))
        }

        ShaderOp::SampleTex2D => {
            let slot = resolve_tex_slot(tex_node_to_slot, node, 0)?;
            let uv = opt_input(graph, id_to_idx, node, 1)?.unwrap_or_else(|| "in.uv0".to_owned());
            Ok(format!("textureSample(tex_{slot}, dual_sampler, {uv})"))
        }
        ShaderOp::ToonRamp => {
            let base = req_input(graph, id_to_idx, node, 0)?;
            let shadow = req_input(graph, id_to_idx, node, 1)?;
            let border = opt_input(graph, id_to_idx, node, 2)?.unwrap_or_else(|| "0.5".to_owned());
            let blur = opt_input(graph, id_to_idx, node, 3)?.unwrap_or_else(|| "0.1".to_owned());
            Ok(format!(
                "eval_toon_ramp_block({base}, {shadow}, {border}, {blur}, in_n, in.world_pos)"
            ))
        }
        ShaderOp::RimLight => {
            let col = req_input(graph, id_to_idx, node, 0)?;
            let power = opt_input(graph, id_to_idx, node, 1)?.unwrap_or_else(|| "3.0".to_owned());
            let strength =
                opt_input(graph, id_to_idx, node, 2)?.unwrap_or_else(|| "0.25".to_owned());
            let border = opt_input(graph, id_to_idx, node, 3)?.unwrap_or_else(|| "0.5".to_owned());
            Ok(format!(
                "eval_rim_light_block({col}, {power}, {strength}, {border}, in_n, in_v)"
            ))
        }
        ShaderOp::MatCap => {
            let slot = resolve_tex_slot(tex_node_to_slot, node, 0)?;
            let tint = opt_input(graph, id_to_idx, node, 1)?
                .unwrap_or_else(|| "vec4<f32>(1.0, 1.0, 1.0, 1.0)".to_owned());
            let strength =
                opt_input(graph, id_to_idx, node, 2)?.unwrap_or_else(|| "1.0".to_owned());
            let mask = opt_input(graph, id_to_idx, node, 3)?.unwrap_or_else(|| "1.0".to_owned());
            Ok(format!(
                "eval_matcap_block(textureSample(tex_{slot}, dual_sampler, matcap_uv(in_n, in_v)), {tint}, {strength}, {mask})"
            ))
        }
        ShaderOp::PbrLighting => {
            let base = req_input(graph, id_to_idx, node, 0)?;
            let metallic =
                opt_input(graph, id_to_idx, node, 1)?.unwrap_or_else(|| "0.0".to_owned());
            let roughness =
                opt_input(graph, id_to_idx, node, 2)?.unwrap_or_else(|| "0.5".to_owned());
            let normal = opt_input(graph, id_to_idx, node, 3)?.unwrap_or_else(|| "in_n".to_owned());
            Ok(format!(
                "eval_pbr_lighting_block({base}, {metallic}, {roughness}, {normal}, in_v, in.world_pos)"
            ))
        }
    }
}
