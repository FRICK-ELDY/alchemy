//! Standard glTF 2.0 base material field mapping shared by VRM MToon and PBR fallback (s-1053).

use std::collections::BTreeMap;

use alchemy_shared_sim::{
    LilToonCullMode, LilToonMaterialView, LilToonRenderMode, LILTOON_MAX_NORMAL_SCALE,
};

use crate::material::MAX_EMISSIVE;

use super::contract::{
    ImportBudget, ImportDiagnostics, ImportWarningKind, LilToonTextureRefs, TextureImportRef,
};
use super::json_parse::JsonValue;
use super::sanitize::{clamp_emissive_rgba, clamp_f32_recorded, clamp_rgba_unit};

pub(crate) fn apply_gltf_base_material(
    mat_obj: &BTreeMap<String, JsonValue>,
    extensions: Option<&BTreeMap<String, JsonValue>>,
    mat: &mut LilToonMaterialView,
    tex: &mut LilToonTextureRefs,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) {
    if let Some(pbr_val) = mat_obj.get("pbrMetallicRoughness") {
        if let Some(pbr) = pbr_val.as_object() {
            if let Some(v) = pbr.get("baseColorFactor") {
                if let Some(color) = read_json_vec4(Some(v)) {
                    mat.base_color = clamp_rgba_unit(
                        color,
                        mat.base_color,
                        "pbrMetallicRoughness.baseColorFactor",
                        "base_color",
                        diag,
                        budget,
                    );
                } else {
                    diag.push_warning(
                        budget.max_diagnostics,
                        "pbrMetallicRoughness.baseColorFactor",
                        ImportWarningKind::TypeMismatch,
                        "expected 3- or 4-component numeric array",
                    );
                }
            }
            if let Some(v) = pbr.get("baseColorTexture") {
                tex.base_color =
                    parse_gltf_tex_slot(v, "pbrMetallicRoughness.baseColorTexture", diag, budget);
            }
        } else {
            diag.push_warning(
                budget.max_diagnostics,
                "pbrMetallicRoughness",
                ImportWarningKind::TypeMismatch,
                "expected object",
            );
        }
    }

    if let Some(normal_val) = mat_obj.get("normalTexture") {
        if let Some(normal) = normal_val.as_object() {
            tex.normal = parse_gltf_tex_slot(normal_val, "normalTexture", diag, budget);
            if let Some(scale_val) = normal.get("scale") {
                if let Some(scale) = scale_val.as_f32() {
                    mat.normal_scale = clamp_f32_recorded(
                        scale,
                        (0.0, LILTOON_MAX_NORMAL_SCALE),
                        1.0,
                        "normalTexture.scale",
                        "normal_scale",
                        diag,
                        budget,
                    );
                } else {
                    diag.push_warning(
                        budget.max_diagnostics,
                        "normalTexture.scale",
                        ImportWarningKind::TypeMismatch,
                        "expected numeric scale",
                    );
                }
            }
        } else {
            diag.push_warning(
                budget.max_diagnostics,
                "normalTexture",
                ImportWarningKind::MissingTexture,
                "normalTexture is not an object",
            );
        }
    }

    let emissive_strength = match extensions
        .and_then(|e| e.get("KHR_materials_emissive_strength"))
        .and_then(JsonValue::as_object)
        .and_then(|o| o.get("emissiveStrength"))
    {
        Some(v) => match v.as_f32() {
            Some(s) => clamp_f32_recorded(
                s,
                (0.0, MAX_EMISSIVE),
                1.0,
                "KHR_materials_emissive_strength.emissiveStrength",
                "emissive_rgba",
                diag,
                budget,
            ),
            None => {
                diag.push_warning(
                    budget.max_diagnostics,
                    "KHR_materials_emissive_strength.emissiveStrength",
                    ImportWarningKind::TypeMismatch,
                    "expected numeric emissiveStrength",
                );
                1.0
            }
        },
        None => 1.0,
    };

    if let Some(em_val) = mat_obj.get("emissiveFactor") {
        if let Some(emissive) = read_json_vec3(Some(em_val)) {
            if emissive_strength <= 0.0 {
                // Fail-closed: `emissive_rgba[3] <= 0.0` means 1.0x in LilToonMaterial contract,
                // so zero out RGB explicitly when KHR_materials_emissive_strength disables emission.
                mat.emissive_rgba = [0.0, 0.0, 0.0, 0.0];
            } else {
                let raw = [emissive[0], emissive[1], emissive[2], emissive_strength];
                mat.emissive_rgba =
                    clamp_emissive_rgba(raw, "emissiveFactor", "emissive_rgba", diag, budget);
            }
        } else {
            diag.push_warning(
                budget.max_diagnostics,
                "emissiveFactor",
                ImportWarningKind::TypeMismatch,
                "expected 3-component numeric array",
            );
        }
    }

    if let Some(v) = mat_obj.get("emissiveTexture") {
        tex.emission = parse_gltf_tex_slot(v, "emissiveTexture", diag, budget);
    }

    if let Some(v) = mat_obj.get("alphaMode") {
        if let Some(alpha_mode) = v.as_str() {
            mat.render_mode = match alpha_mode {
                "OPAQUE" => LilToonRenderMode::Opaque,
                "MASK" => LilToonRenderMode::Cutout,
                "BLEND" => LilToonRenderMode::Transparent,
                other => {
                    diag.push_warning(
                        budget.max_diagnostics,
                        "alphaMode",
                        ImportWarningKind::UnknownEnumValue,
                        format!("unknown glTF alphaMode '{other}'; defaulting to Opaque"),
                    );
                    LilToonRenderMode::Opaque
                }
            };
        } else {
            diag.push_warning(
                budget.max_diagnostics,
                "alphaMode",
                ImportWarningKind::TypeMismatch,
                "expected string alphaMode",
            );
        }
    }

    if let Some(v) = mat_obj.get("alphaCutoff") {
        if let Some(cutoff) = v.as_f32() {
            mat.alpha_cutoff = clamp_f32_recorded(
                cutoff,
                (0.0, 1.0),
                0.5,
                "alphaCutoff",
                "alpha_cutoff",
                diag,
                budget,
            );
        } else {
            diag.push_warning(
                budget.max_diagnostics,
                "alphaCutoff",
                ImportWarningKind::TypeMismatch,
                "expected numeric alphaCutoff",
            );
        }
    }

    if let Some(v) = mat_obj.get("doubleSided") {
        if let Some(double_sided) = v.as_bool() {
            mat.cull_mode = if double_sided {
                LilToonCullMode::Off
            } else {
                LilToonCullMode::Back
            };
        } else {
            diag.push_warning(
                budget.max_diagnostics,
                "doubleSided",
                ImportWarningKind::TypeMismatch,
                "expected boolean doubleSided",
            );
        }
    }
}

fn parse_gltf_tex_slot(
    val: &JsonValue,
    key: &str,
    diag: &mut ImportDiagnostics,
    budget: &ImportBudget,
) -> Option<TextureImportRef> {
    if let Some(idx) = read_gltf_tex_index(Some(val)) {
        Some(TextureImportRef::GltfTextureIndex(idx))
    } else {
        diag.push_warning(
            budget.max_diagnostics,
            key,
            ImportWarningKind::MissingTexture,
            "texture info missing valid non-negative integer index",
        );
        None
    }
}

pub(crate) fn read_json_vec3(val: Option<&JsonValue>) -> Option<[f32; 3]> {
    let arr = val?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([arr[0].as_f32()?, arr[1].as_f32()?, arr[2].as_f32()?])
}

pub(crate) fn read_json_vec4(val: Option<&JsonValue>) -> Option<[f32; 4]> {
    let arr = val?.as_array()?;
    match arr.len() {
        3 => Some([arr[0].as_f32()?, arr[1].as_f32()?, arr[2].as_f32()?, 1.0]),
        4 => Some([
            arr[0].as_f32()?,
            arr[1].as_f32()?,
            arr[2].as_f32()?,
            arr[3].as_f32()?,
        ]),
        _ => None,
    }
}

pub(crate) fn read_gltf_tex_index(val: Option<&JsonValue>) -> Option<usize> {
    val?.as_object()?.get("index")?.as_usize()
}
