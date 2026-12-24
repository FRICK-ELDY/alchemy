//! Unity / VRChat lilToon property map -> Alchemy `LilToonMaterial` deterministic mapper (s-1053).
//!
//! # Guarantees
//! - Pure Rust (`#![forbid(unsafe_code)]`), deterministic regardless of property iteration order.
//! - Feature toggles (`_UseShadow`, `_UseBumpMap`, `_UseRim`, `_UseMatCap`, `_UseReflection`,
//!   `_UseEmission`, `_UseOutline`) are applied consistently after collecting individual values.
//! - Unknown keys and unsupported features (Fur, Refraction, Gem, AudioLink, Stencil, etc.)
//!   never panic; they are recorded in [`ImportDiagnostics`] and ignored fail-closed.
//! - Output [`LilToonImportResult::material`] always satisfies [`LilToonMaterialView::is_valid`].

use std::collections::BTreeMap;

use alchemy_shared_sim::{
    LilToonMaterialView, LILTOON_LIGHT_MAX_LIMIT_CEILING, LILTOON_MAX_NORMAL_SCALE,
    LILTOON_MIN_SHADOW_BLUR,
};

use super::contract::{
    ImportBudget, ImportDiagnostics, ImportSourceKind, ImportWarningKind, LilToonImportError,
    LilToonImportResult, LilToonImportValue, LilToonPropertyMap, LilToonTextureRefs,
    UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS,
};
use super::json_parse::{parse_json_bounded, JsonValue};
use super::sanitize::{
    clamp_emissive_rgba, clamp_f32_recorded, clamp_rgba_unit, clamp_uv_st, finalize_material_view,
    parse_f32, parse_rgba, parse_texture_ref, parse_toggle,
};
use super::unity_liltoon_effects::{
    apply_liltoon_effect_property, is_known_unsupported_feature_key,
};

/// Convert a Unity / VRChat lilToon property map into an Alchemy [`LilToonImportResult`].
#[must_use]
pub fn map_liltoon_properties(
    props: &LilToonPropertyMap,
    budget: &ImportBudget,
) -> LilToonImportResult {
    map_liltoon_properties_named(None, props, budget)
}

/// Convert a JSON object containing Unity / VRChat lilToon properties into an Alchemy
/// [`LilToonImportResult`].
pub fn map_liltoon_json(
    json: &str,
    budget: &ImportBudget,
) -> Result<LilToonImportResult, LilToonImportError> {
    let root = parse_json_bounded(json, budget)?;
    let obj = root.as_object().ok_or(LilToonImportError::RootNotObject)?;
    Ok(map_liltoon_json_object(None, obj, budget))
}

pub(crate) fn map_liltoon_json_object(
    material_name: Option<String>,
    obj: &BTreeMap<String, JsonValue>,
    budget: &ImportBudget,
) -> LilToonImportResult {
    let mut props = LilToonPropertyMap::new();
    let mut name = material_name;
    // Support both flat property maps and `{"name": "...", "properties": {...}}` wrappers.
    let source_map = if let Some(inner) = obj.get("properties").and_then(JsonValue::as_object) {
        if name.is_none() {
            name = obj
                .get("name")
                .and_then(JsonValue::as_str)
                .map(ToOwned::to_owned);
        }
        inner
    } else {
        obj
    };
    for (k, v) in source_map
        .iter()
        .take(budget.max_properties.saturating_add(1))
    {
        props.insert(k.clone(), v.to_import_value());
    }
    map_liltoon_properties_named(name, &props, budget)
}

#[derive(Default)]
pub(crate) struct FeatureToggles {
    pub(crate) use_bump: Option<bool>,
    pub(crate) use_shadow: Option<bool>,
    pub(crate) use_rim: Option<bool>,
    pub(crate) use_rim_shade: Option<bool>,
    pub(crate) use_matcap: Option<bool>,
    pub(crate) use_reflection: Option<bool>,
    pub(crate) use_emission: Option<bool>,
    pub(crate) use_outline: Option<bool>,
    pub(crate) alpha_mask_mode: Option<i64>,
    pub(crate) explicit_shadow_2nd_strength: bool,
    pub(crate) explicit_rim_strength: bool,
    pub(crate) explicit_matcap_strength: bool,
    pub(crate) explicit_specular_strength: bool,
    pub(crate) explicit_render_mode: bool,
    pub(crate) explicit_outline_width: bool,
    pub(crate) rim_color_alpha: Option<f32>,
    pub(crate) matcap_color_alpha: Option<f32>,
}

fn map_liltoon_properties_named(
    material_name: Option<String>,
    props: &LilToonPropertyMap,
    budget: &ImportBudget,
) -> LilToonImportResult {
    let mut mat = LilToonMaterialView {
        // Default lilToon optional effects to off unless enabled/configured by properties.
        rim_strength: 0.0,
        outline_width: 0.0,
        ..LilToonMaterialView::default()
    };
    let mut textures = LilToonTextureRefs::default();
    let mut diag = ImportDiagnostics::default();
    let mut toggles = FeatureToggles::default();

    for (idx, (key, val)) in props.iter().enumerate() {
        if idx >= budget.max_properties {
            diag.push_warning(
                budget.max_diagnostics,
                key.as_str(),
                ImportWarningKind::PropertyBudgetExceeded,
                format!("property count exceeded budget {}", budget.max_properties),
            );
            break;
        }
        apply_liltoon_property(
            key.as_str(),
            val,
            &mut mat,
            &mut textures,
            &mut toggles,
            &mut diag,
            budget,
        );
    }

    apply_feature_toggles(&mut mat, &mut textures, &toggles);

    let material = finalize_material_view(mat, &mut diag, budget);
    LilToonImportResult {
        material_name,
        source_kind: ImportSourceKind::UnityLilToon,
        material,
        textures,
        diagnostics: diag,
    }
}

fn apply_liltoon_property(
    key: &str,
    val: &LilToonImportValue,
    mat: &mut LilToonMaterialView,
    tex: &mut LilToonTextureRefs,
    toggles: &mut FeatureToggles,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) {
    if apply_liltoon_effect_property(key, val, mat, tex, toggles, diag, budget) {
        return;
    }
    match key {
        "_Color" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                mat.base_color =
                    clamp_rgba_unit(rgba, mat.base_color, key, "base_color", diag, budget);
            }
        }
        "_MainTex" => {
            tex.base_color = parse_texture_ref(val, key, diag, budget);
        }
        "_MainTex_ST" => {
            if let Some(st) = parse_rgba(val, key, diag, budget) {
                mat.main_uv_scale_offset =
                    clamp_uv_st(st, key, "main_uv_scale_offset", diag, budget);
            }
        }
        "_UseBumpMap" => {
            toggles.use_bump = parse_toggle(val, key, diag, budget);
        }
        "_BumpMap" => {
            tex.normal = parse_texture_ref(val, key, diag, budget);
        }
        "_BumpScale" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.normal_scale = clamp_f32_recorded(
                    v,
                    (0.0, LILTOON_MAX_NORMAL_SCALE),
                    1.0,
                    key,
                    "normal_scale",
                    diag,
                    budget,
                );
            }
        }
        "_UseShadow" => {
            toggles.use_shadow = parse_toggle(val, key, diag, budget);
        }
        "_ShadowColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                mat.shadow_color =
                    clamp_rgba_unit(rgba, mat.shadow_color, key, "shadow_color", diag, budget);
            }
        }
        "_ShadowBorder" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                // Unity lilToon _ShadowBorder is in 0..=1 (0.5 => N·L = 0). Compute in f64 to avoid f32 overflow.
                let mapped = if v.is_finite() {
                    ((v as f64) * 2.0 - 1.0).clamp(f32::MIN as f64, f32::MAX as f64) as f32
                } else {
                    v
                };
                mat.shadow_border = clamp_f32_recorded(
                    mapped,
                    (-1.0, 1.0),
                    0.0,
                    key,
                    "shadow_border",
                    diag,
                    budget,
                );
            }
        }
        "_ShadowBlur" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.shadow_blur = clamp_f32_recorded(
                    v,
                    (LILTOON_MIN_SHADOW_BLUR, 1.0),
                    0.08,
                    key,
                    "shadow_blur",
                    diag,
                    budget,
                );
            }
        }
        "_ShadowStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.shadow_strength =
                    clamp_f32_recorded(v, (0.0, 1.0), 1.0, key, "shadow_strength", diag, budget);
            }
        }
        "_ShadowStrengthMask" => {
            tex.shadow_mask = parse_texture_ref(val, key, diag, budget);
        }
        "_Shadow2ndColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                let c = clamp_rgba_unit(
                    rgba,
                    mat.shadow_2nd_color,
                    key,
                    "shadow_2nd_color",
                    diag,
                    budget,
                );
                mat.shadow_2nd_color = [c[0], c[1], c[2], 1.0];
                if !toggles.explicit_shadow_2nd_strength {
                    mat.shadow_2nd_strength = c[3];
                }
            }
        }
        "_Shadow2ndStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                toggles.explicit_shadow_2nd_strength = true;
                mat.shadow_2nd_strength = clamp_f32_recorded(
                    v,
                    (0.0, 1.0),
                    0.0,
                    key,
                    "shadow_2nd_strength",
                    diag,
                    budget,
                );
            }
        }
        "_Shadow2ndBorder" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                let mapped = if v.is_finite() {
                    ((v as f64) * 2.0 - 1.0).clamp(f32::MIN as f64, f32::MAX as f64) as f32
                } else {
                    v
                };
                mat.shadow_2nd_border = clamp_f32_recorded(
                    mapped,
                    (-1.0, 1.0),
                    -0.25,
                    key,
                    "shadow_2nd_border",
                    diag,
                    budget,
                );
            }
        }
        "_Shadow2ndBlur" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.shadow_2nd_blur = clamp_f32_recorded(
                    v,
                    (LILTOON_MIN_SHADOW_BLUR, 1.0),
                    0.1,
                    key,
                    "shadow_2nd_blur",
                    diag,
                    budget,
                );
            }
        }
        "_ShadowMainStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.shadow_main_strength = clamp_f32_recorded(
                    v,
                    (0.0, 1.0),
                    1.0,
                    key,
                    "shadow_main_strength",
                    diag,
                    budget,
                );
            }
        }
        "_ShadowEnvStrength" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.ambient_strength =
                    clamp_f32_recorded(v, (0.0, 1.0), 1.0, key, "ambient_strength", diag, budget);
            }
        }
        "_AsUnlit" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.as_unlit =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.0, key, "as_unlit", diag, budget);
            }
        }
        "_LightMinLimit" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.light_min_limit =
                    clamp_f32_recorded(v, (0.0, 1.0), 0.05, key, "light_min_limit", diag, budget);
            }
        }
        "_LightMaxLimit" => {
            if let Some(v) = parse_f32(val, key, diag, budget) {
                mat.light_max_limit = clamp_f32_recorded(
                    v,
                    (0.0, LILTOON_LIGHT_MAX_LIMIT_CEILING),
                    1.0,
                    key,
                    "light_max_limit",
                    diag,
                    budget,
                );
            }
        }
        "_UseEmission" => {
            toggles.use_emission = parse_toggle(val, key, diag, budget);
        }
        "_EmissionColor" => {
            if let Some(rgba) = parse_rgba(val, key, diag, budget) {
                mat.emissive_rgba = clamp_emissive_rgba(rgba, key, "emissive_rgba", diag, budget);
            }
        }
        "_EmissionMap" => {
            tex.emission = parse_texture_ref(val, key, diag, budget);
        }
        _ => {
            if is_known_unsupported_feature_key(key) {
                diag.push_unsupported_key(
                    budget.max_diagnostics,
                    key,
                    ImportWarningKind::UnsupportedFeature,
                    "unsupported lilToon feature ignored fail-closed",
                );
            } else {
                diag.push_unsupported_key(
                    budget.max_diagnostics,
                    key,
                    ImportWarningKind::UnknownProperty,
                    "unknown lilToon property ignored fail-closed",
                );
            }
        }
    }
}

fn apply_feature_toggles(
    mat: &mut LilToonMaterialView,
    tex: &mut LilToonTextureRefs,
    toggles: &FeatureToggles,
) {
    if toggles.use_bump == Some(false) {
        tex.normal = None;
        mat.normal_scale = 0.0;
    }
    if toggles.use_shadow == Some(false) {
        mat.shadow_strength = 0.0;
        mat.shadow_2nd_strength = 0.0;
        tex.shadow_mask = None;
    }
    match toggles.use_rim {
        Some(false) => mat.rim_strength = 0.0,
        Some(true) if !toggles.explicit_rim_strength => {
            mat.rim_strength = toggles.rim_color_alpha.unwrap_or(1.0);
        }
        _ => {}
    }
    if toggles.use_rim_shade == Some(false) {
        mat.rim_shade_strength = 0.0;
    }
    match toggles.use_matcap {
        Some(false) => {
            mat.matcap_strength = 0.0;
            tex.matcap = None;
        }
        Some(true) if !toggles.explicit_matcap_strength => {
            mat.matcap_strength = toggles.matcap_color_alpha.unwrap_or(1.0);
        }
        _ => {}
    }
    match toggles.use_reflection {
        Some(false) => mat.specular_strength = 0.0,
        Some(true) if !toggles.explicit_specular_strength => mat.specular_strength = 1.0,
        _ => {}
    }
    if toggles.use_emission == Some(false) {
        mat.emissive_rgba = [0.0, 0.0, 0.0, 0.0];
        tex.emission = None;
    }
    if toggles.use_outline == Some(false) {
        mat.outline_width = 0.0;
        tex.outline_width_mask = None;
    } else if toggles.use_outline == Some(true) && !toggles.explicit_outline_width {
        mat.outline_width = 0.05 * UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS;
    }
    if toggles.alpha_mask_mode == Some(0) {
        tex.alpha_mask = None;
    }
}
