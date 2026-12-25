//! Pure Rust VRM 1.0 / VRM 0.x / `ALCHEMY_avatar` / generic glTF Humanoid & SpringBone metadata
//! parser and deterministic avatar structure classifier (s-1149).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - Provides the 55-bone [`HumanoidBone`] taxonomy, deterministic [`classify_avatar_structure`],
//!   bounded JSON parsing via [`parse_avatar_metadata_from_gltf_json`], and [`SpringBoneSpec`]
//!   extraction with [`populate_avatar_rig_buffer`] conversion for `shared-sim::avatar_rig`.
//! - Rejects cyclic hierarchies, depth overflows, and oversized payloads fail-closed.
//!
//! # Non-guarantees
//! - Binary GLB / buffer / vertex / texture decoding (handled in `client/app/src/mesh/`).
//! - GPU skinning shaders or Humanoid IK solving (s-1150 / s-1151).

#![forbid(unsafe_code)]

mod alchemy_ext;
mod classify;
mod contract;
mod generic_names;
mod hierarchy;
mod humanoid;
mod spring_bone;
#[cfg(test)]
mod tests;
mod vrm_parser;

pub use alchemy_ext::{
    AlchemyAvatarExtension, AlchemyExpressionToggleSpec, AlchemyMorphBindingSpec,
    AlchemyOverrideMode, AlchemySubmeshToggleSpec, ALCHEMY_AVATAR_SCHEMA_VERSION,
    MAX_ALCHEMY_EXPRESSIONS, MAX_ALCHEMY_EXPRESSION_BINDINGS, MAX_ALCHEMY_SUBMESH_TOGGLES,
    MAX_EYE_HEIGHT_M, MIN_EYE_HEIGHT_M,
};
pub use classify::classify_avatar_structure;
pub use contract::{
    AvatarImportBudget, AvatarImportDiagnostics, AvatarImportError, AvatarImportSourceKind,
    AvatarImportWarning, AvatarImportWarningKind, AvatarMetadataSummary,
    AvatarStructureClassification, HumanoidBoneMap, NonAvatarReason, SpringBoneJointSpec,
    SpringBoneSpec, MAX_AVATAR_DIAGNOSTICS, MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS,
    MAX_AVATAR_NODES, MAX_AVATAR_SKELETON_DEPTH, MAX_AVATAR_SPRING_BONES,
};
pub use generic_names::match_generic_humanoid_bone_name;
pub use humanoid::{
    HumanoidBone, ALL_HUMANOID_BONES, HUMANOID_BONE_COUNT, REQUIRED_HUMANOID_BONES,
};
pub use spring_bone::populate_avatar_rig_buffer;
pub use vrm_parser::parse_avatar_metadata_from_gltf_json;
