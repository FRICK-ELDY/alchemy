//! Pure Rust glTF / VRM 1.0 / VRM 0.x / `ALCHEMY_avatar` JSON metadata parser (s-1149).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - Parses glTF `nodes` hierarchy via [`super::hierarchy`] and resolves Humanoid bones in
//!   deterministic priority order:
//!   `VRMC_vrm` (VRM 1.0) -> `VRM` (VRM 0.x) -> `ALCHEMY_avatar` -> strict generic glTF heuristic.
//!
//! # Non-guarantees
//! - Binary buffer / vertex / skin accessor decoding (handled in `client/app/src/mesh/`).

use std::collections::{BTreeMap, BTreeSet};

use crate::liltoon_import::json_parse::{parse_json_bounded, JsonValue};
use crate::liltoon_import::LilToonImportError;

use super::alchemy_ext::parse_alchemy_avatar_extension;
use super::classify::classify_avatar_structure;
use super::contract::{
    AvatarImportBudget, AvatarImportDiagnostics, AvatarImportError, AvatarImportSourceKind,
    AvatarImportWarningKind, AvatarMetadataSummary, HumanoidBoneMap,
};
use super::generic_names::match_generic_humanoid_bone_name;
use super::hierarchy::{parse_and_validate_nodes, ParsedGltfNode};
use super::humanoid::HumanoidBone;
use super::spring_bone::extract_spring_bones;

/// Parse VRM 1.0 / VRM 0.x / `ALCHEMY_avatar` / generic glTF avatar metadata from a glTF JSON
/// string and classify whether it forms a valid Humanoid avatar.
pub fn parse_avatar_metadata_from_gltf_json(
    gltf_json: &str,
    has_valid_skinned_mesh: bool,
    budget: &AvatarImportBudget,
) -> Result<AvatarMetadataSummary, AvatarImportError> {
    let root_val = parse_json_bounded(gltf_json, &budget.as_json_import_budget())
        .map_err(map_json_parse_error)?;
    let root = root_val
        .as_object()
        .ok_or(AvatarImportError::RootNotObject)?;

    let mut diagnostics = AvatarImportDiagnostics::default();
    let (nodes, max_skeleton_depth) = parse_and_validate_nodes(root, budget, &mut diagnostics)?;
    let parents: Vec<Option<usize>> = nodes.iter().map(|n| n.parent).collect();

    let alchemy_extension = parse_alchemy_avatar_extension(root, budget, &mut diagnostics)?;

    let (source_kind, humanoid_bones, title) =
        resolve_humanoid_and_title(root, &nodes, budget, &mut diagnostics);

    let spring_bones =
        extract_spring_bones(root, &nodes, &humanoid_bones, budget, &mut diagnostics);

    let classification = classify_avatar_structure(
        has_valid_skinned_mesh,
        nodes.len(),
        &parents,
        budget.max_skeleton_depth,
        &humanoid_bones,
        &mut diagnostics,
        budget.max_diagnostics,
    );

    Ok(AvatarMetadataSummary {
        source_kind,
        title,
        node_count: nodes.len(),
        max_skeleton_depth,
        humanoid_bones,
        spring_bones,
        alchemy_extension,
        classification,
        diagnostics,
    })
}

fn map_json_parse_error(err: LilToonImportError) -> AvatarImportError {
    match err {
        LilToonImportError::InputTooLarge { bytes, max_bytes } => {
            AvatarImportError::InputTooLarge { bytes, max_bytes }
        }
        LilToonImportError::NestingTooDeep { max_depth } => {
            AvatarImportError::NestingTooDeep { max_depth }
        }
        LilToonImportError::InvalidJson { offset, message } => {
            AvatarImportError::InvalidJson { offset, message }
        }
        LilToonImportError::RootNotObject | LilToonImportError::TooManyMaterials { .. } => {
            AvatarImportError::RootNotObject
        }
    }
}

fn resolve_humanoid_and_title(
    root: &BTreeMap<String, JsonValue>,
    nodes: &[ParsedGltfNode],
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> (AvatarImportSourceKind, HumanoidBoneMap, Option<String>) {
    let extensions = root.get("extensions").and_then(JsonValue::as_object);

    if let Some(vrmc) = extensions
        .and_then(|e| e.get("VRMC_vrm"))
        .and_then(JsonValue::as_object)
    {
        let title = vrmc
            .get("meta")
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("name"))
            .and_then(JsonValue::as_str)
            .map(ToString::to_string);
        let map = parse_vrm1_humanoid(vrmc, nodes.len(), budget, diagnostics);
        return (AvatarImportSourceKind::Vrm10, map, title);
    }

    if let Some(vrm0) = extensions
        .and_then(|e| e.get("VRM"))
        .and_then(JsonValue::as_object)
    {
        let title = vrm0
            .get("meta")
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("title"))
            .and_then(JsonValue::as_str)
            .map(ToString::to_string);
        let map = parse_vrm0_humanoid(vrm0, nodes.len(), budget, diagnostics);
        return (AvatarImportSourceKind::Vrm0x, map, title);
    }

    if let Some(alch) = extensions
        .and_then(|e| e.get("ALCHEMY_avatar"))
        .and_then(JsonValue::as_object)
    {
        let title = alch
            .get("title")
            .or_else(|| alch.get("name"))
            .and_then(JsonValue::as_str)
            .map(ToString::to_string);
        let map = parse_alchemy_humanoid(alch, nodes.len(), budget, diagnostics);
        return (AvatarImportSourceKind::AlchemyAvatar, map, title);
    }

    let map = parse_generic_gltf_humanoid(nodes, budget, diagnostics);
    let source = if map.is_empty() {
        AvatarImportSourceKind::None
    } else {
        AvatarImportSourceKind::GenericGltfHeuristic
    };
    (source, map, None)
}

fn parse_vrm1_humanoid(
    vrmc: &BTreeMap<String, JsonValue>,
    node_count: usize,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> HumanoidBoneMap {
    let mut map = HumanoidBoneMap::new();
    let mut used_nodes = BTreeSet::new();
    let Some(human_bones) = vrmc
        .get("humanoid")
        .and_then(JsonValue::as_object)
        .and_then(|h| h.get("humanBones"))
        .and_then(JsonValue::as_object)
    else {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::MalformedExtensionField,
            "VRMC_vrm.humanoid.humanBones",
            "missing or non-object humanBones table",
        );
        return map;
    };

    for (bone_name, entry) in human_bones {
        let Some(bone) = HumanoidBone::from_vrm1_name(bone_name) else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::UnknownBoneName,
                format!("VRMC_vrm.humanoid.humanBones.{bone_name}"),
                "unknown VRM 1.0 humanoid bone name",
            );
            continue;
        };
        let Some(node_idx) = entry
            .as_object()
            .and_then(|o| o.get("node"))
            .and_then(JsonValue::as_usize)
        else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("VRMC_vrm.humanoid.humanBones.{bone_name}"),
                "missing integer `node` field",
            );
            continue;
        };
        record_bone_mapping(
            &mut map,
            &mut used_nodes,
            bone,
            node_idx,
            node_count,
            "VRMC_vrm",
            budget,
            diagnostics,
        );
    }

    map
}

fn parse_vrm0_humanoid(
    vrm0: &BTreeMap<String, JsonValue>,
    node_count: usize,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> HumanoidBoneMap {
    let mut map = HumanoidBoneMap::new();
    let mut used_nodes = BTreeSet::new();
    let Some(human_bones) = vrm0
        .get("humanoid")
        .and_then(JsonValue::as_object)
        .and_then(|h| h.get("humanBones"))
        .and_then(JsonValue::as_array)
    else {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::MalformedExtensionField,
            "VRM.humanoid.humanBones",
            "missing or non-array humanBones list",
        );
        return map;
    };

    for (idx, item) in human_bones.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(bone_name) = obj.get("bone").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(bone) = HumanoidBone::from_vrm0_name(bone_name) else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::UnknownBoneName,
                format!("VRM.humanoid.humanBones[{idx}].{bone_name}"),
                "unknown VRM 0.x humanoid bone name",
            );
            continue;
        };
        let Some(node_idx) = obj.get("node").and_then(JsonValue::as_usize) else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("VRM.humanoid.humanBones[{idx}].{bone_name}"),
                "missing valid non-negative integer `node` index",
            );
            continue;
        };
        record_bone_mapping(
            &mut map,
            &mut used_nodes,
            bone,
            node_idx,
            node_count,
            "VRM",
            budget,
            diagnostics,
        );
    }

    map
}

fn parse_alchemy_humanoid(
    alch: &BTreeMap<String, JsonValue>,
    node_count: usize,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> HumanoidBoneMap {
    let mut map = HumanoidBoneMap::new();
    let mut used_nodes = BTreeSet::new();
    let Some(human_bones) = alch
        .get("humanoid")
        .and_then(JsonValue::as_object)
        .and_then(|h| h.get("humanBones"))
        .and_then(JsonValue::as_object)
    else {
        return map;
    };

    for (bone_name, entry) in human_bones {
        let Some(bone) = HumanoidBone::from_vrm1_name(bone_name)
            .or_else(|| match_generic_humanoid_bone_name(bone_name))
        else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::UnknownBoneName,
                format!("ALCHEMY_avatar.humanoid.humanBones.{bone_name}"),
                "unknown ALCHEMY_avatar humanoid bone name",
            );
            continue;
        };
        let node_opt = entry.as_usize().or_else(|| {
            entry
                .as_object()
                .and_then(|o| o.get("node"))
                .and_then(JsonValue::as_usize)
        });
        let Some(node_idx) = node_opt else {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::MalformedExtensionField,
                format!("ALCHEMY_avatar.humanoid.humanBones.{bone_name}"),
                "missing or non-integer `node` field",
            );
            continue;
        };
        record_bone_mapping(
            &mut map,
            &mut used_nodes,
            bone,
            node_idx,
            node_count,
            "ALCHEMY_avatar",
            budget,
            diagnostics,
        );
    }

    map
}

fn parse_generic_gltf_humanoid(
    nodes: &[ParsedGltfNode],
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> HumanoidBoneMap {
    let mut map = HumanoidBoneMap::new();
    let mut used_nodes = BTreeSet::new();
    for (node_idx, node) in nodes.iter().enumerate() {
        let Some(name) = node.name.as_deref() else {
            continue;
        };
        let Some(bone) = match_generic_humanoid_bone_name(name) else {
            continue;
        };
        record_bone_mapping(
            &mut map,
            &mut used_nodes,
            bone,
            node_idx,
            nodes.len(),
            "generic",
            budget,
            diagnostics,
        );
    }
    map
}

#[allow(clippy::too_many_arguments)]
fn record_bone_mapping(
    map: &mut HumanoidBoneMap,
    used_nodes: &mut BTreeSet<usize>,
    bone: HumanoidBone,
    node_idx: usize,
    node_count: usize,
    source_tag: &str,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) {
    if node_idx >= node_count {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::OutOfRangeNodeIndex,
            format!("{source_tag}.{:?}", bone),
            format!("node index {node_idx} out of range (node_count={node_count})"),
        );
        return;
    }
    if let Some(prev_node) = map.get(bone) {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::DuplicateBoneNode,
            format!("{source_tag}.{:?}", bone),
            format!(
                "humanoid bone {:?} already mapped to node {prev_node}; ignoring duplicate mapping to node {node_idx}",
                bone
            ),
        );
        return;
    }
    if !used_nodes.insert(node_idx) {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::DuplicateBoneNode,
            format!("{source_tag}.{:?}", bone),
            format!("node index {node_idx} is already assigned to another humanoid bone"),
        );
    }
    map.insert(bone, node_idx);
}
