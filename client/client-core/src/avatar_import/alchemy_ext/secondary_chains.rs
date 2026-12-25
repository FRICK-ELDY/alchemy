//! Tree-preserving VRC PhysBone `secondary_chains` extraction for `ALCHEMY_avatar` v1 (s-1156).

use std::collections::{BTreeMap, BTreeSet};

use alchemy_shared_sim::avatar_rig::AvatarAnchorKind;

use crate::liltoon_import::json_parse::JsonValue;

use super::super::contract::{
    AvatarImportBudget, AvatarImportDiagnostics, AvatarImportWarningKind, HumanoidBoneMap,
    SpringBoneJointSpec, SpringBoneSpec,
};
use super::super::hierarchy::ParsedGltfNode;
use super::super::spring_bone::{
    estimate_rest_length, parse_gravity_dir_array, record_spring_truncation, resolve_chain_anchor,
    sanitize_clamped, stiffness_to_compliance, DEFAULT_DAMPING, DEFAULT_GRAVITY_POWER,
    DEFAULT_STIFFNESS,
};

/// Extract VRC PhysBone-derived `secondary_chains` from `ALCHEMY_avatar` v1 into [`SpringBoneSpec`]
/// entries ready for `shared-sim::avatar_rig::AvatarRigBuffer`.
///
/// Preserves branching bone hierarchies by resolving each joint's `parent_in_chain` from the
/// validated glTF node tree rather than forcing a flat linear chain.
pub(crate) fn extract_alchemy_secondary_chains(
    chains: &[JsonValue],
    nodes: &[ParsedGltfNode],
    humanoid: &HumanoidBoneMap,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<SpringBoneSpec> {
    let mut out = Vec::new();
    let mut total_joints = 0usize;

    for (c_idx, chain_val) in chains.iter().enumerate() {
        let Some(chain) = chain_val.as_object() else {
            continue;
        };
        let name = chain
            .get("name")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let Some(root_node) = chain.get("root_node").and_then(JsonValue::as_usize) else {
            continue;
        };
        if root_node >= nodes.len() {
            diagnostics.push_warning(
                budget.max_diagnostics,
                AvatarImportWarningKind::OutOfRangeNodeIndex,
                format!("ALCHEMY_avatar.secondary_chains[{c_idx}].root_node"),
                format!("node index {root_node} out of range"),
            );
            continue;
        }
        let stiffness = sanitize_clamped(
            chain.get("stiffness").and_then(JsonValue::as_f32),
            DEFAULT_STIFFNESS,
            0.0,
            4.0,
            "stiffness",
            budget,
            diagnostics,
        );
        let damping = sanitize_clamped(
            chain.get("damping").and_then(JsonValue::as_f32),
            DEFAULT_DAMPING,
            0.0,
            1.0,
            "damping",
            budget,
            diagnostics,
        );
        let gravity_power = sanitize_clamped(
            chain.get("gravity").and_then(JsonValue::as_f32),
            DEFAULT_GRAVITY_POWER,
            0.0,
            4.0,
            "gravity",
            budget,
            diagnostics,
        );
        // `limit_angle` is validated and clamped for schema hygiene; AvatarRigBuffer currently
        // uses XPBD distance compliance without angular cone limits (non-guarantee).
        let _validated_limit_angle = sanitize_clamped(
            chain.get("limit_angle").and_then(JsonValue::as_f32),
            90.0,
            0.0,
            180.0,
            "limit_angle",
            budget,
            diagnostics,
        );
        let gravity_dir = parse_gravity_dir_array(chain.get("gravity_dir"));

        let mut chain_joints = Vec::new();
        if let Some(explicit_nodes) = chain.get("nodes").and_then(JsonValue::as_array) {
            let mut node_to_chain_idx: BTreeMap<usize, usize> = BTreeMap::new();
            for (n_idx, nv) in explicit_nodes.iter().enumerate() {
                let Some(node_index) = nv.as_usize() else {
                    continue;
                };
                if node_index >= nodes.len() {
                    diagnostics.push_warning(
                        budget.max_diagnostics,
                        AvatarImportWarningKind::OutOfRangeNodeIndex,
                        format!("ALCHEMY_avatar.secondary_chains[{c_idx}].nodes[{n_idx}]"),
                        format!("node index {node_index} out of range"),
                    );
                    continue;
                }
                if node_to_chain_idx.contains_key(&node_index) {
                    continue;
                }
                if total_joints >= budget.max_spring_bones {
                    record_spring_truncation(
                        budget,
                        diagnostics,
                        "ALCHEMY_avatar.secondary_chains",
                    );
                    continue;
                }
                // Preserve branching PhysBone hierarchy using the validated glTF node parent.
                let parent_in_chain = nodes[node_index]
                    .parent
                    .and_then(|p| node_to_chain_idx.get(&p).copied());
                let my_idx = chain_joints.len();
                node_to_chain_idx.insert(node_index, my_idx);
                chain_joints.push(SpringBoneJointSpec {
                    node_index,
                    parent_in_chain,
                    rest_length_m: estimate_rest_length(nodes, node_index),
                    stiffness,
                    damping,
                    gravity_power,
                    gravity_dir,
                    xpbd_compliance: stiffness_to_compliance(stiffness),
                });
                total_joints += 1;
            }
        } else {
            let mut stack: Vec<(usize, Option<usize>)> = vec![(root_node, None)];
            let mut visited = BTreeSet::new();
            while let Some((node_index, parent_in_chain)) = stack.pop() {
                if !visited.insert(node_index) {
                    continue;
                }
                if total_joints >= budget.max_spring_bones {
                    record_spring_truncation(
                        budget,
                        diagnostics,
                        "ALCHEMY_avatar.secondary_chains",
                    );
                    continue;
                }
                let my_idx = chain_joints.len();
                chain_joints.push(SpringBoneJointSpec {
                    node_index,
                    parent_in_chain,
                    rest_length_m: estimate_rest_length(nodes, node_index),
                    stiffness,
                    damping,
                    gravity_power,
                    gravity_dir,
                    xpbd_compliance: stiffness_to_compliance(stiffness),
                });
                total_joints += 1;
                for &child in nodes[node_index].children.iter().rev() {
                    if child < nodes.len() {
                        stack.push((child, Some(my_idx)));
                    }
                }
            }
        }

        if let Some(first) = chain_joints.first() {
            let (resolved_anchor, resolved_node) =
                resolve_chain_anchor(first.node_index, nodes, humanoid);
            let explicit_anchor = chain
                .get("anchor_kind")
                .and_then(JsonValue::as_str)
                .and_then(parse_anchor_kind);
            let (anchor_kind, anchor_node_index) = match explicit_anchor {
                Some(kind) if kind != resolved_anchor => {
                    (kind, humanoid_node_for_anchor(kind, humanoid))
                }
                _ => (resolved_anchor, resolved_node),
            };
            out.push(SpringBoneSpec {
                name,
                anchor_kind,
                anchor_node_index,
                joints: chain_joints,
            });
        }
    }

    out
}

fn humanoid_node_for_anchor(kind: AvatarAnchorKind, humanoid: &HumanoidBoneMap) -> Option<usize> {
    use super::super::humanoid::HumanoidBone;
    match kind {
        AvatarAnchorKind::Head => humanoid.get(HumanoidBone::Head),
        AvatarAnchorKind::LeftHand => humanoid.get(HumanoidBone::LeftHand),
        AvatarAnchorKind::RightHand => humanoid.get(HumanoidBone::RightHand),
        AvatarAnchorKind::Root | AvatarAnchorKind::Extra(_) => humanoid.get(HumanoidBone::Hips),
    }
}

fn parse_anchor_kind(s: &str) -> Option<AvatarAnchorKind> {
    match s.to_ascii_lowercase().as_str() {
        "root" => Some(AvatarAnchorKind::Root),
        "head" => Some(AvatarAnchorKind::Head),
        "left_hand" | "lefthand" => Some(AvatarAnchorKind::LeftHand),
        "right_hand" | "righthand" => Some(AvatarAnchorKind::RightHand),
        _ => None,
    }
}
