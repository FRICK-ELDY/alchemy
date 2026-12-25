//! GLB → CPU mesh (Slice C-B / x000b flatten / x000c baseColor / x000d rig / x0048 / x0085).
//!
//! Guarantees: BLAKE3 verify before decode; first mesh positions (+ indices if present);
//! `load_flattened_mesh_from_glb` bakes node transforms across primitives;
//! `load_flattened_textured_from_glb` adds TEXCOORD_0 + optional baseColor RGBA + factor;
//! `load_textured_rigged_from_glb` keeps a node hierarchy for runtime-replaced locals;
//! [`placeholder_error_mesh`] is visually distinct from the Coin fixture (auth asset failure).
//! [`empty_shell_mesh`] is the MainHub / post-Leave display (no world draw; x007d).
//! Decode respects [`crate::asset_decode_budget::AssetDecodeBudget`] (x0085 / x00d1) — over budget → `Err`.
//! Auth remount (`load_mesh_from_glb`) decodes `baseColorTexture` (when `TEXCOORD_0` is present)
//! under the same pre-decode dimension & pixel budget as the textured paths.
//! Textured paths: **header dimensions → pixel budget → decode**; decoded size must match
//! the probed header (mismatch → `Err`); then RGBA **once** via [`std::sync::Arc`].
//! Dimension probe supports embedded **PNG / JPEG** only (other encodings fail before decode).
//! Non-guarantees: PBR maps beyond baseColor, glTF custom sampler wrap/filter modes (world
//! draw uses a shared linear-repeat sampler), skins, morphs, external URI textures,
//! WebP/GIF/etc. textures; peak RAM inside a single `image` crate decode of one embedded texture.

mod glb_decode;
mod glb_rig;
mod image_budget;
mod primitives;
mod skinned_decode;
#[cfg(test)]
mod tests;

pub use glb_decode::load_mesh_from_glb;
// 未結線 (s-1053): GLB マテリアル拡張メタデータ抽出フックの再エクスポート
#[allow(unused_imports)]
pub use glb_decode::{extract_glb_materials, extract_glb_materials_with_budget};
pub use glb_rig::load_textured_rigged_from_glb;
pub use primitives::{
    blake3_hex, empty_shell_mesh, placeholder_error_mesh, unit_cone_cpu_mesh, unit_cube_cpu_mesh,
    unit_octahedron_cpu_mesh, unit_sphere_cpu_mesh, verify_blake3, CpuMesh, CpuRgbaImage,
    CpuSubmesh, CpuTexturedMesh, RigNode, COIN_BLAKE3_HEX, DEFAULT_NORMAL, DEFAULT_TANGENT,
};
// 未結線 (s-1149): s-1150 / s-1153 から利用するスキンドメッシュデコーダ・型の再エクスポート
#[allow(unused_imports)]
pub use skinned_decode::{
    load_skinned_mesh_from_glb, load_skinned_mesh_from_glb_with_budget,
    load_skinned_mesh_from_gltf_path, load_skinned_mesh_from_gltf_path_with_budget,
    resolve_safe_gltf_external_path, validate_safe_relative_gltf_uri, BlendShapeDelta,
    BlendShapeTarget, CpuSkinnedMesh, Skeleton, SkeletonNode, SkinJoint,
};

#[cfg(test)]
pub use glb_decode::{
    load_flattened_mesh_from_glb, load_flattened_textured_from_glb,
    load_flattened_textured_from_glb_with_budget, load_mesh_from_glb_with_budget,
};
#[cfg(test)]
pub use primitives::{compute_vertex_normals, sanitize_normal, sanitize_tangent, sanitize_uv};
