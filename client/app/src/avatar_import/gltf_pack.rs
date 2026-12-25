//! Self-contained GLB packing for dropped `.gltf` files (s-1153).
//!
//! # Guarantees
//! - Resolves external `.bin` and image URIs strictly inside the `.gltf` parent directory via
//!   [`crate::mesh::skinned_decode::resolve_safe_gltf_external_path`] (rejects `..`, absolute
//!   paths, drive letters, `%2e`/`%2f`/`%5c`, `http(s)://`, `file://`, and symlink escapes).
//! - Enforces [`AssetDecodeBudget`] across the JSON, all external buffers/images, and the final
//!   packed GLB byte length fail-closed.
//! - Verifies image magic bytes (`PNG` / `JPEG` / `WebP`) before embedding into the BIN chunk.
//! - Never includes local filesystem full paths in returned error messages.
//!
//! # Non-guarantees
//! - Remote HTTP/HTTPS buffer or texture fetching.
//! - Re-encoding or transcoding embedded textures.

#![forbid(unsafe_code)]

use std::fmt;
use std::io::Read;
use std::path::Path;

use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::mesh::resolve_safe_gltf_external_path;

const GLB_MAGIC: [u8; 4] = *b"glTF";
const GLB_VERSION_2: u32 = 2;
const CHUNK_TYPE_JSON: u32 = 0x4E4F_534A; // "JSON"
const CHUNK_TYPE_BIN: u32 = 0x004E_4942; // "BIN\0"

/// Fail-closed `.gltf` → `.glb` packing error (guaranteed free of local full paths).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GltfPackError {
    NoParentDirectory,
    InvalidJson,
    UnsafeExternalUri,
    ExternalAssetUnreadable,
    UnsupportedImageFormat,
    BudgetExceeded,
    MalformedBufferLayout,
}

impl fmt::Display for GltfPackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoParentDirectory => write!(f, "glTF file has no parent directory"),
            Self::InvalidJson => write!(f, "invalid glTF JSON structure"),
            Self::UnsafeExternalUri => {
                write!(f, "glTF external URI rejected (path traversal or URL)")
            }
            Self::ExternalAssetUnreadable => {
                write!(f, "failed to read glTF external buffer or image")
            }
            Self::UnsupportedImageFormat => {
                write!(
                    f,
                    "unsupported glTF external image format (use PNG/JPEG/WebP)"
                )
            }
            Self::BudgetExceeded => write!(f, "packed glTF exceeds decode size budget"),
            Self::MalformedBufferLayout => write!(f, "invalid glTF buffer or bufferView layout"),
        }
    }
}

impl std::error::Error for GltfPackError {}

/// Pack a standalone `.gltf` file (plus its safe relative `.bin` and image files in the same
/// directory) into a single self-contained GLB 2.0 binary under `budget`.
pub fn pack_gltf_file_to_glb(
    gltf_path: &Path,
    raw_json_bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<u8>, GltfPackError> {
    let base_dir = gltf_path.parent().ok_or(GltfPackError::NoParentDirectory)?;

    budget
        .check_input_bytes(raw_json_bytes.len())
        .map_err(|_| GltfPackError::BudgetExceeded)?;
    budget
        .add_expanded_bytes(raw_json_bytes.len())
        .map_err(|_| GltfPackError::BudgetExceeded)?;

    let json_text = std::str::from_utf8(raw_json_bytes).map_err(|_| GltfPackError::InvalidJson)?;
    let trimmed = json_text.trim_start_matches('\u{feff}');
    let mut root: Map<String, Value> =
        serde_json::from_str(trimmed).map_err(|_| GltfPackError::InvalidJson)?;

    // 1. Load and concatenate all buffers into a single 4-byte-aligned BIN payload.
    let mut bin_data: Vec<u8> = Vec::new();
    let mut buffer_base_offsets: Vec<usize> = Vec::new();

    if let Some(buffers_val) = root.get("buffers") {
        let buffers_arr = buffers_val
            .as_array()
            .ok_or(GltfPackError::MalformedBufferLayout)?;
        buffer_base_offsets.reserve(buffers_arr.len());
        for buf_obj in buffers_arr {
            let obj = buf_obj
                .as_object()
                .ok_or(GltfPackError::MalformedBufferLayout)?;
            let uri = obj
                .get("uri")
                .and_then(Value::as_str)
                .ok_or(GltfPackError::MalformedBufferLayout)?;
            let bytes = read_uri_bytes(base_dir, uri, budget)?;
            pad_to_4(&mut bin_data, 0x00);
            let base_offset = bin_data.len();
            buffer_base_offsets.push(base_offset);
            bin_data.extend_from_slice(&bytes);
            budget
                .check_input_bytes(bin_data.len())
                .map_err(|_| GltfPackError::BudgetExceeded)?;
        }
    }

    // 2. Remap existing bufferViews into buffer 0 with updated byteOffset.
    let mut buffer_views: Vec<Value> = match root.remove("bufferViews") {
        Some(Value::Array(arr)) => arr,
        Some(_) => return Err(GltfPackError::MalformedBufferLayout),
        None => Vec::new(),
    };
    for bv in &mut buffer_views {
        let obj = bv
            .as_object_mut()
            .ok_or(GltfPackError::MalformedBufferLayout)?;
        let old_buf_idx = obj
            .get("buffer")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(GltfPackError::MalformedBufferLayout)?;
        let &base_offset = buffer_base_offsets
            .get(old_buf_idx)
            .ok_or(GltfPackError::MalformedBufferLayout)?;
        let old_offset = match obj.get("byteOffset") {
            None => 0usize,
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(GltfPackError::MalformedBufferLayout)?,
        };
        let new_offset = base_offset
            .checked_add(old_offset)
            .ok_or(GltfPackError::BudgetExceeded)?;
        obj.insert("buffer".to_string(), json!(0));
        obj.insert("byteOffset".to_string(), json!(new_offset));
    }

    // 3. Embed any URI-referenced images into the BIN chunk as new bufferViews.
    if let Some(images_val) = root.get_mut("images") {
        let images_arr = images_val
            .as_array_mut()
            .ok_or(GltfPackError::InvalidJson)?;
        for img in images_arr {
            let obj = img.as_object_mut().ok_or(GltfPackError::InvalidJson)?;
            let Some(uri_val) = obj.remove("uri") else {
                continue;
            };
            let uri = uri_val.as_str().ok_or(GltfPackError::InvalidJson)?;
            let img_bytes = read_uri_bytes(base_dir, uri, budget)?;
            let mime =
                detect_image_mime(&img_bytes).ok_or(GltfPackError::UnsupportedImageFormat)?;
            pad_to_4(&mut bin_data, 0x00);
            let offset = bin_data.len();
            let len = img_bytes.len();
            bin_data.extend_from_slice(&img_bytes);
            budget
                .check_input_bytes(bin_data.len())
                .map_err(|_| GltfPackError::BudgetExceeded)?;

            let new_bv_idx = buffer_views.len();
            buffer_views.push(json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": len,
            }));
            obj.insert("bufferView".to_string(), json!(new_bv_idx));
            obj.insert("mimeType".to_string(), json!(mime));
        }
    }

    // 4. Finalize bufferViews and single BIN buffer descriptor.
    if !buffer_views.is_empty() {
        root.insert("bufferViews".to_string(), Value::Array(buffer_views));
    }
    if !bin_data.is_empty() {
        root.insert(
            "buffers".to_string(),
            json!([{ "byteLength": bin_data.len() }]),
        );
    } else {
        root.remove("buffers");
    }

    let mut json_chunk =
        serde_json::to_vec(&Value::Object(root)).map_err(|_| GltfPackError::InvalidJson)?;
    pad_to_4(&mut json_chunk, b' ');
    pad_to_4(&mut bin_data, 0x00);

    let bin_section_len = if bin_data.is_empty() {
        0usize
    } else {
        8usize
            .checked_add(bin_data.len())
            .ok_or(GltfPackError::BudgetExceeded)?
    };
    let total_len = 12usize
        .checked_add(8)
        .and_then(|v| v.checked_add(json_chunk.len()))
        .and_then(|v| v.checked_add(bin_section_len))
        .ok_or(GltfPackError::BudgetExceeded)?;
    budget
        .check_input_bytes(total_len)
        .map_err(|_| GltfPackError::BudgetExceeded)?;
    let total_len_u32 = u32::try_from(total_len).map_err(|_| GltfPackError::BudgetExceeded)?;
    let json_len_u32 =
        u32::try_from(json_chunk.len()).map_err(|_| GltfPackError::BudgetExceeded)?;

    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(&GLB_MAGIC);
    glb.extend_from_slice(&GLB_VERSION_2.to_le_bytes());
    glb.extend_from_slice(&total_len_u32.to_le_bytes());
    glb.extend_from_slice(&json_len_u32.to_le_bytes());
    glb.extend_from_slice(&CHUNK_TYPE_JSON.to_le_bytes());
    glb.extend_from_slice(&json_chunk);

    if !bin_data.is_empty() {
        let bin_len_u32 =
            u32::try_from(bin_data.len()).map_err(|_| GltfPackError::BudgetExceeded)?;
        glb.extend_from_slice(&bin_len_u32.to_le_bytes());
        glb.extend_from_slice(&CHUNK_TYPE_BIN.to_le_bytes());
        glb.extend_from_slice(&bin_data);
    }

    Ok(glb)
}

fn read_uri_bytes(
    base_dir: &Path,
    uri: &str,
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<u8>, GltfPackError> {
    if let Some(after_scheme) = uri.strip_prefix("data:") {
        let (meta, payload) = after_scheme
            .split_once(',')
            .ok_or(GltfPackError::InvalidJson)?;
        if !meta.to_ascii_lowercase().ends_with(";base64") {
            return Err(GltfPackError::InvalidJson);
        }
        let estimated = (payload.len() / 4).saturating_mul(3);
        budget
            .check_input_bytes(estimated)
            .map_err(|_| GltfPackError::BudgetExceeded)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
            .map_err(|_| GltfPackError::InvalidJson)?;
        budget
            .check_input_bytes(bytes.len())
            .map_err(|_| GltfPackError::BudgetExceeded)?;
        budget
            .add_expanded_bytes(bytes.len())
            .map_err(|_| GltfPackError::BudgetExceeded)?;
        return Ok(bytes);
    }

    let safe_path = resolve_safe_gltf_external_path(base_dir, uri)
        .map_err(|_| GltfPackError::UnsafeExternalUri)?;
    let meta = std::fs::metadata(&safe_path).map_err(|_| GltfPackError::ExternalAssetUnreadable)?;
    let file_len = usize::try_from(meta.len()).map_err(|_| GltfPackError::BudgetExceeded)?;
    budget
        .check_input_bytes(file_len)
        .map_err(|_| GltfPackError::BudgetExceeded)?;
    budget
        .add_expanded_bytes(file_len)
        .map_err(|_| GltfPackError::BudgetExceeded)?;

    let file =
        std::fs::File::open(&safe_path).map_err(|_| GltfPackError::ExternalAssetUnreadable)?;
    let limit = (budget.max_input_bytes as u64).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| GltfPackError::ExternalAssetUnreadable)?;
    if bytes.len() > budget.max_input_bytes {
        return Err(GltfPackError::BudgetExceeded);
    }
    if bytes.len() > file_len {
        budget
            .add_expanded_bytes(bytes.len() - file_len)
            .map_err(|_| GltfPackError::BudgetExceeded)?;
    }
    budget
        .check_input_bytes(bytes.len())
        .map_err(|_| GltfPackError::BudgetExceeded)?;
    Ok(bytes)
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes[0..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        Some("image/png")
    } else if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn pad_to_4(buf: &mut Vec<u8>, pad_byte: u8) {
    let rem = buf.len() % 4;
    if rem != 0 {
        let pad = 4 - rem;
        buf.resize(buf.len() + pad, pad_byte);
    }
}
