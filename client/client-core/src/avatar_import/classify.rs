//! Deterministic Humanoid avatar structure classification (s-1149).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external deps.
//! - Classifies a decoded model as [`AvatarStructureClassification::Avatar`] if and only if:
//!   1. At least one valid `SkinnedMesh` is present (`has_valid_skinned_mesh == true`).
//!   2. The skeleton hierarchy is acyclic and within `max_skeleton_depth`.
//!   3. All 15 [`REQUIRED_HUMANOID_BONES`] resolve to valid, distinct node indices.
//! - Any failure returns [`AvatarStructureClassification::NonAvatarMesh`] with explicit missing
//!   required bones and diagnostic records.
//!
//! # Non-guarantees
//! - Heuristic guessing when required Humanoid bones are absent.

use std::collections::BTreeSet;

use super::contract::{
    AvatarImportDiagnostics, AvatarImportWarningKind, AvatarStructureClassification,
    HumanoidBoneMap, NonAvatarReason,
};
use super::hierarchy::validate_hierarchy_acyclic_and_depth;
use super::humanoid::REQUIRED_HUMANOID_BONES;

/// Deterministically classify whether a model satisfies the Alchemy Humanoid Avatar contract.
pub fn classify_avatar_structure(
    has_valid_skinned_mesh: bool,
    node_count: usize,
    parents: &[Option<usize>],
    max_skeleton_depth: usize,
    humanoid: &HumanoidBoneMap,
    diagnostics: &mut AvatarImportDiagnostics,
    max_diagnostics: usize,
) -> AvatarStructureClassification {
    let mut missing_required_bones = Vec::new();
    let mut seen_required_nodes = BTreeSet::new();
    let mut has_duplicate_required_node = false;

    for bone in REQUIRED_HUMANOID_BONES {
        match humanoid.get(bone) {
            Some(node_idx) if node_idx < node_count => {
                if !seen_required_nodes.insert(node_idx) {
                    has_duplicate_required_node = true;
                }
            }
            _ => {
                missing_required_bones.push(bone);
                diagnostics.push_warning(
                    max_diagnostics,
                    AvatarImportWarningKind::MissingRequiredBone,
                    bone.as_vrm1_name(),
                    "required humanoid bone missing or out of range",
                );
            }
        }
    }

    if parents.len() != node_count
        || validate_hierarchy_acyclic_and_depth(parents, max_skeleton_depth).is_err()
    {
        return AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: has_valid_skinned_mesh,
            missing_required_bones,
            reason: NonAvatarReason::InvalidSkeletonHierarchy,
        };
    }

    if !has_valid_skinned_mesh {
        return AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: false,
            missing_required_bones,
            reason: NonAvatarReason::MissingSkinnedMesh,
        };
    }

    if !missing_required_bones.is_empty() {
        return AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: true,
            missing_required_bones,
            reason: NonAvatarReason::MissingRequiredHumanoidBones,
        };
    }

    if has_duplicate_required_node {
        return AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: true,
            missing_required_bones: Vec::new(),
            reason: NonAvatarReason::DuplicateRequiredBoneNodes,
        };
    }

    AvatarStructureClassification::Avatar
}
