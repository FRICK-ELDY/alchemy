//! GLB JSON chunk extraction and `VRMC_materials_mtoon` / `extras.lilToon` / PBR material
//! metadata import under [`AssetDecodeBudget`] (s-1053).

use alchemy_client_core::liltoon_import::{
    extract_materials_from_gltf_json, ImportBudget, LilToonImportResult,
};
use anyhow::{anyhow, bail, Context, Result};

use crate::asset_decode_budget::AssetDecodeBudget;

const GLB_MAGIC: &[u8; 4] = b"glTF";
const GLB_VERSION_2: u32 = 2;
const GLB_CHUNK_TYPE_JSON: u32 = 0x4E4F_534A;
const GLB_HEADER_AND_CHUNK_HDR_BYTES: usize = 20;

/// Extract and map `VRMC_materials_mtoon`, `extras.lilToon`, and glTF PBR materials from a GLB
/// under the standard [`AssetDecodeBudget`] (s-1053).
// 未結線 (s-1053): GLB インポート時のマテリアル生成ワークフローから利用する抽出フック
#[allow(dead_code)]
pub fn extract_glb_materials(bytes: &[u8]) -> Result<Vec<LilToonImportResult>> {
    extract_glb_materials_with_budget(bytes, &mut AssetDecodeBudget::standard())
}

/// Same as [`extract_glb_materials`] with an injectable [`AssetDecodeBudget`] (s-1053).
// 未結線 (s-1053): 予算注入可能な GLB マテリアル拡張メタデータ抽出フック
#[allow(dead_code)]
pub fn extract_glb_materials_with_budget(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<LilToonImportResult>> {
    let import_budget = ImportBudget::default();
    let json = extract_glb_json_chunk(bytes, budget, import_budget.max_json_bytes)?;
    extract_materials_from_gltf_json(json, &import_budget)
        .map_err(|e| anyhow!("GLB material metadata import: {e}"))
}

pub(in crate::mesh) fn extract_glb_json_chunk<'a>(
    bytes: &'a [u8],
    budget: &mut AssetDecodeBudget,
    max_json_bytes: usize,
) -> Result<&'a str> {
    budget.check_input_bytes(bytes.len())?;
    if bytes.len() < GLB_HEADER_AND_CHUNK_HDR_BYTES {
        bail!("GLB too short for header and JSON chunk");
    }
    if &bytes[0..4] != GLB_MAGIC {
        bail!("invalid GLB magic header");
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != GLB_VERSION_2 {
        bail!("unsupported GLB version {version}");
    }
    let total_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if total_len < GLB_HEADER_AND_CHUNK_HDR_BYTES || total_len > bytes.len() {
        bail!("GLB declared length {total_len} out of bounds");
    }
    let chunk_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let chunk_type = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    if chunk_type != GLB_CHUNK_TYPE_JSON {
        bail!("first GLB chunk is not JSON");
    }
    if chunk_len > max_json_bytes {
        bail!("GLB JSON chunk {chunk_len} bytes exceeds max {max_json_bytes}");
    }
    let end = GLB_HEADER_AND_CHUNK_HDR_BYTES
        .checked_add(chunk_len)
        .ok_or_else(|| anyhow!("GLB JSON chunk length overflow"))?;
    if end > total_len {
        bail!("GLB JSON chunk exceeds declared GLB length");
    }
    budget.add_expanded_bytes(chunk_len)?;
    std::str::from_utf8(&bytes[GLB_HEADER_AND_CHUNK_HDR_BYTES..end])
        .context("GLB JSON chunk is not valid UTF-8")
}
