//! Native pure-Rust FBX binary importer and normalized GLB 2.0 converter (s-1157).
//!
//! # Guarantees
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero additional external crates).
//! - Validates FBX binary header (`"Kaydara FBX Binary  \0\x1A\0"`) and version bounds fail-closed.
//! - Enforces [`crate::asset_decode_budget::AssetDecodeBudget`] across input bytes, zlib-expanded
//!   array payloads, node depth/counts, vertex/index counts, bone counts, morph targets, and
//!   embedded/relative texture bytes.
//! - Rejects `NaN`/`Inf` coordinates/normals/UVs/weights, out-of-range bone indices, and
//!   unsafe external texture paths (path traversal, absolute paths, URLs, symlink escapes).
//! - Produces a self-contained GLB 2.0 binary that feeds directly into the `s-1149` / `s-1153`
//!   skinned mesh decoder and avatar classification pipeline.
//! - Never leaks local filesystem full paths or secrets in returned error messages.
//!
//! # Non-guarantees
//! - Proprietary NURBS surfaces, custom shader node graphs, or vendor-specific FBX plugins.
//! - ASCII FBX files (binary FBX 7.1–7.7 only).

#![forbid(unsafe_code)]

mod binary;
mod extract;
mod geometry;
mod glb_builder;
#[cfg(test)]
mod tests;
mod texture;
mod zlib;

use std::fmt;
use std::path::Path;

use crate::asset_decode_budget::AssetDecodeBudget;

pub use binary::validate_fbx_header;

/// Fail-closed FBX import error (guaranteed free of local full paths and secrets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FbxImportError {
    InvalidHeader,
    UnsupportedVersion(u32),
    MalformedBinary,
    InvalidCompressedStream,
    BudgetExceeded,
    NonFiniteValue,
    InvalidBoneReference,
    UnsafeTexturePath,
    UnsupportedTextureFormat,
    TextureUnreadable,
    NoGeometry,
}

impl fmt::Display for FbxImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader => write!(f, "corrupted or invalid FBX binary header"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported FBX binary version ({v})"),
            Self::MalformedBinary => write!(f, "malformed FBX binary structure"),
            Self::InvalidCompressedStream => {
                write!(f, "corrupted or oversized zlib stream in FBX")
            }
            Self::BudgetExceeded => write!(f, "FBX file exceeds safety decode budget"),
            Self::NonFiniteValue => write!(f, "FBX contains non-finite (NaN/Inf) geometry data"),
            Self::InvalidBoneReference => write!(f, "FBX contains invalid skin/bone reference"),
            Self::UnsafeTexturePath => {
                write!(
                    f,
                    "FBX external texture path rejected (path traversal or URL)"
                )
            }
            Self::UnsupportedTextureFormat => {
                write!(f, "unsupported FBX texture format (use PNG/JPEG/WebP)")
            }
            Self::TextureUnreadable => write!(f, "failed to read FBX external texture"),
            Self::NoGeometry => write!(f, "FBX file contains no renderable mesh geometry"),
        }
    }
}

impl std::error::Error for FbxImportError {}

/// Parse a binary `.fbx` file and convert its SkinnedMesh, skeleton hierarchy, BlendShapes,
/// and embedded/safe-relative textures into a self-contained GLB 2.0 binary under `budget`.
pub fn fbx_to_normalized_glb(
    fbx_path: &Path,
    raw_bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<u8>, FbxImportError> {
    budget
        .check_input_bytes(raw_bytes.len())
        .map_err(|_| FbxImportError::BudgetExceeded)?;

    let doc = binary::parse_fbx_binary(raw_bytes, budget)?;
    let base_dir = fbx_path.parent();
    let scene = extract::extract_fbx_scene(&doc, base_dir, budget)?;
    glb_builder::build_glb_from_fbx_scene(&scene, budget)
}
