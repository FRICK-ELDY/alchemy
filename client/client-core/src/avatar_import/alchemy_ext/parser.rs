//! Fail-closed parser for `extensions.ALCHEMY_avatar` v1 fields (s-1156).

use std::collections::BTreeMap;

use crate::liltoon_import::json_parse::JsonValue;
use crate::liltoon_import::{map_liltoon_json_object, ImportBudget, LilToonImportResult};

use super::super::contract::{
    AvatarImportBudget, AvatarImportDiagnostics, AvatarImportError, AvatarImportWarningKind,
};
use super::types::{
    AlchemyAvatarExtension, AlchemyExpressionToggleSpec, AlchemyMorphBindingSpec,
    AlchemyOverrideMode, AlchemySubmeshToggleSpec, ALCHEMY_AVATAR_SCHEMA_VERSION,
    MAX_ALCHEMY_EXPRESSIONS, MAX_ALCHEMY_EXPRESSION_BINDINGS, MAX_ALCHEMY_SUBMESH_TOGGLES,
    MAX_EYE_HEIGHT_M, MIN_EYE_HEIGHT_M,
};

/// Parse and quarantine `extensions.ALCHEMY_avatar` if present in `root`.
///
/// Returns `Ok(None)` when no `ALCHEMY_avatar` key is present, `Ok(Some(_))` when valid
/// v1 metadata is decoded, or `Err(AvatarImportError::UnsupportedAlchemySchemaVersion)` fail-closed
/// when `ALCHEMY_avatar` is not a JSON object or `schema_version` is missing/unsupported.
pub(crate) fn parse_alchemy_avatar_extension(
    root: &BTreeMap<String, JsonValue>,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Result<Option<AlchemyAvatarExtension>, AvatarImportError> {
    let Some(raw_ext) = root
        .get("extensions")
        .and_then(JsonValue::as_object)
        .and_then(|e| e.get("ALCHEMY_avatar"))
    else {
        return Ok(None);
    };
    let Some(alch) = raw_ext.as_object() else {
        return Err(AvatarImportError::UnsupportedAlchemySchemaVersion { found: None });
    };

    let version = parse_schema_version(alch)?;
    let eye_height_m = parse_eye_height(alch, budget, diagnostics);
    let liltoon_materials = parse_liltoon_materials(alch, budget, diagnostics);
    let expressions = parse_expressions(alch, budget, diagnostics);
    let exporter_warnings = parse_exporter_warnings(alch, budget);

    Ok(Some(AlchemyAvatarExtension {
        schema_version: version,
        eye_height_m,
        liltoon_materials,
        expressions,
        exporter_warnings,
    }))
}

fn parse_schema_version(alch: &BTreeMap<String, JsonValue>) -> Result<u32, AvatarImportError> {
    let Some(raw) = alch.get("schema_version") else {
        return Err(AvatarImportError::UnsupportedAlchemySchemaVersion { found: None });
    };
    let Some(ver_usize) = raw.as_usize() else {
        return Err(AvatarImportError::UnsupportedAlchemySchemaVersion { found: None });
    };
    if ver_usize != ALCHEMY_AVATAR_SCHEMA_VERSION as usize {
        return Err(AvatarImportError::UnsupportedAlchemySchemaVersion {
            found: i64::try_from(ver_usize).ok(),
        });
    }
    Ok(ALCHEMY_AVATAR_SCHEMA_VERSION)
}

fn parse_eye_height(
    alch: &BTreeMap<String, JsonValue>,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Option<f32> {
    let val = alch
        .get("humanoid")
        .and_then(JsonValue::as_object)
        .and_then(|h| h.get("eye_height_m"))
        .or_else(|| alch.get("eye_height_m"))?;
    let Some(raw) = val.as_f32() else {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::MalformedExtensionField,
            "ALCHEMY_avatar.humanoid.eye_height_m",
            "eye_height_m must be a finite number",
        );
        return None;
    };
    if !raw.is_finite() {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::MalformedExtensionField,
            "ALCHEMY_avatar.humanoid.eye_height_m",
            "non-finite eye_height_m ignored fail-closed",
        );
        return None;
    }
    let clamped = raw.clamp(MIN_EYE_HEIGHT_M, MAX_EYE_HEIGHT_M);
    if (clamped - raw).abs() > f32::EPSILON {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::MalformedExtensionField,
            "ALCHEMY_avatar.humanoid.eye_height_m",
            format!("eye_height_m clamped from {raw} to [{MIN_EYE_HEIGHT_M}, {MAX_EYE_HEIGHT_M}]"),
        );
    }
    Some(clamped)
}

fn parse_liltoon_materials(
    alch: &BTreeMap<String, JsonValue>,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> BTreeMap<usize, LilToonImportResult> {
    let mut out = BTreeMap::new();
    let Some(mats) = alch.get("liltoon_materials").and_then(JsonValue::as_object) else {
        return out;
    };
    let import_budget = ImportBudget {
        max_json_bytes: budget.max_json_bytes,
        max_json_depth: budget.max_json_depth,
        max_diagnostics: budget.max_diagnostics,
        ..ImportBudget::default()
    };

    for (idx, (key, val)) in mats.iter().enumerate() {
        if idx >= import_budget.max_materials {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                "ALCHEMY_avatar.liltoon_materials",
                format!(
                    "liltoon_materials count exceeded budget {}; excess entries truncated",
                    import_budget.max_materials
                ),
            );
            break;
        }
        let Ok(mat_index) = key.parse::<usize>() else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.liltoon_materials.{key}"),
                "material key must be a non-negative integer index",
            );
            continue;
        };
        let Some(mat_obj) = val.as_object() else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.liltoon_materials.{key}"),
                "material entry must be a JSON object",
            );
            continue;
        };
        let mapped = map_liltoon_json_object(None, mat_obj, &import_budget);
        out.insert(mat_index, mapped);
    }
    out
}

fn parse_expressions(
    alch: &BTreeMap<String, JsonValue>,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<AlchemyExpressionToggleSpec> {
    let Some(arr) = alch.get("expressions").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, item) in arr.iter().enumerate() {
        if out.len() >= MAX_ALCHEMY_EXPRESSIONS {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                "ALCHEMY_avatar.expressions",
                format!(
                    "expressions count exceeded cap {MAX_ALCHEMY_EXPRESSIONS}; excess truncated"
                ),
            );
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id_usize) = obj.get("id").and_then(JsonValue::as_usize) else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.expressions[{idx}]"),
                "missing valid non-negative integer `id`",
            );
            continue;
        };
        let Ok(id) = u32::try_from(id_usize) else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.expressions[{idx}]"),
                format!("expression `id` {id_usize} exceeds u32 range"),
            );
            continue;
        };
        let name = obj
            .get("name")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .chars()
            .take(64)
            .collect::<String>();
        let exclusive_group = obj
            .get("exclusive_group")
            .and_then(JsonValue::as_usize)
            .and_then(|v| u8::try_from(v).ok());
        let default_active = obj
            .get("default_active")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let override_blink = obj
            .get("override_blink")
            .and_then(JsonValue::as_str)
            .and_then(AlchemyOverrideMode::from_str_lossy)
            .unwrap_or(AlchemyOverrideMode::None);
        let override_mouth = obj
            .get("override_mouth")
            .and_then(JsonValue::as_str)
            .and_then(AlchemyOverrideMode::from_str_lossy)
            .unwrap_or(AlchemyOverrideMode::None);

        let morph_bindings = parse_morph_bindings(obj, idx, budget, diagnostics);
        let submesh_toggles = parse_submesh_toggles(obj, idx, budget, diagnostics);

        out.push(AlchemyExpressionToggleSpec {
            id,
            name,
            exclusive_group,
            default_active,
            override_blink,
            override_mouth,
            morph_bindings,
            submesh_toggles,
        });
    }
    out
}

fn parse_morph_bindings(
    obj: &BTreeMap<String, JsonValue>,
    expr_idx: usize,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<AlchemyMorphBindingSpec> {
    let Some(arr) = obj.get("morph_bindings").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if out.len() >= MAX_ALCHEMY_EXPRESSION_BINDINGS {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.expressions[{expr_idx}].morph_bindings"),
                format!("morph_bindings exceeded cap {MAX_ALCHEMY_EXPRESSION_BINDINGS}; truncated"),
            );
            break;
        }
        let Some(b_obj) = item.as_object() else {
            continue;
        };
        let Some(target_name) = b_obj
            .get("target_name")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let raw_weight = b_obj
            .get("weight")
            .and_then(JsonValue::as_f32)
            .unwrap_or(1.0);
        let weight = if raw_weight.is_finite() {
            raw_weight.clamp(0.0, 1.0)
        } else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.expressions[{expr_idx}].morph_bindings"),
                "non-finite morph weight clamped to 0.0 fail-closed",
            );
            0.0
        };
        out.push(AlchemyMorphBindingSpec {
            target_name: target_name.chars().take(128).collect(),
            weight,
        });
    }
    out
}

fn parse_submesh_toggles(
    obj: &BTreeMap<String, JsonValue>,
    expr_idx: usize,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<AlchemySubmeshToggleSpec> {
    let Some(arr) = obj.get("submesh_toggles").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if out.len() >= MAX_ALCHEMY_SUBMESH_TOGGLES {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.expressions[{expr_idx}].submesh_toggles"),
                format!("submesh_toggles exceeded cap {MAX_ALCHEMY_SUBMESH_TOGGLES}; truncated"),
            );
            break;
        }
        let Some(s_obj) = item.as_object() else {
            continue;
        };
        let Some(submesh_index) = s_obj.get("submesh_index").and_then(JsonValue::as_usize) else {
            continue;
        };
        if submesh_index >= 64 {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.expressions[{expr_idx}].submesh_toggles"),
                format!("submesh_index {submesh_index} out of 64-bit mask range"),
            );
            continue;
        }
        let visible = s_obj
            .get("visible")
            .and_then(JsonValue::as_bool)
            .unwrap_or(true);
        out.push(AlchemySubmeshToggleSpec {
            submesh_index,
            visible,
        });
    }
    out
}

fn parse_exporter_warnings(
    alch: &BTreeMap<String, JsonValue>,
    budget: &AvatarImportBudget,
) -> Vec<String> {
    let Some(arr) = alch.get("exporter_warnings").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .take(budget.max_diagnostics)
        .filter_map(JsonValue::as_str)
        .map(|s| s.chars().take(256).collect())
        .collect()
}
