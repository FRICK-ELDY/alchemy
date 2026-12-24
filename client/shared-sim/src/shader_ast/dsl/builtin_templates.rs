//! Built-in canonical Shader DSL templates for standard lilToon and standard PBS (s-1048).
//!
//! Guarantees:
//! - Both [`builtin_liltoon_dsl`] and [`builtin_pbs_dsl`] are valid, canonical Shader DSL
//!   programs that pass [`super::parse_shader_dsl`] and round-trip deterministically via
//!   [`super::format_shader_dsl`].
//! - Clean-room declarative templates using Alchemy's typed Shader IR blocks (`toon_ramp`,
//!   `rim_light`, `matcap`, `pbr_lighting`) without third-party HLSL source.
//!
//! Non-guarantees:
//! - WGSL code generation or GPU PSO compilation (see s-1049).

#![forbid(unsafe_code)]

/// Canonical built-in Shader DSL template for standard lilToon core shading.
#[must_use]
pub const fn builtin_liltoon_dsl() -> &'static str {
    concat!(
        "param base_color: color = color(1.0, 1.0, 1.0, 1.0);\n",
        "param shadow_color: color = color(0.72, 0.72, 0.82, 1.0);\n",
        "param shadow_border: float = 0.5 range(0.0, 1.0);\n",
        "param shadow_blur: float = 0.1 range(0.0, 1.0);\n",
        "param rim_color: color = color(1.0, 1.0, 1.0, 1.0);\n",
        "param rim_power: float = 3.0 range(0.5, 16.0);\n",
        "param rim_strength: float = 0.25 range(0.0, 4.0);\n",
        "param rim_border: float = 0.5 range(0.0, 1.0);\n",
        "param matcap_tint: color = color(1.0, 1.0, 1.0, 1.0);\n",
        "param matcap_strength: float = 0.0 range(0.0, 4.0);\n",
        "param emission_color: color = color(0.0, 0.0, 0.0, 1.0);\n",
        "tex main_tex;\n",
        "tex matcap_tex;\n",
        "let uv: vec2 = uv0();\n",
        "let tex_col: color = sample_tex2d(main_tex, uv);\n",
        "let albedo_base: color = tex_col * base_color;\n",
        "let shaded: color = toon_ramp(albedo_base, shadow_color, shadow_border, shadow_blur);\n",
        "let rim: color = rim_light(rim_color, rim_power, rim_strength, rim_border);\n",
        "let matcap_col: color = matcap(matcap_tex, matcap_tint, matcap_strength);\n",
        "let lit_rim: color = shaded + rim;\n",
        "let final_col: color = lit_rim + matcap_col;\n",
        "let alpha: float = albedo_base.w;\n",
        "surface {\n",
        "    albedo: final_col,\n",
        "    emission: emission_color,\n",
        "    alpha: alpha,\n",
        "}\n",
    )
}

/// Canonical built-in Shader DSL template for standard PBS (Metallic/Roughness) shading.
#[must_use]
pub const fn builtin_pbs_dsl() -> &'static str {
    concat!(
        "param base_color: color = color(1.0, 1.0, 1.0, 1.0);\n",
        "param metallic: float = 0.0 range(0.0, 1.0);\n",
        "param roughness: float = 0.5 range(0.0, 1.0);\n",
        "param emission_color: color = color(0.0, 0.0, 0.0, 1.0);\n",
        "tex main_tex;\n",
        "let uv: vec2 = uv0();\n",
        "let tex_col: color = sample_tex2d(main_tex, uv);\n",
        "let albedo_base: color = tex_col * base_color;\n",
        "let normal: vec3 = world_normal();\n",
        "let lit: color = pbr_lighting(albedo_base, metallic, roughness, normal);\n",
        "let alpha: float = albedo_base.w;\n",
        "surface {\n",
        "    albedo: lit,\n",
        "    emission: emission_color,\n",
        "    alpha: alpha,\n",
        "    normal: normal,\n",
        "}\n",
    )
}
