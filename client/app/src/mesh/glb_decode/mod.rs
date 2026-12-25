//! GLB mesh extraction: multi-primitive submesh world decoder, flattened textured decoder,
//! and material extension metadata extraction.
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - All decode paths enforce [`crate::asset_decode_budget::AssetDecodeBudget`] and
//!   `MAX_MESH_MATERIAL_SLOTS` fail-closed.
//!
//! Non-guarantees:
//! - Vertex skinning, morph targets, or external URI textures.

mod flattened;
mod material_meta;
mod world_mesh;

pub use flattened::load_flattened_textured_from_glb_with_budget;
#[cfg(test)]
pub use flattened::{load_flattened_mesh_from_glb, load_flattened_textured_from_glb};
pub(super) use flattened::{node_asset_local, primitive_to_submesh, textured_from_first_primitive};
pub(in crate::mesh) use material_meta::extract_glb_json_chunk;
// 未結線 (s-1053): GLB マテリアル拡張メタデータ抽出フックの再エクスポート
#[allow(unused_imports)]
pub use material_meta::{extract_glb_materials, extract_glb_materials_with_budget};
pub use world_mesh::load_mesh_from_glb;
#[cfg(test)]
pub use world_mesh::load_mesh_from_glb_with_budget;
