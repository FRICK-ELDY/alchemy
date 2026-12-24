//! Unity lilToon secondary effects (Rim, MatCap, Specular/Reflection) and enum parsers (s-1053).

use alchemy_shared_sim::{
    LilToonCullMode, LilToonMaterialView, LilToonRenderMode, MatCapBlendMode,
    LILTOON_MAX_MATCAP_STRENGTH, LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MAX_RIM_POWER,
    LILTOON_MAX_RIM_STRENGTH, LILTOON_MAX_SPECULAR_STRENGTH, LILTOON_MIN_RIM_POWER,
    LILTOON_MIN_SHADOW_BLUR,
};

use super::contract::{
    map_unity_cull_int, ImportBudget, ImportDiagnostics, ImportWarningKind, LilToonImportValue,
    LilToonTextureRefs, UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS,
};
use super::sanitize::{
    clamp_f32_recorded, clamp_rgba_unit, parse_f32, parse_rgba, parse_texture_ref, parse_toggle,
};
use super::unity_liltoon::FeatureToggles;

/// Handle rim, MatCap, and specular/reflection lilToon properties. Returns `true` if handled.
pub(crate) fn apply_liltoon_effect_property(
    key: &str,
    val: &LilToonImportValue,
    mat: &mut LilToonMaterialView,
    tex: &mut LilToonTextureRefs,
    toggles: &mut FeatureToggles,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> bool {
    match key {
        "_UseRim" => {
            toggles.use_rim = parse_toggle(val, key, diag, budget);
        }
        "_RimColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                let c = clamp_rgba_unit(rgba, mat.rim_color, key, "rim_color", diag, budget);
                mat.rim_color = [c[0], c[1], c[2], 1.0];
                toggles.rim_color_alpha = Some(c[3]);
            }
        }
        "_RimStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                toggles.explicit_rim_strength = true;
                mat.rim_strength = clamp_f32_recorded(
                    v,
                    (0.0, LILTOON_MAX_RIM_STRENGTH),
                    0.0,
                    key,
                    "rim_strength",
                    diag,
                    budget,
                );
            }
        }
        "_RimFresnelPower" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.rim_power = clamp_f32_recorded(
                    v,
                    (LILTOON_MIN_RIM_POWER, LILTOON_MAX_RIM_POWER),
                    4.0,
                    key,
                    "rim_power",
                    diag,
                    budget,
                );
            }
        }
        "_RimBorder" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.rim_border =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.0, key, "rim_border", diag, budget);
            }
        }
        "_RimBlur" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.rim_blur = clamp_f32_recorded(
                    v,
                    (LILTOON_MIN_SHADOW_BLUR, 1.0),
                    1.0,
                    key,
                    "rim_blur",
                    diag,
                    budget,
                );
            }
        }
        "_RimDirStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.rim_dir_mask =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.0, key, "rim_dir_mask", diag, budget);
            }
        }
        "_UseRimShade" => {
            toggles.use_rim_shade = parse_toggle(val, key, diag, budget);
        }
        "_RimShadeStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.rim_shade_strength =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.0, key, "rim_shade_strength", diag, budget);
            }
        }
        "_UseMatCap" => {
            toggles.use_matcap = parse_toggle(val, key, diag, budget);
        }
        "_MatCapTex" => {
            tex.matcap = parse_texture_ref(val, key, diag, budget);
        }
        "_MatCapColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                let c = clamp_rgba_unit(rgba, mat.matcap_color, key, "matcap_color", diag, budget);
                mat.matcap_color = [c[0], c[1], c[2], 1.0];
                toggles.matcap_color_alpha = Some(c[3]);
            }
        }
        "_MatCapBlend" | "_MatCapStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                toggles.explicit_matcap_strength = true;
                mat.matcap_strength = clamp_f32_recorded(
                    v,
                    (0.0, LILTOON_MAX_MATCAP_STRENGTH),
                    0.0,
                    key,
                    "matcap_strength",
                    diag,
                    budget,
                );
            }
        }
        "_MatCapBlendMode" => {
            mat.matcap_blend_mode = parse_matcap_blend_mode(val, key, diag, budget);
        }
        "_MatCapMaskStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.matcap_mask_strength = clamp_f32_recorded(
                    v,
                    (0.0, 1.0),
                    1.0,
                    key,
                    "matcap_mask_strength",
                    diag,
                    budget,
                );
            }
        }
        "_UseReflection" => {
            toggles.use_reflection = parse_toggle(val, key, diag, budget);
        }
        "_ReflectionColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                mat.specular_color = clamp_rgba_unit(
                    rgba,
                    mat.specular_color,
                    key,
                    "specular_color",
                    diag,
                    budget,
                );
            }
        }
        "_Smoothness" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                let s =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.5, key, "specular_border", diag, budget);
                mat.specular_border = s;
                mat.specular_blur = (1.0 - s).clamp(LILTOON_MIN_SHADOW_BLUR, 1.0);
            }
        }
        "_Metallic" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.specular_metallic =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.0, key, "specular_metallic", diag, budget);
            }
        }
        "_SpecularStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                toggles.explicit_specular_strength = true;
                mat.specular_strength = clamp_f32_recorded(
                    v,
                    (0.0, LILTOON_MAX_SPECULAR_STRENGTH),
                    0.0,
                    key,
                    "specular_strength",
                    diag,
                    budget,
                );
            }
        }
        "_UseOutline" => {
            toggles.use_outline = parse_toggle(val, key, diag, budget);
        }
        "_OutlineColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                mat.outline_color =
                    clamp_rgba_unit(rgba, mat.outline_color, key, "outline_color", diag, budget);
            }
        }
        "_OutlineWidth" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                toggles.explicit_outline_width = true;
                let meters = if v.is_finite() {
                    v * UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS
                } else {
                    v
                };
                mat.outline_width = clamp_f32_recorded(
                    meters,
                    (0.0, LILTOON_MAX_OUTLINE_WIDTH),
                    0.0,
                    key,
                    "outline_width",
                    diag,
                    budget,
                );
            }
        }
        "_OutlineWidthMask" => {
            tex.outline_width_mask = parse_texture_ref(val, key, diag, budget);
        }
        "_OutlineFixWidth" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.outline_distance_scale = clamp_f32_recorded(
                    v,
                    (0.0, 1.0),
                    0.0,
                    key,
                    "outline_distance_scale",
                    diag,
                    budget,
                );
            }
        }
        "_OutlineBaseColorMix" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.outline_base_color_mix = clamp_f32_recorded(
                    v,
                    (0.0, 1.0),
                    0.0,
                    key,
                    "outline_base_color_mix",
                    diag,
                    budget,
                );
            }
        }
        "_AlphaMask" => {
            tex.alpha_mask = parse_texture_ref(val, key, diag, budget);
        }
        "_AlphaMaskMode" => {
            toggles.alpha_mask_mode = parse_int_or_round(val);
        }
        "_Cutoff" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.alpha_cutoff =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.5, key, "alpha_cutoff", diag, budget);
            }
        }
        "_Cull" => {
            mat.cull_mode = parse_unity_cull_mode(val, key, diag, budget);
        }
        "_TransparentMode" | "_RenderMode" => {
            toggles.explicit_render_mode = true;
            mat.render_mode = parse_liltoon_render_mode(val, key, diag, budget);
        }
        "_ShaderName" => {
            if let LilToonImportValue::Text(s) = val {
                apply_shader_name_hints(s, mat, toggles, diag, budget);
            }
        }
        _ => return false,
    }
    true
}

fn apply_shader_name_hints(
    shader_name: &str,
    mat: &mut LilToonMaterialView,
    toggles: &mut FeatureToggles,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) {
    let lower = shader_name.to_ascii_lowercase();
    if lower.contains("fur") || lower.contains("refraction") || lower.contains("gem") {
        diag.push_unsupported_key(
            budget.max_diagnostics,
            "_ShaderName",
            ImportWarningKind::UnsupportedFeature,
            format!(
                "lilToon shader variant '{shader_name}' uses unsupported effects; falling back to core lilToon"
            ),
        );
    }
    if !toggles.explicit_render_mode {
        if lower.contains("transparent") || lower.contains("refraction") {
            mat.render_mode = LilToonRenderMode::Transparent;
        } else if lower.contains("cutout") {
            mat.render_mode = LilToonRenderMode::Cutout;
        }
    }
    if lower.contains("outline") && toggles.use_outline.is_none() {
        toggles.use_outline = Some(true);
    }
}

pub(crate) fn parse_int_or_round(val: &LilToonImportValue) -> Option<i64> {
    match val {
        LilToonImportValue::Int(i) => Some(*i),
        LilToonImportValue::Float(f) if f.is_finite() => Some(f.round() as i64),
        _ => None,
    }
}

pub(crate) fn parse_unity_cull_mode(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> LilToonCullMode {
    if let LilToonImportValue::Text(s) = val {
        return match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => LilToonCullMode::Off,
            "front" => LilToonCullMode::Front,
            "back" => LilToonCullMode::Back,
            _ => {
                diag.push_warning(
                    budget.max_diagnostics,
                    key,
                    ImportWarningKind::UnknownEnumValue,
                    format!("unknown Unity _Cull '{s}'; defaulting to Back"),
                );
                LilToonCullMode::Back
            }
        };
    }
    if let Some(raw) = parse_int_or_round(val) {
        if let Some(mode) = map_unity_cull_int(raw) {
            return mode;
        }
    }
    diag.push_warning(
        budget.max_diagnostics,
        key,
        ImportWarningKind::UnknownEnumValue,
        "invalid Unity _Cull enum; defaulting to Back",
    );
    LilToonCullMode::Back
}

pub(crate) fn parse_liltoon_render_mode(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> LilToonRenderMode {
    if let LilToonImportValue::Text(s) = val {
        return match s.trim().to_ascii_lowercase().as_str() {
            "opaque" => LilToonRenderMode::Opaque,
            "cutout" | "mask" => LilToonRenderMode::Cutout,
            "transparent" | "blend" => LilToonRenderMode::Transparent,
            _ => {
                diag.push_warning(
                    budget.max_diagnostics,
                    key,
                    ImportWarningKind::UnknownEnumValue,
                    format!("unknown render mode '{s}'; defaulting to Opaque"),
                );
                LilToonRenderMode::Opaque
            }
        };
    }
    match parse_int_or_round(val) {
        Some(0) => LilToonRenderMode::Opaque,
        Some(1) => LilToonRenderMode::Cutout,
        Some(2) => LilToonRenderMode::Transparent,
        Some(other) => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::UnknownEnumValue,
                format!("unsupported lilToon render mode {other}; defaulting to Opaque"),
            );
            LilToonRenderMode::Opaque
        }
        None => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::TypeMismatch,
                "invalid render mode value; defaulting to Opaque",
            );
            LilToonRenderMode::Opaque
        }
    }
}

pub(crate) fn parse_matcap_blend_mode(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> MatCapBlendMode {
    if let LilToonImportValue::Text(s) = val {
        return match s.trim().to_ascii_lowercase().as_str() {
            "add" | "additive" => MatCapBlendMode::Add,
            "multiply" | "mul" => MatCapBlendMode::Multiply,
            "screen" => MatCapBlendMode::Screen,
            _ => {
                diag.push_warning(
                    budget.max_diagnostics,
                    key,
                    ImportWarningKind::UnknownEnumValue,
                    format!("unknown MatCap blend mode '{s}'; defaulting to Add"),
                );
                MatCapBlendMode::Add
            }
        };
    }
    // Unity lilToon _MatCapBlendMode: 0=Normal, 1=Add, 2=Screen, 3=Multiply.
    match parse_int_or_round(val) {
        Some(1) => MatCapBlendMode::Add,
        Some(2) => MatCapBlendMode::Screen,
        Some(3) => MatCapBlendMode::Multiply,
        Some(0) => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::UnsupportedFeature,
                "lilToon MatCap Normal blend (0) mapped to Add fail-closed",
            );
            MatCapBlendMode::Add
        }
        _ => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::UnknownEnumValue,
                "unknown _MatCapBlendMode value; defaulting to Add",
            );
            MatCapBlendMode::Add
        }
    }
}

pub(crate) fn is_known_unsupported_feature_key(key: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "_Fur",
        "_UseFur",
        "_Refraction",
        "_UseRefraction",
        "_Gem",
        "_UseGem",
        "_AudioLink",
        "_UseAudioLink",
        "_Parallax",
        "_UseParallax",
        "_Anisotropy",
        "_UseAnisotropy",
        "_Dissolve",
        "_Stencil",
        "_DistanceFade",
        "_Backlight",
        "_UseBacklight",
        "_Glitter",
        "_UseGlitter",
        "_MatCap2nd",
        "_UseMatCap2nd",
        "_OutlineTex",
    ];
    PREFIXES.iter().any(|p| key.starts_with(p))
}
