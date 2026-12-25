//! Skinned mesh, BlendShape, skeleton, material, and avatar structure decoder for `.vrm` / `.glb`
//! / `.gltf` assets (s-1149).
//!
//! # Guarantees
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Enforces [`crate::asset_decode_budget::AssetDecodeBudget`] (`MAX_AVATAR_JOINTS = 256`,
//!   `MAX_AVATAR_MORPH_TARGETS = 64`, `MAX_AVATAR_SKELETON_DEPTH = 64`), finite/normalized
//!   `WEIGHTS_0`, bounded `JOINTS_0`, acyclic skeletons, and safe relative `.gltf` external URIs
//!   fail-closed.
//! - Integrates with `alchemy-client-core::avatar_import` and `alchemy-client-core::liltoon_import`.
//!
//! # Non-guarantees
//! - GPU skinning shaders / bone palette upload (s-1150) or Humanoid IK solving (s-1151).
//! - Fetching remote HTTP/HTTPS external `.gltf` buffers or textures.

mod attributes;
mod decoder;
mod skeleton;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod tests;
mod types;
mod uri_safety;

// 未結線 (s-1149): s-1150 / s-1153 から利用するスキンドメッシュデコーダの再エクスポート
#[allow(unused_imports)]
pub use decoder::{
    load_skinned_mesh_from_glb, load_skinned_mesh_from_glb_with_budget,
    load_skinned_mesh_from_gltf_path, load_skinned_mesh_from_gltf_path_with_budget,
};
// 未結線 (s-1149): s-1150 / s-1151 / s-1152 / s-1153 から利用するスキンドメッシュデータ型の再エクスポート
#[allow(unused_imports)]
pub use types::{
    BlendShapeDelta, BlendShapeTarget, CpuSkinnedMesh, Skeleton, SkeletonNode, SkinJoint,
};
// 未結線 (s-1149): s-1153 `.gltf` D&D パイプラインから利用する URI 検証ヘルパの再エクスポート
#[allow(unused_imports)]
pub use uri_safety::{resolve_safe_gltf_external_path, validate_safe_relative_gltf_uri};
