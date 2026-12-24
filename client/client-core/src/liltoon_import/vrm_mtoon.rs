//! VRM 1.0 `VRMC_materials_mtoon` and glTF 2.0 material metadata -> Alchemy `LilToonMaterial` mapper (s-1053).
//!
//! # Guarantees
//! - Pure Rust (`#![forbid(unsafe_code)]`), `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - Extracts and maps `VRMC_materials_mtoon` (VRM 1.0), `extras.lilToon` / `extras.liltoon`,
//!   and standard glTF 2.0 PBR material definitions deterministically and fail-closed.
//! - Enforces [`ImportBudget`] caps on input bytes, nesting depth, material count, and diagnostics.
//! - Every returned [`LilToonImportResult::material`] satisfies [`LilToonMaterialView::is_valid`].

use std::collections::BTreeMap;

use alchemy_shared_sim::{
    LilToonMaterialView, MatCapBlendMode, LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MAX_RIM_POWER,
    LILTOON_MIN_RIM_POWER, LILTOON_MIN_SHADOW_BLUR,
};

use super::contract::{
    ImportBudget, ImportDiagnostics, ImportSourceKind, ImportWarningKind, LilToonImportError,
    LilToonImportResult, LilToonTextureRefs, TextureImportRef,
};
use super::gltf_base::{apply_gltf_base_material, read_gltf_tex_index, read_json_vec3};
use super::json_parse::{parse_json_bounded, JsonValue};
use super::sanitize::{clamp_f32_recorded, clamp_rgba_unit, finalize_material_view};
use super::unity_liltoon::map_liltoon_json_object;

/// Map a single glTF 2.0 material JSON object (optionally carrying `extensions.VRMC_materials_mtoon`)
/// into an Alchemy [`LilToonImportResult`].
pub fn map_vrm_mtoon_json(
    json: &str,
    budget: &ImportBudget,
) -> Result<LilToonImportResult, LilToonImportError> {
    let root = parse_json_bounded(json, budget)?;
    let obj = root.as_object().ok_or(LilToonImportError::RootNotObject)?;
    Ok(map_gltf_material_object(obj, budget))
}

/// Extract and map all materials from a glTF 2.0 / GLB JSON document string.
///
/// Selection order per material entry:
/// 1. `extensions.VRMC_materials_mtoon` -> [`ImportSourceKind::VrmMToon10`]
/// 2. `extras.lilToon` or `extras.liltoon` -> [`ImportSourceKind::UnityLilToon`]
/// 3. Standard glTF 2.0 PBR fields -> [`ImportSourceKind::GltfPbrFallback`]
pub fn extract_materials_from_gltf_json(
    gltf_json: &str,
    budget: &ImportBudget,
) -> Result<Vec<LilToonImportResult>, LilToonImportError> {
    let root = parse_json_bounded(gltf_json, budget)?;
    let obj = root.as_object().ok_or(LilToonImportError::RootNotObject)?;
    let Some(materials_val) = obj.get("materials") else {
        return Ok(Vec::new());
    };
    let Some(materials) = materials_val.as_array() else {
        return Err(LilToonImportError::InvalidJson {
            offset: 0,
            message: "glTF 'materials' field must be an array".to_string(),
        });
    };
    if materials.len() > budget.max_materials {
        return Err(LilToonImportError::TooManyMaterials {
            count: materials.len(),
            max_materials: budget.max_materials,
        });
    }
    let mut results = Vec::with_capacity(materials.len());
    for (idx, entry) in materials.iter().enumerate() {
        let Some(mat_obj) = entry.as_object() else {
            return Err(LilToonImportError::InvalidJson {
                offset: 0,
                message: format!("glTF materials[{idx}] must be an object"),
            });
        };
        results.push(map_gltf_material_object(mat_obj, budget));
    }
    Ok(results)
}

fn map_gltf_material_object(
    mat_obj: &BTreeMap<String, JsonValue>,
    budget: &ImportBudget,
) -> LilToonImportResult {
    let material_name = mat_obj
        .get("name")
        .and_then(JsonValue::as_str)
        .map(ToOwned::to_owned);

    let extensions = mat_obj.get("extensions").and_then(JsonValue::as_object);
    let mtoon_ext = extensions
        .and_then(|ext| ext.get("VRMC_materials_mtoon"))
        .and_then(JsonValue::as_object);

    // If no VRMC_materials_mtoon extension is present, check for Unity lilToon metadata in extras.
    if mtoon_ext.is_none() {
        if let Some(extras) = mat_obj.get("extras").and_then(JsonValue::as_object) {
            if let Some(lil) = extras
                .get("lilToon")
                .or_else(|| extras.get("liltoon"))
                .and_then(JsonValue::as_object)
            {
                return map_liltoon_json_object(material_name, lil, budget);
            }
        }
    }

    let mut mat = LilToonMaterialView {
        rim_strength: 0.0,
        outline_width: 0.0,
        ..LilToonMaterialView::default()
    };
    let mut tex = LilToonTextureRefs::default();
    let mut diag = ImportDiagnostics::default();

    apply_gltf_base_material(mat_obj, extensions, &mut mat, &mut tex, &mut diag, budget);

    let source_kind = if let Some(mtoon) = mtoon_ext {
        apply_vrm_mtoon_extension(mtoon, &mut mat, &mut tex, &mut diag, budget);
        ImportSourceKind::VrmMToon10
    } else {
        ImportSourceKind::GltfPbrFallback
    };

    if extensions.is_some_and(|e| e.contains_key("KHR_materials_unlit")) {
        mat.as_unlit = 1.0;
        mat.shadow_strength = 0.0;
    }

    let material = finalize_material_view(mat, &mut diag, budget);
    LilToonImportResult {
        material_name,
        source_kind,
        material,
        textures: tex,
        diagnostics: diag,
    }
}

fn expect_f32(
    val: &JsonValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<f32> {
    let out = val.as_f32();
    if out.is_none() {
        diag.push_warning(
            budget.max_diagnostics,
            key,
            ImportWarningKind::TypeMismatch,
            "expected numeric value",
        );
    }
    out
}

fn expect_vec3(
    val: &JsonValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<[f32; 3]> {
    let out = read_json_vec3(Some(val));
    if out.is_none() {
        diag.push_warning(
            budget.max_diagnostics,
            key,
            ImportWarningKind::TypeMismatch,
            "expected 3-component numeric array",
        );
    }
    out
}

fn apply_vrm_mtoon_extension(
    mtoon: &BTreeMap<String, JsonValue>,
    mat: &mut LilToonMaterialView,
    tex: &mut LilToonTextureRefs,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) {
    let mut outline_mode = "none";
    let mut outline_factor = 0.0_f32;

    for (idx, (key, val)) in mtoon.iter().enumerate() {
        if idx >= budget.max_properties {
            diag.push_warning(
                budget.max_diagnostics,
                key.as_str(),
                ImportWarningKind::PropertyBudgetExceeded,
                format!(
                    "MToon property count exceeded budget {}",
                    budget.max_properties
                ),
            );
            break;
        }
        match key.as_str() {
            "specVersion" => match val.as_str() {
                Some("1.0") => {}
                Some(ver) => diag.push_warning(
                    budget.max_diagnostics,
                    "specVersion",
                    ImportWarningKind::UnsupportedSpecVersion,
                    format!("VRMC_materials_mtoon specVersion '{ver}' != '1.0'"),
                ),
                None => diag.push_warning(
                    budget.max_diagnostics,
                    "specVersion",
                    ImportWarningKind::TypeMismatch,
                    "expected string specVersion",
                ),
            },
            "shadeColorFactor" => {
                if let Some(rgb) = expect_vec3(val, "shadeColorFactor", diag, budget) {
                    mat.shadow_color = clamp_rgba_unit(
                        [rgb[0], rgb[1], rgb[2], 1.0],
                        mat.shadow_color,
                        "shadeColorFactor",
                        "shadow_color",
                        diag,
                        budget,
                    );
                    mat.shadow_strength = 1.0;
                }
            }
            "shadingShiftFactor" => {
                if let Some(shift) = expect_f32(val, "shadingShiftFactor", diag, budget) {
                    // VRM 1.0 MToon: shading = N·L + shadingShiftFactor => border at -shift.
                    let border = if shift.is_finite() { -shift } else { shift };
                    mat.shadow_border = clamp_f32_recorded(
                        border,
                        (-1.0, 1.0),
                        0.0,
                        "shadingShiftFactor",
                        "shadow_border",
                        diag,
                        budget,
                    );
                }
            }
            "shadingToonyFactor" => {
                if let Some(toony) = expect_f32(val, "shadingToonyFactor", diag, budget) {
                    let blur = if toony.is_finite() {
                        1.0 - toony
                    } else {
                        toony
                    };
                    mat.shadow_blur = clamp_f32_recorded(
                        blur,
                        (LILTOON_MIN_SHADOW_BLUR, 1.0),
                        0.1,
                        "shadingToonyFactor",
                        "shadow_blur",
                        diag,
                        budget,
                    );
                }
            }
            "giEqualizationFactor" => {
                if let Some(gi) = expect_f32(val, "giEqualizationFactor", diag, budget) {
                    mat.ambient_strength = clamp_f32_recorded(
                        gi,
                        (0.0, 1.0),
                        0.9,
                        "giEqualizationFactor",
                        "ambient_strength",
                        diag,
                        budget,
                    );
                }
            }
            "matcapFactor" => {
                if let Some(rgb) = expect_vec3(val, "matcapFactor", diag, budget) {
                    mat.matcap_color = clamp_rgba_unit(
                        [rgb[0], rgb[1], rgb[2], 1.0],
                        mat.matcap_color,
                        "matcapFactor",
                        "matcap_color",
                        diag,
                        budget,
                    );
                    mat.matcap_blend_mode = MatCapBlendMode::Add;
                }
            }
            "matcapTexture" => {
                if let Some(idx) = read_gltf_tex_index(Some(val)) {
                    tex.matcap = Some(TextureImportRef::GltfTextureIndex(idx));
                    mat.matcap_strength = 1.0;
                    mat.matcap_blend_mode = MatCapBlendMode::Add;
                } else {
                    diag.push_warning(
                        budget.max_diagnostics,
                        "matcapTexture",
                        ImportWarningKind::MissingTexture,
                        "matcapTexture missing valid texture index",
                    );
                }
            }
            "parametricRimColorFactor" => {
                if let Some(rgb) = expect_vec3(val, "parametricRimColorFactor", diag, budget) {
                    let c = clamp_rgba_unit(
                        [rgb[0], rgb[1], rgb[2], 1.0],
                        mat.rim_color,
                        "parametricRimColorFactor",
                        "rim_color",
                        diag,
                        budget,
                    );
                    mat.rim_color = c;
                    mat.rim_strength = if c[0] > 0.0 || c[1] > 0.0 || c[2] > 0.0 {
                        1.0
                    } else {
                        0.0
                    };
                }
            }
            "parametricRimFresnelPowerFactor" => {
                if let Some(power) =
                    expect_f32(val, "parametricRimFresnelPowerFactor", diag, budget)
                {
                    mat.rim_power = clamp_f32_recorded(
                        power,
                        (LILTOON_MIN_RIM_POWER, LILTOON_MAX_RIM_POWER),
                        5.0,
                        "parametricRimFresnelPowerFactor",
                        "rim_power",
                        diag,
                        budget,
                    );
                }
            }
            "parametricRimLiftFactor" => {
                if let Some(lift) = expect_f32(val, "parametricRimLiftFactor", diag, budget) {
                    mat.rim_border = clamp_f32_recorded(
                        lift,
                        (0.0, 1.0),
                        0.0,
                        "parametricRimLiftFactor",
                        "rim_border",
                        diag,
                        budget,
                    );
                }
            }
            "rimLightingMixFactor" => {
                if let Some(mix) = expect_f32(val, "rimLightingMixFactor", diag, budget) {
                    mat.rim_shade_strength = clamp_f32_recorded(
                        mix,
                        (0.0, 1.0),
                        0.0,
                        "rimLightingMixFactor",
                        "rim_shade_strength",
                        diag,
                        budget,
                    );
                }
            }
            "outlineWidthMode" => match val.as_str() {
                Some("none") => outline_mode = "none",
                Some("worldCoordinates") => outline_mode = "worldCoordinates",
                Some("screenCoordinates") => outline_mode = "screenCoordinates",
                Some(other) => {
                    diag.push_warning(
                        budget.max_diagnostics,
                        "outlineWidthMode",
                        ImportWarningKind::UnknownEnumValue,
                        format!("unknown MToon outlineWidthMode '{other}'; defaulting to none"),
                    );
                    outline_mode = "none";
                }
                None => diag.push_warning(
                    budget.max_diagnostics,
                    "outlineWidthMode",
                    ImportWarningKind::TypeMismatch,
                    "expected string outlineWidthMode",
                ),
            },
            "outlineWidthFactor" => {
                if let Some(w) = expect_f32(val, "outlineWidthFactor", diag, budget) {
                    outline_factor = clamp_f32_recorded(
                        w,
                        (0.0, LILTOON_MAX_OUTLINE_WIDTH),
                        0.0,
                        "outlineWidthFactor",
                        "outline_width",
                        diag,
                        budget,
                    );
                }
            }
            "outlineWidthMultiplyTexture" => {
                if let Some(idx) = read_gltf_tex_index(Some(val)) {
                    tex.outline_width_mask = Some(TextureImportRef::GltfTextureIndex(idx));
                } else {
                    diag.push_warning(
                        budget.max_diagnostics,
                        "outlineWidthMultiplyTexture",
                        ImportWarningKind::MissingTexture,
                        "outlineWidthMultiplyTexture missing valid texture index",
                    );
                }
            }
            "outlineColorFactor" => {
                if let Some(rgb) = expect_vec3(val, "outlineColorFactor", diag, budget) {
                    mat.outline_color = clamp_rgba_unit(
                        [rgb[0], rgb[1], rgb[2], 1.0],
                        mat.outline_color,
                        "outlineColorFactor",
                        "outline_color",
                        diag,
                        budget,
                    );
                }
            }
            "outlineLightingMixFactor" => {
                if let Some(mix) = expect_f32(val, "outlineLightingMixFactor", diag, budget) {
                    mat.outline_base_color_mix = clamp_f32_recorded(
                        mix,
                        (0.0, 1.0),
                        0.0,
                        "outlineLightingMixFactor",
                        "outline_base_color_mix",
                        diag,
                        budget,
                    );
                }
            }
            "transparentWithZWrite"
            | "renderQueueOffsetNumber"
            | "shadeMultiplyTexture"
            | "shadingShiftTexture"
            | "rimMultiplyTexture"
            | "uvAnimationMaskTexture"
            | "uvAnimationScrollXSpeedFactor"
            | "uvAnimationScrollYSpeedFactor"
            | "uvAnimationRotationSpeedFactor" => {
                diag.push_unsupported_key(
                    budget.max_diagnostics,
                    key.as_str(),
                    ImportWarningKind::UnsupportedFeature,
                    "unsupported VRMC_materials_mtoon field ignored fail-closed",
                );
            }
            _ => {
                diag.push_unsupported_key(
                    budget.max_diagnostics,
                    key.as_str(),
                    ImportWarningKind::UnknownProperty,
                    "unknown VRMC_materials_mtoon property ignored fail-closed",
                );
            }
        }
    }

    match outline_mode {
        "worldCoordinates" => {
            mat.outline_width = outline_factor;
            mat.outline_distance_scale = 0.0;
        }
        "screenCoordinates" => {
            mat.outline_width = outline_factor;
            mat.outline_distance_scale = 1.0;
        }
        _ => {
            mat.outline_width = 0.0;
            mat.outline_distance_scale = 0.0;
            tex.outline_width_mask = None;
        }
    }
}
