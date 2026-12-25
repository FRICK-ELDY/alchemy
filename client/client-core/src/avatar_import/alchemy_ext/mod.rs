//! `ALCHEMY_avatar` v1 glTF extension deterministic parser & fail-closed quarantine (s-1156).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external JSON deps.
//! - Rejects unknown, missing, or non-object `ALCHEMY_avatar` extension payloads fail-closed.
//! - Decodes `humanoid.eye_height_m`, `liltoon_materials` (via `s-1053` `liltoon_import`),
//!   `secondary_chains` (VRC PhysBone tree-preserving chains), `expressions` (Modular Avatar
//!   toggles), and `exporter_warnings` within [`super::AvatarImportBudget`] caps.
//!
//! # Non-guarantees
//! - Direct `.unitypackage` unpacking or C# NDMF execution inside Rust.
//! - `limit_angle` angular cone constraints in `AvatarRigBuffer` (parsed and clamped for
//!   validation only; XPBD distance compliance is applied).

mod parser;
mod secondary_chains;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use parser::parse_alchemy_avatar_extension;
pub(crate) use secondary_chains::extract_alchemy_secondary_chains;
pub use types::{
    AlchemyAvatarExtension, AlchemyExpressionToggleSpec, AlchemyMorphBindingSpec,
    AlchemyOverrideMode, AlchemySubmeshToggleSpec, ALCHEMY_AVATAR_SCHEMA_VERSION,
    MAX_ALCHEMY_EXPRESSIONS, MAX_ALCHEMY_EXPRESSION_BINDINGS, MAX_ALCHEMY_SUBMESH_TOGGLES,
    MAX_EYE_HEIGHT_M, MIN_EYE_HEIGHT_M,
};
