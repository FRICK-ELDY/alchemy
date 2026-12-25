//! Data contracts, resource budgets, and diagnostics for VRM / GLB / glTF avatar import (s-1149).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - Hard-bounds node counts, skeleton depth, joint counts, morph target counts, spring bone
//!   counts, and diagnostic records so adversarial inputs fail closed without OOM or stack overflow.
//!
//! # Non-guarantees
//! - Binary GLB / buffer decoding or GPU buffer allocation (handled in `client/app/src/mesh/`).

use std::collections::BTreeMap;
use std::fmt;

use alchemy_shared_sim::avatar_rig::{AvatarAnchorKind, SecondaryBoneDynamics};

use crate::liltoon_import::{ImportBudget, MAX_IMPORT_JSON_BYTES, MAX_IMPORT_JSON_DEPTH};

use super::alchemy_ext::AlchemyAvatarExtension;
use super::humanoid::HumanoidBone;

/// Maximum skin joints supported per avatar (GPU palette & safety cap · s-1149).
pub const MAX_AVATAR_JOINTS: usize = 256;

/// Maximum morph targets (BlendShapes) supported per avatar (s-1149).
pub const MAX_AVATAR_MORPH_TARGETS: usize = 128;

/// Maximum skeleton node tree nesting depth (cycle & stack-exhaustion DoS cap · s-1149).
pub const MAX_AVATAR_SKELETON_DEPTH: usize = 64;

/// Maximum total glTF nodes accepted during avatar metadata parsing.
pub const MAX_AVATAR_NODES: usize = 4096;

/// Maximum secondary SpringBone joints retained per avatar before fail-closed truncation.
pub const MAX_AVATAR_SPRING_BONES: usize = 128;

/// Maximum diagnostic warnings stored per avatar import.
pub const MAX_AVATAR_DIAGNOSTICS: usize = 256;

/// Resource limits for bounded, fail-closed avatar metadata parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvatarImportBudget {
    pub max_json_bytes: usize,
    pub max_json_depth: usize,
    pub max_nodes: usize,
    pub max_joints: usize,
    pub max_morph_targets: usize,
    pub max_skeleton_depth: usize,
    pub max_spring_bones: usize,
    pub max_diagnostics: usize,
}

impl Default for AvatarImportBudget {
    fn default() -> Self {
        Self {
            max_json_bytes: MAX_IMPORT_JSON_BYTES,
            max_json_depth: MAX_IMPORT_JSON_DEPTH,
            max_nodes: MAX_AVATAR_NODES,
            max_joints: MAX_AVATAR_JOINTS,
            max_morph_targets: MAX_AVATAR_MORPH_TARGETS,
            max_skeleton_depth: MAX_AVATAR_SKELETON_DEPTH,
            max_spring_bones: MAX_AVATAR_SPRING_BONES,
            max_diagnostics: MAX_AVATAR_DIAGNOSTICS,
        }
    }
}

impl AvatarImportBudget {
    pub(crate) fn as_json_import_budget(&self) -> ImportBudget {
        ImportBudget {
            max_json_bytes: self.max_json_bytes,
            max_json_depth: self.max_json_depth,
            ..ImportBudget::default()
        }
    }
}

/// Source format from which Humanoid bone mappings were resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarImportSourceKind {
    Vrm10,
    Vrm0x,
    AlchemyAvatar,
    GenericGltfHeuristic,
    None,
}

/// Deterministic mapping from [`HumanoidBone`] to glTF node index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HumanoidBoneMap {
    bones: BTreeMap<HumanoidBone, usize>,
}

impl HumanoidBoneMap {
    pub fn new() -> Self {
        Self {
            bones: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, bone: HumanoidBone, node_index: usize) -> Option<usize> {
        self.bones.insert(bone, node_index)
    }

    pub fn get(&self, bone: HumanoidBone) -> Option<usize> {
        self.bones.get(&bone).copied()
    }

    pub fn len(&self) -> usize {
        self.bones.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (HumanoidBone, usize)> + '_ {
        self.bones.iter().map(|(&b, &n)| (b, n))
    }

    /// Reverse lookup: find which [`HumanoidBone`] is bound to `node_index`, if any.
    pub fn bone_for_node(&self, node_index: usize) -> Option<HumanoidBone> {
        self.bones
            .iter()
            .find_map(|(&b, &n)| (n == node_index).then_some(b))
    }
}

/// Intermediate description of one secondary SpringBone joint ready to feed into
/// `shared-sim::avatar_rig::AvatarRigBuffer`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpringBoneJointSpec {
    /// glTF node index of this spring joint.
    pub node_index: usize,
    /// Optional parent index within the same [`SpringBoneSpec::joints`] slice (`None` = root).
    pub parent_in_chain: Option<usize>,
    /// Rest distance to parent in meters (sanitized, finite, `>= 0.0`).
    pub rest_length_m: f32,
    /// Stiffness (`0.0..=4.0`, sanitized).
    pub stiffness: f32,
    /// Drag / damping (`0.0..=1.0`, sanitized).
    pub damping: f32,
    /// Gravity multiplier (`0.0..=4.0`, sanitized).
    pub gravity_power: f32,
    /// Unit gravity direction (defaults to `[0.0, -1.0, 0.0]`).
    pub gravity_dir: [f32; 3],
    /// Length compliance (`>= 0.0`, finite) for `AvatarRigBuffer::push_secondary_with_dynamics`.
    /// VRM spring bones use `0.0` (rigid length); `stiffness` is the rest-pose pull instead.
    pub xpbd_compliance: f32,
}

impl SpringBoneJointSpec {
    /// Per-bone dynamics for `AvatarRigBuffer::push_secondary_with_dynamics`.
    #[must_use]
    pub fn secondary_dynamics(&self) -> SecondaryBoneDynamics {
        SecondaryBoneDynamics {
            stiffness: self.stiffness,
            damping: self.damping,
            gravity_power: self.gravity_power,
            gravity_dir: self.gravity_dir,
        }
    }
}

/// Intermediate description of one SpringBone chain extracted from VRM 1.0 / VRM 0.x / Alchemy.
#[derive(Clone, Debug, PartialEq)]
pub struct SpringBoneSpec {
    /// Optional chain name from the source metadata.
    pub name: Option<String>,
    /// Nearest Humanoid spatial anchor kind for `AvatarRigBuffer::push_pinned`.
    pub anchor_kind: AvatarAnchorKind,
    /// Optional glTF node index of the parent Humanoid anchor bone.
    pub anchor_node_index: Option<usize>,
    /// Ordered root-to-tip joints in this chain.
    pub joints: Vec<SpringBoneJointSpec>,
}

/// Reason why a model was classified as [`AvatarStructureClassification::NonAvatarMesh`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NonAvatarReason {
    MissingSkinnedMesh,
    MissingRequiredHumanoidBones,
    DuplicateRequiredBoneNodes,
    InvalidSkeletonHierarchy,
}

/// Result of deterministic avatar structure classification (`classify_avatar_structure`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvatarStructureClassification {
    /// Model has a valid SkinnedMesh and all 15 required Humanoid bones uniquely and acyclically.
    Avatar,
    /// Model is not a valid Humanoid avatar; includes missing required bones for user guidance.
    NonAvatarMesh {
        has_skinned_mesh: bool,
        missing_required_bones: Vec<HumanoidBone>,
        reason: NonAvatarReason,
    },
}

impl AvatarStructureClassification {
    #[inline]
    pub fn is_avatar(&self) -> bool {
        matches!(self, Self::Avatar)
    }
}

/// Category of non-fatal warning recorded during avatar metadata extraction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarImportWarningKind {
    UnknownBoneName,
    OutOfRangeNodeIndex,
    DuplicateBoneNode,
    SpringBoneBudgetTruncated,
    NonFiniteSpringParam,
    MalformedExtensionField,
    MissingRequiredBone,
}

/// Single diagnostic warning entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarImportWarning {
    pub kind: AvatarImportWarningKind,
    pub context: String,
    pub detail: String,
}

/// Bounded diagnostics collected during avatar metadata parsing and classification.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AvatarImportDiagnostics {
    pub warnings: Vec<AvatarImportWarning>,
    pub truncated_spring_bones: usize,
    pub diagnostics_truncated: bool,
}

impl AvatarImportDiagnostics {
    pub fn push_warning(
        &mut self,
        max_diagnostics: usize,
        kind: AvatarImportWarningKind,
        context: impl Into<String>,
        detail: impl Into<String>,
    ) {
        if self.warnings.len() >= max_diagnostics {
            self.diagnostics_truncated = true;
            return;
        }
        self.warnings.push(AvatarImportWarning {
            kind,
            context: context.into(),
            detail: detail.into(),
        });
    }
}

/// Fatal parse / hierarchy / budget error returned fail-closed before avatar classification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvatarImportError {
    InputTooLarge {
        bytes: usize,
        max_bytes: usize,
    },
    NestingTooDeep {
        max_depth: usize,
    },
    InvalidJson {
        offset: usize,
        message: String,
    },
    RootNotObject,
    TooManyNodes {
        count: usize,
        max_nodes: usize,
    },
    InvalidNodeChildIndex {
        node: usize,
        child: usize,
    },
    MultipleNodeParents {
        child: usize,
        first_parent: usize,
        second_parent: usize,
    },
    SkeletonCycleDetected {
        node: usize,
    },
    SkeletonDepthExceeded {
        depth: usize,
        max_depth: usize,
    },
    UnsupportedAlchemySchemaVersion {
        found: Option<i64>,
    },
}

impl fmt::Display for AvatarImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { bytes, max_bytes } => {
                write!(f, "avatar JSON {bytes} bytes exceeds budget {max_bytes}")
            }
            Self::NestingTooDeep { max_depth } => {
                write!(f, "avatar JSON exceeds max nesting depth {max_depth}")
            }
            Self::InvalidJson { offset, message } => {
                write!(f, "invalid avatar JSON at byte {offset}: {message}")
            }
            Self::RootNotObject => write!(f, "avatar JSON root must be an object"),
            Self::TooManyNodes { count, max_nodes } => {
                write!(f, "avatar node count {count} exceeds budget {max_nodes}")
            }
            Self::InvalidNodeChildIndex { node, child } => {
                write!(f, "node {node} references out-of-range child node {child}")
            }
            Self::MultipleNodeParents {
                child,
                first_parent,
                second_parent,
            } => write!(
                f,
                "node {child} has multiple parents ({first_parent} and {second_parent})"
            ),
            Self::SkeletonCycleDetected { node } => {
                write!(f, "cyclic bone hierarchy detected at node {node}")
            }
            Self::SkeletonDepthExceeded { depth, max_depth } => {
                write!(f, "skeleton depth {depth} exceeds budget {max_depth}")
            }
            Self::UnsupportedAlchemySchemaVersion { found: Some(v) } => {
                write!(
                    f,
                    "unsupported ALCHEMY_avatar schema_version {v} (expected 1)"
                )
            }
            Self::UnsupportedAlchemySchemaVersion { found: None } => {
                write!(
                    f,
                    "missing or invalid ALCHEMY_avatar schema_version (expected 1)"
                )
            }
        }
    }
}

impl std::error::Error for AvatarImportError {}

/// Extracted metadata summary from a glTF / VRM JSON document.
#[derive(Clone, Debug, PartialEq)]
pub struct AvatarMetadataSummary {
    pub source_kind: AvatarImportSourceKind,
    pub title: Option<String>,
    pub node_count: usize,
    pub max_skeleton_depth: usize,
    pub humanoid_bones: HumanoidBoneMap,
    pub spring_bones: Vec<SpringBoneSpec>,
    pub alchemy_extension: Option<AlchemyAvatarExtension>,
    pub classification: AvatarStructureClassification,
    pub diagnostics: AvatarImportDiagnostics,
}
