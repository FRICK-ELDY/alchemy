//! File quarantine for Desktop drag-and-drop avatar imports (s-1153 / s-1157).
//!
//! # Guarantees
//! - Accepts only `.vrm`, `.glb`, `.gltf`, `.fbx`, and `.blend` extensions (ASCII case-insensitive).
//! - Rejects symlinks, non-regular files, empty files, and files exceeding
//!   [`AssetDecodeBudget::max_input_bytes`] fail-closed before reading into memory.
//! - Verifies GLB 2.0 magic bytes (`"glTF"`, version `2`, exact total byte length) for
//!   `.vrm`/`.glb`, UTF-8 JSON object prefix for `.gltf`, FBX binary header for `.fbx`, and
//!   `"BLENDER"` / gzip / zstd magic bytes for `.blend`.
//! - Never includes local filesystem full paths or secrets in returned error messages.
//!
//! # Non-guarantees
//! - Deep glTF schema decoding or `.gltf` external reference packing (see `gltf_pack.rs` and
//!   `crate::mesh::skinned_decode`).

#![forbid(unsafe_code)]

use std::fmt;
use std::io::Read;
use std::path::Path;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::fbx::validate_fbx_header;

const GLB_HEADER_BYTES: usize = 12;
const GLB_MAGIC: [u8; 4] = *b"glTF";
const GLB_VERSION_2: u32 = 2;
const BLEND_MAGIC: &[u8; 7] = b"BLENDER";
const GZIP_MAGIC: [u8; 2] = [0x1F, 0x8B];
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Supported Desktop D&D file extensions for `s-1153` / `s-1157`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportedAvatarExt {
    Vrm,
    Glb,
    Gltf,
    Fbx,
    Blend,
}

impl SupportedAvatarExt {
    /// Classify a file path by its extension (ASCII case-insensitive).
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("vrm") {
            Some(Self::Vrm)
        } else if ext.eq_ignore_ascii_case("glb") {
            Some(Self::Glb)
        } else if ext.eq_ignore_ascii_case("gltf") {
            Some(Self::Gltf)
        } else if ext.eq_ignore_ascii_case("fbx") {
            Some(Self::Fbx)
        } else if ext.eq_ignore_ascii_case("blend") {
            Some(Self::Blend)
        } else {
            None
        }
    }
}

/// Fail-closed quarantine rejection reason (guaranteed free of local full paths).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuarantineError {
    UnsupportedExtension,
    SymlinkRejected,
    NotRegularFile,
    Unreadable,
    EmptyFile,
    FileTooLarge { bytes: usize, max_bytes: usize },
    InvalidGlbHeader,
    InvalidGltfJson,
    InvalidFbxHeader,
    InvalidBlendHeader,
}

impl fmt::Display for QuarantineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedExtension => {
                write!(
                    f,
                    "unsupported file type (use .vrm, .glb, .gltf, .fbx, or .blend)"
                )
            }
            Self::SymlinkRejected => write!(f, "symbolic links are not allowed for avatar drop"),
            Self::NotRegularFile => write!(f, "dropped item is not a regular file"),
            Self::Unreadable => write!(f, "failed to read dropped file"),
            Self::EmptyFile => write!(f, "dropped file is empty"),
            Self::FileTooLarge { bytes, max_bytes } => write!(
                f,
                "file size ({:.1} MiB) exceeds limit ({:.1} MiB)",
                *bytes as f64 / (1024.0 * 1024.0),
                *max_bytes as f64 / (1024.0 * 1024.0),
            ),
            Self::InvalidGlbHeader => write!(f, "corrupted or invalid GLB/VRM header"),
            Self::InvalidGltfJson => write!(f, "corrupted or invalid glTF JSON file"),
            Self::InvalidFbxHeader => write!(f, "corrupted or invalid FBX binary header"),
            Self::InvalidBlendHeader => write!(f, "corrupted or invalid Blender (.blend) header"),
        }
    }
}

impl std::error::Error for QuarantineError {}

/// Quarantined drop file payload ready for decoding / packing.
#[derive(Clone, Debug)]
pub struct QuarantinedDropFile {
    pub ext: SupportedAvatarExt,
    pub display_name: String,
    pub raw_bytes: Vec<u8>,
}

/// Extract a sanitized, bounded display name from a file stem (never leaks directory paths).
pub fn sanitize_drop_display_name(path: &Path) -> String {
    let raw = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Avatar");
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(48)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Avatar".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Validate extension, symlink/regular-file status, byte size against `budget`, and magic bytes.
pub fn quarantine_dropped_file(
    path: &Path,
    budget: &AssetDecodeBudget,
) -> Result<QuarantinedDropFile, QuarantineError> {
    let ext = SupportedAvatarExt::from_path(path).ok_or(QuarantineError::UnsupportedExtension)?;

    let meta = std::fs::symlink_metadata(path).map_err(|_| QuarantineError::Unreadable)?;
    if meta.file_type().is_symlink() {
        return Err(QuarantineError::SymlinkRejected);
    }
    if !meta.file_type().is_file() {
        return Err(QuarantineError::NotRegularFile);
    }

    let declared_len = usize::try_from(meta.len()).map_err(|_| QuarantineError::FileTooLarge {
        bytes: usize::MAX,
        max_bytes: budget.max_input_bytes,
    })?;
    if declared_len == 0 {
        return Err(QuarantineError::EmptyFile);
    }
    if declared_len > budget.max_input_bytes {
        return Err(QuarantineError::FileTooLarge {
            bytes: declared_len,
            max_bytes: budget.max_input_bytes,
        });
    }

    let raw_bytes = read_bounded_file(path, budget.max_input_bytes)?;
    if raw_bytes.is_empty() {
        return Err(QuarantineError::EmptyFile);
    }

    match ext {
        SupportedAvatarExt::Vrm | SupportedAvatarExt::Glb => {
            validate_glb_header(&raw_bytes)?;
        }
        SupportedAvatarExt::Gltf => {
            validate_gltf_json_prefix(&raw_bytes)?;
        }
        SupportedAvatarExt::Fbx => {
            validate_fbx_header(&raw_bytes).map_err(|_| QuarantineError::InvalidFbxHeader)?;
        }
        SupportedAvatarExt::Blend => {
            validate_blend_header(&raw_bytes)?;
        }
    }

    Ok(QuarantinedDropFile {
        ext,
        display_name: sanitize_drop_display_name(path),
        raw_bytes,
    })
}

/// Verify 12-byte GLB 2.0 header (`"glTF"`, version 2, exact total byte length).
pub fn validate_glb_header(bytes: &[u8]) -> Result<(), QuarantineError> {
    if bytes.len() < GLB_HEADER_BYTES {
        return Err(QuarantineError::InvalidGlbHeader);
    }
    if bytes[0..4] != GLB_MAGIC {
        return Err(QuarantineError::InvalidGlbHeader);
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != GLB_VERSION_2 {
        return Err(QuarantineError::InvalidGlbHeader);
    }
    let total_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if total_len != bytes.len() || total_len < GLB_HEADER_BYTES + 8 {
        return Err(QuarantineError::InvalidGlbHeader);
    }
    Ok(())
}

fn read_bounded_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, QuarantineError> {
    let file = std::fs::File::open(path).map_err(|_| QuarantineError::Unreadable)?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut buf = Vec::new();
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|_| QuarantineError::Unreadable)?;
    if buf.len() > max_bytes {
        return Err(QuarantineError::FileTooLarge {
            bytes: buf.len(),
            max_bytes,
        });
    }
    Ok(buf)
}

fn validate_gltf_json_prefix(bytes: &[u8]) -> Result<(), QuarantineError> {
    let text = std::str::from_utf8(bytes).map_err(|_| QuarantineError::InvalidGltfJson)?;
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if !trimmed.starts_with('{') {
        return Err(QuarantineError::InvalidGltfJson);
    }
    Ok(())
}

/// Verify Blender `.blend` magic bytes (`"BLENDER"`, gzip `[0x1F, 0x8B]`, or zstd `[0x28, 0xB5, 0x2F, 0xFD]`).
pub fn validate_blend_header(bytes: &[u8]) -> Result<(), QuarantineError> {
    if bytes.len() >= BLEND_MAGIC.len() && &bytes[..BLEND_MAGIC.len()] == BLEND_MAGIC {
        return Ok(());
    }
    if bytes.len() >= GZIP_MAGIC.len() && bytes[0..2] == GZIP_MAGIC {
        return Ok(());
    }
    if bytes.len() >= ZSTD_MAGIC.len() && bytes[0..4] == ZSTD_MAGIC {
        return Ok(());
    }
    Err(QuarantineError::InvalidBlendHeader)
}
