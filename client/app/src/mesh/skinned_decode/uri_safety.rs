//! Fail-closed `.gltf` external URI validation and budgeted buffer loading (s-1149).
//!
//! # Guarantees
//! - External buffer and image URIs in `.gltf` files are restricted to normalized relative paths
//!   inside the `.gltf` file's parent directory.
//! - Rejects `..`, absolute paths, Windows drive letters, UNC paths, `http(s)://`, `file://`,
//!   other URI schemes, percent-encoded traversal (`%2e`, `%2f`, `%5c`), and symlink escapes
//!   verified via `std::fs::canonicalize`.
//! - Enforces [`AssetDecodeBudget`] before reading external files into memory.
//!
//! # Non-guarantees
//! - Fetching remote HTTP/HTTPS resources (explicitly prohibited for security).

use std::path::{Component, Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;

use crate::asset_decode_budget::AssetDecodeBudget;

/// Validate that a `.gltf` external URI is a safe, normalized relative path with no traversal
/// or scheme injection (s-1149).
pub fn validate_safe_relative_gltf_uri(uri: &str) -> Result<PathBuf> {
    if uri.is_empty() || uri.len() > 1024 {
        bail!("glTF external URI is empty or exceeds length cap");
    }
    if uri.bytes().any(|b| b < 0x20 || b == 0x7F) {
        bail!("glTF external URI contains control characters");
    }
    if uri.starts_with('/') || uri.starts_with('\\') {
        bail!("glTF external URI must not be an absolute or UNC path");
    }
    if uri.contains(':') {
        bail!("glTF external URI must not contain a scheme or drive letter");
    }

    // Reject percent-encoded traversal or separator tricks (`%2e`, `%2f`, `%5c`, `%00`).
    let lower = uri.to_ascii_lowercase();
    if lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%00")
    {
        bail!("glTF external URI contains forbidden percent-encoded sequence");
    }

    let mut rel = PathBuf::new();
    for seg in uri.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." {
            bail!("glTF external URI contains forbidden path segment `{seg}`");
        }
        rel.push(seg);
    }

    // Double-check via std::path::Component so OS-specific prefix/root/parent never slips through.
    for comp in rel.components() {
        if !matches!(comp, Component::Normal(_)) {
            bail!("glTF external URI contains non-normal path component");
        }
    }

    if rel.as_os_str().is_empty() {
        bail!("glTF external URI resolved to empty path");
    }
    Ok(rel)
}

/// Resolve a `.gltf` external relative URI against `base_dir`, rejecting symlink escapes via
/// `canonicalize` prefix enforcement (s-1149).
pub fn resolve_safe_gltf_external_path(base_dir: &Path, uri: &str) -> Result<PathBuf> {
    let rel = validate_safe_relative_gltf_uri(uri)?;
    let canon_base = std::fs::canonicalize(base_dir)
        .with_context(|| format!("canonicalize glTF base directory {}", base_dir.display()))?;
    let joined = canon_base.join(&rel);
    let canon_target = std::fs::canonicalize(&joined)
        .with_context(|| format!("canonicalize glTF external asset `{uri}`"))?;
    if !canon_target.starts_with(&canon_base) {
        bail!("glTF external URI `{uri}` escapes base directory via symlink");
    }
    if !canon_target.is_file() {
        bail!("glTF external URI `{uri}` does not point to a regular file");
    }
    Ok(canon_target)
}

/// Load a `.gltf` JSON document and all referenced buffers from disk under [`AssetDecodeBudget`],
/// validating both buffer and image URIs fail-closed before reading any external files (s-1149).
pub(super) fn load_gltf_from_path_with_budget(
    gltf_path: &Path,
    budget: &mut AssetDecodeBudget,
) -> Result<(String, gltf::Document, Vec<gltf::buffer::Data>)> {
    let base_dir = gltf_path
        .parent()
        .ok_or_else(|| anyhow!("glTF path has no parent directory"))?;
    let meta = std::fs::metadata(gltf_path)
        .with_context(|| format!("stat glTF file {}", gltf_path.display()))?;
    let file_len = usize::try_from(meta.len()).context("glTF file size overflow")?;
    budget.check_input_bytes(file_len)?;

    let raw_bytes = std::fs::read(gltf_path)
        .with_context(|| format!("read glTF file {}", gltf_path.display()))?;
    budget.check_input_bytes(raw_bytes.len())?;
    budget.add_expanded_bytes(raw_bytes.len())?;

    let json_str = String::from_utf8(raw_bytes).context("glTF JSON is not valid UTF-8")?;
    let gltf = gltf::Gltf::from_slice(json_str.as_bytes()).context("parse glTF JSON")?;
    let doc = gltf.document;

    // Validate all image URIs fail-closed up front so adversarial traversal URIs are rejected
    // even if a texture is not directly referenced by the first primitive.
    for image in doc.images() {
        if let gltf::image::Source::Uri { uri, .. } = image.source() {
            if !uri.starts_with("data:") {
                let _ = resolve_safe_gltf_external_path(base_dir, uri)?;
            }
        }
    }

    let mut buffers = Vec::with_capacity(doc.buffers().count());
    for buffer in doc.buffers() {
        let declared = buffer.length();
        budget.add_expanded_bytes(declared)?;
        let mut accounted = declared;
        let data = match buffer.source() {
            gltf::buffer::Source::Bin => {
                bail!("standalone .gltf cannot reference GLB BIN chunk");
            }
            gltf::buffer::Source::Uri(uri) => {
                if let Some(rest) = uri.strip_prefix("data:") {
                    decode_data_uri_bytes(rest)?
                } else {
                    let safe_path = resolve_safe_gltf_external_path(base_dir, uri)?;
                    let bin_meta = std::fs::metadata(&safe_path)
                        .with_context(|| format!("stat external buffer `{uri}`"))?;
                    let bin_len =
                        usize::try_from(bin_meta.len()).context("external buffer size overflow")?;
                    budget.check_input_bytes(bin_len)?;
                    if bin_len > accounted {
                        budget.add_expanded_bytes(bin_len - accounted)?;
                        accounted = bin_len;
                    }
                    std::fs::read(&safe_path)
                        .with_context(|| format!("read external buffer `{uri}`"))?
                }
            }
        };
        if data.len() > accounted {
            budget.check_input_bytes(data.len())?;
            budget.add_expanded_bytes(data.len() - accounted)?;
        }
        buffers.push(gltf::buffer::Data(data));
    }

    Ok((json_str, doc, buffers))
}

fn decode_data_uri_bytes(after_scheme: &str) -> Result<Vec<u8>> {
    let payload = after_scheme
        .split_once(',')
        .map(|(_, b)| b)
        .ok_or_else(|| anyhow!("malformed data: buffer URI"))?;
    base64::engine::general_purpose::STANDARD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
        .context("decode data: buffer URI base64")
}
