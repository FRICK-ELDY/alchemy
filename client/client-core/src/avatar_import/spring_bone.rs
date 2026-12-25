//! VRM 1.0 (`VRMC_springBone`), VRM 0.x (`VRM.secondaryAnimation`), and `ALCHEMY_avatar`
//! secondary SpringBone metadata extraction and `AvatarRigBuffer` conversion (s-1149).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - Enforces [`AvatarImportBudget::max_spring_bones`] fail-closed: excess bones are truncated
//!   with explicit diagnostics rather than panicking or exhausting memory.
//! - Sanitizes non-finite / negative spring parameters fail-closed.
//! - Resolves each chain's nearest Humanoid parent anchor to [`AvatarAnchorKind`].
//!
//! # Non-guarantees
//! - Full capsule / plane collider sets or multi-layer cloth self-collision.

use std::collections::{BTreeMap, BTreeSet};

use alchemy_shared_sim::avatar_rig::{AvatarAnchorKind, AvatarRigBuffer};

use crate::liltoon_import::json_parse::JsonValue;

use super::contract::{
    AvatarImportBudget, AvatarImportDiagnostics, AvatarImportWarningKind, HumanoidBoneMap,
    SpringBoneJointSpec, SpringBoneSpec,
};
use super::hierarchy::ParsedGltfNode;

const DEFAULT_REST_LENGTH_M: f32 = 0.07;
pub(crate) const DEFAULT_STIFFNESS: f32 = 1.0;
pub(crate) const DEFAULT_DAMPING: f32 = 0.4;
pub(crate) const DEFAULT_GRAVITY_POWER: f32 = 0.0;
const DEFAULT_GRAVITY_DIR: [f32; 3] = [0.0, -1.0, 0.0];

/// Extract secondary SpringBone chains from glTF extensions (`VRMC_springBone`, `VRM`,
/// `ALCHEMY_avatar`), bounded by [`AvatarImportBudget::max_spring_bones`].
pub(crate) fn extract_spring_bones(
    root: &BTreeMap<String, JsonValue>,
    nodes: &[ParsedGltfNode],
    humanoid: &HumanoidBoneMap,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<SpringBoneSpec> {
    let Some(extensions) = root.get("extensions").and_then(JsonValue::as_object) else {
        return Vec::new();
    };

    if let Some(sb1) = extensions
        .get("VRMC_springBone")
        .and_then(JsonValue::as_object)
    {
        return extract_vrm1_spring_bones(sb1, nodes, humanoid, budget, diagnostics);
    }

    if let Some(vrm0) = extensions.get("VRM").and_then(JsonValue::as_object) {
        if let Some(sec) = vrm0
            .get("secondaryAnimation")
            .and_then(JsonValue::as_object)
        {
            return extract_vrm0_spring_bones(sec, nodes, humanoid, budget, diagnostics);
        }
    }

    if let Some(alch) = extensions
        .get("ALCHEMY_avatar")
        .and_then(JsonValue::as_object)
    {
        if let Some(chains) = alch.get("secondary_chains").and_then(JsonValue::as_array) {
            return super::alchemy_ext::extract_alchemy_secondary_chains(
                chains,
                nodes,
                humanoid,
                budget,
                diagnostics,
            );
        }
        if let Some(springs) = alch.get("springBones").and_then(JsonValue::as_array) {
            return extract_alchemy_spring_bones(springs, nodes, humanoid, budget, diagnostics);
        }
    }

    Vec::new()
}

/// Populate a `shared-sim::avatar_rig::AvatarRigBuffer` from extracted [`SpringBoneSpec`] chains
/// and node rest-pose world positions.
///
/// Returns the number of secondary bones pushed. Non-finite or out-of-range positions are
/// skipped fail-closed.
pub fn populate_avatar_rig_buffer(
    specs: &[SpringBoneSpec],
    node_rest_world_positions: &[[f32; 3]],
    out: &mut AvatarRigBuffer,
) -> usize {
    let mut pushed = 0usize;
    for chain in specs {
        if chain.joints.is_empty() {
            continue;
        }
        let anchor_pos = chain
            .anchor_node_index
            .and_then(|idx| node_rest_world_positions.get(idx).copied())
            .or_else(|| {
                node_rest_world_positions
                    .get(chain.joints[0].node_index)
                    .copied()
            })
            .unwrap_or([0.0, 0.0, 0.0]);
        let Some(pin_idx) = out.push_pinned(chain.anchor_kind, anchor_pos) else {
            continue;
        };

        let mut chain_rig_indices: Vec<Option<u32>> = vec![None; chain.joints.len()];
        for (i, joint) in chain.joints.iter().enumerate() {
            let parent_rig_idx = match joint.parent_in_chain {
                Some(pi) => match chain_rig_indices.get(pi).copied().flatten() {
                    Some(idx) => idx,
                    None => pin_idx,
                },
                None => pin_idx,
            };
            let pos = node_rest_world_positions
                .get(joint.node_index)
                .copied()
                .unwrap_or([
                    anchor_pos[0],
                    anchor_pos[1] - joint.rest_length_m * (i as f32 + 1.0),
                    anchor_pos[2],
                ]);
            if let Some(rig_idx) = out.push_secondary(
                parent_rig_idx,
                joint.rest_length_m,
                joint.xpbd_compliance,
                pos,
            ) {
                chain_rig_indices[i] = Some(rig_idx);
                pushed += 1;
            }
        }
    }
    pushed
}

fn extract_vrm1_spring_bones(
    sb1: &BTreeMap<String, JsonValue>,
    nodes: &[ParsedGltfNode],
    humanoid: &HumanoidBoneMap,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<SpringBoneSpec> {
    let Some(springs) = sb1.get("springs").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut total_joints = 0usize;

    for (s_idx, spring_val) in springs.iter().enumerate() {
        let Some(spring) = spring_val.as_object() else {
            continue;
        };
        let name = spring
            .get("name")
            .and_then(JsonValue::as_str)
            .map(ToString::to_string);
        let Some(joints_arr) = spring.get("joints").and_then(JsonValue::as_array) else {
            continue;
        };

        let mut chain_joints = Vec::new();
        for (j_idx, j_val) in joints_arr.iter().enumerate() {
            let Some(j_obj) = j_val.as_object() else {
                continue;
            };
            let Some(node_index) = j_obj.get("node").and_then(JsonValue::as_usize) else {
                continue;
            };
            if node_index >= nodes.len() {
                diagnostics.push_warning(
                    budget.max_diagnostics,
                    AvatarImportWarningKind::OutOfRangeNodeIndex,
                    format!("VRMC_springBone.springs[{s_idx}].joints[{j_idx}]"),
                    format!("node index {node_index} out of range"),
                );
                continue;
            }
            if total_joints >= budget.max_spring_bones {
                record_spring_truncation(budget, diagnostics, "VRMC_springBone");
                continue;
            }

            let stiffness = sanitize_clamped(
                j_obj.get("stiffness").and_then(JsonValue::as_f32),
                DEFAULT_STIFFNESS,
                0.0,
                4.0,
                "stiffness",
                budget,
                diagnostics,
            );
            let damping = sanitize_clamped(
                j_obj.get("dragForce").and_then(JsonValue::as_f32),
                DEFAULT_DAMPING,
                0.0,
                1.0,
                "dragForce",
                budget,
                diagnostics,
            );
            let gravity_power = sanitize_clamped(
                j_obj.get("gravityPower").and_then(JsonValue::as_f32),
                DEFAULT_GRAVITY_POWER,
                0.0,
                4.0,
                "gravityPower",
                budget,
                diagnostics,
            );
            let gravity_dir = parse_gravity_dir_array(j_obj.get("gravityDir"));
            let parent_in_chain = if chain_joints.is_empty() {
                None
            } else {
                Some(chain_joints.len() - 1)
            };
            let rest_length_m = estimate_rest_length(nodes, node_index);

            chain_joints.push(SpringBoneJointSpec {
                node_index,
                parent_in_chain,
                rest_length_m,
                stiffness,
                damping,
                gravity_power,
                gravity_dir,
                xpbd_compliance: stiffness_to_compliance(stiffness),
            });
            total_joints += 1;
        }

        if let Some(first) = chain_joints.first() {
            let (anchor_kind, anchor_node_index) =
                resolve_chain_anchor(first.node_index, nodes, humanoid);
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

fn extract_vrm0_spring_bones(
    sec: &BTreeMap<String, JsonValue>,
    nodes: &[ParsedGltfNode],
    humanoid: &HumanoidBoneMap,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<SpringBoneSpec> {
    let Some(groups) = sec.get("boneGroups").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut total_joints = 0usize;

    for (g_idx, group_val) in groups.iter().enumerate() {
        let Some(group) = group_val.as_object() else {
            continue;
        };
        let name = group
            .get("comment")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        // VRM 0.x spec intentionally uses the typo `stiffiness`; accept both spellings.
        let stiffness = sanitize_clamped(
            group
                .get("stiffiness")
                .or_else(|| group.get("stiffness"))
                .and_then(JsonValue::as_f32),
            DEFAULT_STIFFNESS,
            0.0,
            4.0,
            "stiffiness",
            budget,
            diagnostics,
        );
        let damping = sanitize_clamped(
            group.get("dragForce").and_then(JsonValue::as_f32),
            DEFAULT_DAMPING,
            0.0,
            1.0,
            "dragForce",
            budget,
            diagnostics,
        );
        let gravity_power = sanitize_clamped(
            group.get("gravityPower").and_then(JsonValue::as_f32),
            DEFAULT_GRAVITY_POWER,
            0.0,
            4.0,
            "gravityPower",
            budget,
            diagnostics,
        );
        let gravity_dir = parse_gravity_dir_object(group.get("gravityDir"));

        let Some(roots) = group.get("bones").and_then(JsonValue::as_array) else {
            continue;
        };
        for (r_idx, root_val) in roots.iter().enumerate() {
            let Some(root_node) = root_val.as_usize() else {
                continue;
            };
            if root_node >= nodes.len() {
                diagnostics.push_warning(
                    budget.max_diagnostics,
                    AvatarImportWarningKind::OutOfRangeNodeIndex,
                    format!("VRM.secondaryAnimation.boneGroups[{g_idx}].bones[{r_idx}]"),
                    format!("node index {root_node} out of range"),
                );
                continue;
            }
            let mut chain_joints = Vec::new();
            let mut stack: Vec<(usize, Option<usize>)> = vec![(root_node, None)];
            let mut visited = BTreeSet::new();

            while let Some((node_index, parent_in_chain)) = stack.pop() {
                if !visited.insert(node_index) {
                    continue;
                }
                if total_joints >= budget.max_spring_bones {
                    record_spring_truncation(budget, diagnostics, "VRM.secondaryAnimation");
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

            if let Some(first) = chain_joints.first() {
                let (anchor_kind, anchor_node_index) =
                    resolve_chain_anchor(first.node_index, nodes, humanoid);
                out.push(SpringBoneSpec {
                    name: name.clone(),
                    anchor_kind,
                    anchor_node_index,
                    joints: chain_joints,
                });
            }
        }
    }

    out
}

fn extract_alchemy_spring_bones(
    springs: &[JsonValue],
    nodes: &[ParsedGltfNode],
    humanoid: &HumanoidBoneMap,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> Vec<SpringBoneSpec> {
    let mut wrapper = BTreeMap::new();
    wrapper.insert("springs".to_string(), JsonValue::Array(springs.to_vec()));
    extract_vrm1_spring_bones(&wrapper, nodes, humanoid, budget, diagnostics)
}

pub(crate) fn resolve_chain_anchor(
    start_node: usize,
    nodes: &[ParsedGltfNode],
    humanoid: &HumanoidBoneMap,
) -> (AvatarAnchorKind, Option<usize>) {
    let mut cur = nodes.get(start_node).and_then(|n| n.parent);
    let mut steps = 0usize;
    while let Some(idx) = cur {
        if steps > nodes.len() {
            break;
        }
        if let Some(bone) = humanoid.bone_for_node(idx) {
            return (bone.to_rig_anchor_kind(), Some(idx));
        }
        cur = nodes.get(idx).and_then(|n| n.parent);
        steps += 1;
    }
    (
        AvatarAnchorKind::Root,
        humanoid.get(super::humanoid::HumanoidBone::Hips),
    )
}

pub(crate) fn estimate_rest_length(nodes: &[ParsedGltfNode], node_index: usize) -> f32 {
    let Some(t) = nodes.get(node_index).map(|n| n.translation) else {
        return DEFAULT_REST_LENGTH_M;
    };
    let len_sq = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
    if len_sq.is_finite() && len_sq > 1e-8 {
        len_sq.sqrt().clamp(0.005, 2.0)
    } else {
        DEFAULT_REST_LENGTH_M
    }
}

pub(crate) fn stiffness_to_compliance(stiffness: f32) -> f32 {
    let s = if stiffness.is_finite() {
        stiffness.clamp(0.0, 4.0)
    } else {
        DEFAULT_STIFFNESS
    };
    (1.0 / (s.max(0.05) * 20.0)).clamp(0.0, 1.0)
}

pub(crate) fn sanitize_clamped(
    raw: Option<f32>,
    default: f32,
    min: f32,
    max: f32,
    field: &str,
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
) -> f32 {
    let Some(v) = raw else {
        return default;
    };
    if !v.is_finite() || v < min || v > max {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::NonFiniteSpringParam,
            field,
            format!("clamped spring parameter `{field}` from {v} to [{min}, {max}]"),
        );
        if !v.is_finite() {
            return default;
        }
        return v.clamp(min, max);
    }
    v
}

pub(crate) fn parse_gravity_dir_array(val: Option<&JsonValue>) -> [f32; 3] {
    let Some(arr) = val.and_then(JsonValue::as_array).filter(|a| a.len() == 3) else {
        return DEFAULT_GRAVITY_DIR;
    };
    match (arr[0].as_f32(), arr[1].as_f32(), arr[2].as_f32()) {
        (Some(x), Some(y), Some(z)) => normalize_dir([x, y, z]),
        _ => DEFAULT_GRAVITY_DIR,
    }
}

fn parse_gravity_dir_object(val: Option<&JsonValue>) -> [f32; 3] {
    let Some(obj) = val.and_then(JsonValue::as_object) else {
        return DEFAULT_GRAVITY_DIR;
    };
    match (
        obj.get("x").and_then(JsonValue::as_f32),
        obj.get("y").and_then(JsonValue::as_f32),
        obj.get("z").and_then(JsonValue::as_f32),
    ) {
        (Some(x), Some(y), Some(z)) => normalize_dir([x, y, z]),
        _ => DEFAULT_GRAVITY_DIR,
    }
}

fn normalize_dir(v: [f32; 3]) -> [f32; 3] {
    if !v.iter().all(|c| c.is_finite()) {
        return DEFAULT_GRAVITY_DIR;
    }
    let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = 1.0 / len_sq.sqrt();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        DEFAULT_GRAVITY_DIR
    }
}

pub(crate) fn record_spring_truncation(
    budget: &AvatarImportBudget,
    diagnostics: &mut AvatarImportDiagnostics,
    source: &str,
) {
    diagnostics.truncated_spring_bones = diagnostics.truncated_spring_bones.saturating_add(1);
    if diagnostics.truncated_spring_bones == 1 {
        diagnostics.push_warning(
            budget.max_diagnostics,
            AvatarImportWarningKind::SpringBoneBudgetTruncated,
            source,
            format!(
                "spring bone count exceeded budget {}; excess joints truncated fail-closed",
                budget.max_spring_bones
            ),
        );
    }
}
