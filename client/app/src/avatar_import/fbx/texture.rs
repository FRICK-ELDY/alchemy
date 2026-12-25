//! Embedded and safe-relative external texture extraction for FBX imports (s-1157).
//!
//! # Guarantees
//! - Confines external texture paths strictly to the `.fbx` parent directory via
//!   [`resolve_safe_gltf_external_path`] (rejecting `..`, absolute paths, URLs, symlinks).
//! - Verifies PNG/JPEG/WebP magic bytes and enforces [`AssetDecodeBudget`] fail-closed.

#![forbid(unsafe_code)]

use std::io::Read;
use std::path::Path;

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::mesh::resolve_safe_gltf_external_path;

use super::binary::FbxNode;
use super::extract::ExtractedTexture;
use super::FbxImportError;

pub(super) fn extract_texture_from_node(
    node: &FbxNode,
    base_dir: Option<&Path>,
    budget: &mut AssetDecodeBudget,
) -> Result<Option<ExtractedTexture>, FbxImportError> {
    if let Some(content) = node
        .child("Content")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_raw())
    {
        if !content.is_empty() {
            budget
                .add_expanded_bytes(content.len())
                .map_err(|_| FbxImportError::BudgetExceeded)?;
            let mime =
                detect_image_mime(content).ok_or(FbxImportError::UnsupportedTextureFormat)?;
            return Ok(Some(ExtractedTexture {
                mime_type: mime,
                bytes: content.to_vec(),
            }));
        }
    }

    let rel = node
        .child("RelativeFilename")
        .or_else(|| node.child("FileName"))
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(rel_uri) = rel else {
        return Ok(None);
    };
    let Some(dir) = base_dir else {
        return Err(FbxImportError::UnsafeTexturePath);
    };
    let resolved = resolve_safe_gltf_external_path(dir, rel_uri)
        .map_err(|_| FbxImportError::UnsafeTexturePath)?;
    let meta =
        std::fs::symlink_metadata(&resolved).map_err(|_| FbxImportError::TextureUnreadable)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(FbxImportError::UnsafeTexturePath);
    }
    let file = std::fs::File::open(&resolved).map_err(|_| FbxImportError::TextureUnreadable)?;
    let limit = (budget.max_input_bytes as u64).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| FbxImportError::TextureUnreadable)?;
    if bytes.len() > budget.max_input_bytes {
        return Err(FbxImportError::BudgetExceeded);
    }
    budget
        .add_expanded_bytes(bytes.len())
        .map_err(|_| FbxImportError::BudgetExceeded)?;
    let mime = detect_image_mime(&bytes).ok_or(FbxImportError::UnsupportedTextureFormat)?;
    Ok(Some(ExtractedTexture {
        mime_type: mime,
        bytes,
    }))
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
