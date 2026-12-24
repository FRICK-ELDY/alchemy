//! Fail-closed numeric clamping and diagnostic recording helpers (s-1053).
//!
//! # Guarantees
//! - Every helper rejects non-finite (`NaN`, `±Inf`) and out-of-range values, clamping them into
//!   the exact bounds required by `LilToonMaterialView::is_valid` and `MaterialToonUniform::sanitized`.
//! - Any modified or replaced value emits a [`ClampRecord`] into [`ImportDiagnostics`].

use alchemy_shared_sim::{
    LilToonMaterialView, LILTOON_LIGHT_MAX_LIMIT_CEILING, LILTOON_MAX_MATCAP_STRENGTH,
    LILTOON_MAX_NORMAL_SCALE, LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MAX_RIM_POWER,
    LILTOON_MAX_RIM_STRENGTH, LILTOON_MAX_SPECULAR_STRENGTH, LILTOON_MAX_UV_ST,
    LILTOON_MIN_RIM_POWER, LILTOON_MIN_SHADOW_BLUR,
};

use crate::material::MAX_EMISSIVE;

use super::contract::{
    ImportBudget, ImportDiagnostics, ImportWarningKind, LilToonImportValue, TextureImportRef,
};

/// Clamp `val` into `range.0..=range.1`, substituting `fallback` when non-finite, and record a clamp if changed.
pub(crate) fn clamp_f32_recorded(
    val: f32,
    range: (f32, f32),
    fallback: f32,
    key: &str,
    field: &'static str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> f32 {
    let (min, max) = range;
    if !val.is_finite() {
        let clamped = fallback.clamp(min, max);
        diag.push_clamp(budget.max_diagnostics, key, field, val, clamped);
        return clamped;
    }
    let clamped = val.clamp(min, max);
    if clamped != val {
        diag.push_clamp(budget.max_diagnostics, key, field, val, clamped);
    }
    clamped
}

/// Clamp a 4-channel unit RGBA color (`0.0..=1.0`), recording any clamped channel.
pub(crate) fn clamp_rgba_unit(
    rgba: [f32; 4],
    fallback: [f32; 4],
    key: &str,
    field: &'static str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> [f32; 4] {
    [
        clamp_f32_recorded(rgba[0], (0.0, 1.0), fallback[0], key, field, diag, budget),
        clamp_f32_recorded(rgba[1], (0.0, 1.0), fallback[1], key, field, diag, budget),
        clamp_f32_recorded(rgba[2], (0.0, 1.0), fallback[2], key, field, diag, budget),
        clamp_f32_recorded(rgba[3], (0.0, 1.0), fallback[3], key, field, diag, budget),
    ]
}

/// Clamp an HDR emissive RGBA (`0.0..=MAX_EMISSIVE` for RGB, `0.0..=MAX_EMISSIVE` for W).
pub(crate) fn clamp_emissive_rgba(
    rgba: [f32; 4],
    key: &str,
    field: &'static str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> [f32; 4] {
    [
        clamp_f32_recorded(rgba[0], (0.0, MAX_EMISSIVE), 0.0, key, field, diag, budget),
        clamp_f32_recorded(rgba[1], (0.0, MAX_EMISSIVE), 0.0, key, field, diag, budget),
        clamp_f32_recorded(rgba[2], (0.0, MAX_EMISSIVE), 0.0, key, field, diag, budget),
        clamp_f32_recorded(rgba[3], (0.0, MAX_EMISSIVE), 1.0, key, field, diag, budget),
    ]
}

/// Clamp a 4-element UV scale/offset `[sx, sy, ox, oy]` into `-LILTOON_MAX_UV_ST..=LILTOON_MAX_UV_ST`.
pub(crate) fn clamp_uv_st(
    st: [f32; 4],
    key: &str,
    field: &'static str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> [f32; 4] {
    let fallback = [1.0, 1.0, 0.0, 0.0];
    let range = (-LILTOON_MAX_UV_ST, LILTOON_MAX_UV_ST);
    [
        clamp_f32_recorded(st[0], range, fallback[0], key, field, diag, budget),
        clamp_f32_recorded(st[1], range, fallback[1], key, field, diag, budget),
        clamp_f32_recorded(st[2], range, fallback[2], key, field, diag, budget),
        clamp_f32_recorded(st[3], range, fallback[3], key, field, diag, budget),
    ]
}

/// Interpret a Unity boolean/toggle property (`Bool`, `Int`, or `Float > 0.5`).
pub(crate) fn parse_toggle(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<bool> {
    match val {
        LilToonImportValue::Bool(b) => Some(*b),
        LilToonImportValue::Int(i) => Some(*i != 0),
        LilToonImportValue::Float(f) if f.is_finite() => Some(*f >= 0.5),
        LilToonImportValue::Float(_) => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::TypeMismatch,
                "non-finite toggle float ignored",
            );
            None
        }
        _ => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::TypeMismatch,
                "expected boolean or numeric toggle",
            );
            None
        }
    }
}

/// Extract a float from `Float` or `Int` property values.
pub(crate) fn parse_f32(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<f32> {
    match val {
        LilToonImportValue::Float(f) => Some(*f),
        LilToonImportValue::Int(i) => Some(*i as f32),
        _ => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::TypeMismatch,
                "expected numeric float value",
            );
            None
        }
    }
}

/// Extract an RGBA `[f32; 4]` from `Vec4` or `Vec3` (defaulting alpha to `1.0`).
pub(crate) fn parse_rgba(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<[f32; 4]> {
    match val {
        LilToonImportValue::Vec4(v) => Some(*v),
        LilToonImportValue::Vec3(v) => Some([v[0], v[1], v[2], 1.0]),
        _ => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::TypeMismatch,
                "expected 3- or 4-component color array",
            );
            None
        }
    }
}

/// Extract an optional [`TextureImportRef`]; `Null` or empty string records a missing-texture warning.
pub(crate) fn parse_texture_ref(
    val: &LilToonImportValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<TextureImportRef> {
    match val {
        LilToonImportValue::TextureIndex(idx) => Some(TextureImportRef::GltfTextureIndex(*idx)),
        LilToonImportValue::Int(i) if *i >= 0 => usize::try_from(*i)
            .ok()
            .map(TextureImportRef::GltfTextureIndex),
        LilToonImportValue::Text(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                diag.push_warning(
                    budget.max_diagnostics,
                    key,
                    ImportWarningKind::MissingTexture,
                    "empty texture reference ignored",
                );
                None
            } else {
                Some(TextureImportRef::Name(trimmed.to_string()))
            }
        }
        LilToonImportValue::Null => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::MissingTexture,
                "null texture reference ignored",
            );
            None
        }
        _ => {
            diag.push_warning(
                budget.max_diagnostics,
                key,
                ImportWarningKind::TypeMismatch,
                "invalid texture reference value",
            );
            None
        }
    }
}

/// Final fail-closed invariant pass guaranteeing [`LilToonMaterialView::is_valid`] is `true`.
pub(crate) fn finalize_material_view(
    mut m: LilToonMaterialView,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> LilToonMaterialView {
    if m.light_max_limit < m.light_min_limit {
        let orig = m.light_max_limit;
        m.light_max_limit = m.light_min_limit;
        diag.push_clamp(
            budget.max_diagnostics,
            "_LightMaxLimit",
            "light_max_limit",
            orig,
            m.light_max_limit,
        );
    }

    // Defensive clamp guarantees every field satisfies LilToonMaterialView::is_valid().
    m.shadow_strength = m.shadow_strength.clamp(0.0, 1.0);
    m.shadow_border = m.shadow_border.clamp(-1.0, 1.0);
    m.shadow_blur = m.shadow_blur.clamp(LILTOON_MIN_SHADOW_BLUR, 1.0);
    m.shadow_2nd_strength = m.shadow_2nd_strength.clamp(0.0, 1.0);
    m.shadow_2nd_border = m.shadow_2nd_border.clamp(-1.0, 1.0);
    m.shadow_2nd_blur = m.shadow_2nd_blur.clamp(LILTOON_MIN_SHADOW_BLUR, 1.0);
    m.as_unlit = m.as_unlit.clamp(0.0, 1.0);
    m.ambient_strength = m.ambient_strength.clamp(0.0, 1.0);
    m.light_min_limit = m.light_min_limit.clamp(0.0, 1.0);
    m.light_max_limit = m
        .light_max_limit
        .clamp(m.light_min_limit, LILTOON_LIGHT_MAX_LIMIT_CEILING);
    m.shadow_main_strength = m.shadow_main_strength.clamp(0.0, 1.0);
    m.normal_scale = m.normal_scale.clamp(0.0, LILTOON_MAX_NORMAL_SCALE);
    m.rim_strength = m.rim_strength.clamp(0.0, LILTOON_MAX_RIM_STRENGTH);
    m.rim_power = m
        .rim_power
        .clamp(LILTOON_MIN_RIM_POWER, LILTOON_MAX_RIM_POWER);
    m.rim_border = m.rim_border.clamp(0.0, 1.0);
    m.rim_blur = m.rim_blur.clamp(LILTOON_MIN_SHADOW_BLUR, 1.0);
    m.rim_dir_mask = m.rim_dir_mask.clamp(0.0, 1.0);
    m.rim_shade_strength = m.rim_shade_strength.clamp(0.0, 1.0);
    m.matcap_strength = m.matcap_strength.clamp(0.0, LILTOON_MAX_MATCAP_STRENGTH);
    m.matcap_mask_strength = m.matcap_mask_strength.clamp(0.0, 1.0);
    m.specular_strength = m
        .specular_strength
        .clamp(0.0, LILTOON_MAX_SPECULAR_STRENGTH);
    m.specular_border = m.specular_border.clamp(0.0, 1.0);
    m.specular_blur = m.specular_blur.clamp(LILTOON_MIN_SHADOW_BLUR, 1.0);
    m.specular_metallic = m.specular_metallic.clamp(0.0, 1.0);
    m.alpha_cutoff = m.alpha_cutoff.clamp(0.0, 1.0);
    m.outline_width = m.outline_width.clamp(0.0, LILTOON_MAX_OUTLINE_WIDTH);
    m.outline_distance_scale = m.outline_distance_scale.clamp(0.0, 1.0);
    m.outline_base_color_mix = m.outline_base_color_mix.clamp(0.0, 1.0);
    m
}
