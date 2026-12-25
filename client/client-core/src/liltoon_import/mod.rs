//! Unity / VRChat lilToon and VRM 1.0 `VRMC_materials_mtoon` deterministic material import mapper (s-1053).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external JSON dependencies.
//! - Deterministically maps Unity / VRChat lilToon property maps and VRM 1.0 `VRMC_materials_mtoon`
//!   extensions (plus glTF 2.0 base material fields) into validated Alchemy [`LilToonMaterialView`]
//!   values and 7-slot [`LilToonTextureRefs`].
//! - Unknown properties and unsupported features (Fur, Refraction, Gem, AudioLink, Stencil, etc.)
//!   never panic; they are recorded in [`ImportDiagnostics`] and ignored fail-closed.
//! - Out-of-range and non-finite numeric values are clamped fail-closed to `LilToonMaterialView`
//!   and `MaterialToonUniform::sanitized()` safety bounds with explicit [`ClampRecord`] entries.
//! - Oversized or deeply nested JSON inputs are rejected before allocation via [`ImportBudget`].
//!
//! # Non-guarantees
//! - Unity `.unitypackage` archive extraction, Unity HLSL shader execution, or NDMF / Modular Avatar
//!   build-time hooks.
//! - Third-party VRChat shaders beyond lilToon and VRM 1.0 MToon (e.g. Poiyomi / UTS).
//! - Texture binary decoding or `Texture2D` `ComponentId` allocation.

#![forbid(unsafe_code)]

mod contract;
mod export;
mod gltf_base;
pub(crate) mod json_parse;
mod sanitize;
#[cfg(test)]
mod tests;
mod unity_liltoon;
mod unity_liltoon_effects;
mod vrm_mtoon;

pub use contract::{
    ClampRecord, ImportBudget, ImportDiagnostics, ImportSourceKind, ImportWarning,
    ImportWarningKind, LilToonImportError, LilToonImportResult, LilToonImportValue,
    LilToonPropertyMap, LilToonTextureRefs, TextureImportRef, MAX_IMPORT_DIAGNOSTICS,
    MAX_IMPORT_JSON_BYTES, MAX_IMPORT_JSON_DEPTH, MAX_IMPORT_MATERIALS, MAX_IMPORT_PROPERTIES,
    UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS,
};
pub(crate) use unity_liltoon::map_liltoon_json_object;
pub use unity_liltoon::{map_liltoon_json, map_liltoon_properties};
pub use vrm_mtoon::{extract_materials_from_gltf_json, map_vrm_mtoon_json};
