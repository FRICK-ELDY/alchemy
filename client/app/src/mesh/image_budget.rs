//! Pre-decode PNG/JPEG dimension probing and [`AssetDecodeBudget`]-enforced GLB buffer/image import.

use std::borrow::Cow;
use std::io::Cursor;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};

use crate::asset_decode_budget::AssetDecodeBudget;

use super::primitives::CpuRgbaImage;

/// Per-image RGBA slot after import (`None` = unsupported / truncated decode).
pub(super) type ImportedRgba = Option<Arc<CpuRgbaImage>>;

/// Parse GLB, enforce input + declared/actual buffer budgets, load buffers only.
pub(super) fn import_glb_buffers_only(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<(gltf::Document, Vec<gltf::buffer::Data>)> {
    budget.check_input_bytes(bytes.len())?;
    let gltf = gltf::Gltf::from_slice(bytes).context("gltf Gltf::from_slice")?;
    let declared: usize = gltf.buffers().map(|b| b.length()).sum();
    budget.add_expanded_bytes(declared)?;
    let buffers = gltf::import_buffers(&gltf.document, None, gltf.blob)
        .map_err(|e| anyhow!("gltf import_buffers: {e}"))?;
    // Reconcile actual sizes (padding may grow slightly; never shrink below declared).
    let actual: usize = buffers.iter().map(|b| b.0.len()).sum();
    if actual > declared {
        budget.add_expanded_bytes(actual - declared)?;
    }
    Ok((gltf.document, buffers))
}

/// Decode one embedded glTF image with pre-decode header dimension & expanded-byte budgets.
pub(super) fn decode_budgeted_image(
    source: gltf::image::Source<'_>,
    buffers: &[gltf::buffer::Data],
    budget: &mut AssetDecodeBudget,
) -> Result<ImportedRgba> {
    let encoded = embedded_image_bytes(&source, buffers)
        .context("embedded image bytes for dimension probe")?;
    let (decl_w, decl_h) = probe_image_dimensions(encoded.as_ref())
        .context("image header dimensions (before decode)")?;
    budget.add_image_pixels(decl_w, decl_h)?;
    let data = gltf::image::Data::from_source(source, None, buffers)
        .map_err(|e| anyhow!("gltf image decode: {e}"))?;
    ensure_decoded_matches_header(decl_w, decl_h, &data)?;
    // Source decode bytes always (transient). RGBA retain only if conversion keeps it.
    budget.add_expanded_bytes(data.pixels.len())?;
    let rgba = image_to_rgba8(&data).map(Arc::new);
    if let Some(ref img) = rgba {
        budget.add_expanded_bytes(img.pixels.len())?;
    }
    Ok(rgba)
}

/// Decode one already-validated external `.gltf` image file under [`AssetDecodeBudget`] (s-1149).
///
/// Checks on-disk file size against `max_input_bytes` and `expanded_bytes` BEFORE reading into RAM,
/// probes PNG/JPEG header dimensions before full decode, decodes directly from the already-read
/// in-memory bytes (eliminating TOCTOU / double disk I/O), verifies decoded dimensions match, and
/// converts to shared RGBA8.
pub(super) fn decode_budgeted_external_image(
    safe_path: &std::path::Path,
    budget: &mut AssetDecodeBudget,
) -> Result<ImportedRgba> {
    let meta = std::fs::metadata(safe_path)
        .with_context(|| format!("stat external image {}", safe_path.display()))?;
    let file_len = usize::try_from(meta.len()).context("external image file size overflow")?;
    budget.check_input_bytes(file_len)?;
    budget.add_expanded_bytes(file_len)?;

    let encoded = std::fs::read(safe_path)
        .with_context(|| format!("read external image {}", safe_path.display()))?;
    if encoded.len() > file_len {
        budget.check_input_bytes(encoded.len())?;
        budget.add_expanded_bytes(encoded.len() - file_len)?;
    }
    let (decl_w, decl_h) = probe_image_dimensions(&encoded)
        .context("external image header dimensions (before decode)")?;
    budget.add_image_pixels(decl_w, decl_h)?;

    let mime = sniff_image_mime(&encoded)?;
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&encoded);
    let data_uri = format!("data:{mime};base64,{b64}");
    let mem_source = gltf::image::Source::Uri {
        uri: &data_uri,
        mime_type: Some(mime),
    };
    let data = gltf::image::Data::from_source(mem_source, None, &[])
        .map_err(|e| anyhow!("gltf external image decode: {e}"))?;
    ensure_decoded_matches_header(decl_w, decl_h, &data)?;
    budget.add_expanded_bytes(data.pixels.len())?;
    let rgba = image_to_rgba8(&data).map(Arc::new);
    if let Some(ref img) = rgba {
        budget.add_expanded_bytes(img.pixels.len())?;
    }
    Ok(rgba)
}

fn sniff_image_mime(bytes: &[u8]) -> Result<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Ok("image/png")
    } else if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        Ok("image/jpeg")
    } else {
        bail!("unsupported external image format (expected PNG or JPEG)")
    }
}

/// Buffers + images; dimensions are budgeted **before** full decode (x00d1 / P2-3).
pub(super) fn import_glb_with_images(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<(gltf::Document, Vec<gltf::buffer::Data>, Vec<ImportedRgba>)> {
    let (doc, buffers) = import_glb_buffers_only(bytes, budget)?;
    let mut images = Vec::with_capacity(doc.images().count());
    for image in doc.images() {
        images.push(decode_budgeted_image(image.source(), &buffers, budget)?);
    }
    Ok((doc, buffers, images))
}

/// BufferView / data-URI bytes only. External filesystem URIs stay non-guaranteed.
fn embedded_image_bytes<'a>(
    source: &gltf::image::Source<'a>,
    buffers: &'a [gltf::buffer::Data],
) -> Result<Cow<'a, [u8]>> {
    match source {
        gltf::image::Source::View { view, .. } => {
            let parent = buffers
                .get(view.buffer().index())
                .ok_or_else(|| anyhow!("image bufferView buffer index out of range"))?;
            let begin = view.offset();
            let end = begin
                .checked_add(view.length())
                .ok_or_else(|| anyhow!("image bufferView range overflow"))?;
            let slice = parent
                .0
                .get(begin..end)
                .ok_or_else(|| anyhow!("image bufferView out of buffer bounds"))?;
            Ok(Cow::Borrowed(slice))
        }
        gltf::image::Source::Uri { uri, .. } => {
            if !uri.starts_with("data:") {
                bail!("external image URI is not supported");
            }
            let payload = uri
                .split_once(',')
                .map(|(_, b)| b)
                .ok_or_else(|| anyhow!("malformed data: image URI"))?;
            // glTF data: URIs are base64 (gltf import path).
            use base64::Engine as _;
            let raw = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
                .context("data: image URI base64")?;
            Ok(Cow::Owned(raw))
        }
    }
}

/// Fail closed when full decode disagrees with the pre-decode header probe (x00d1).
pub(super) fn ensure_decoded_matches_header(
    decl_w: u32,
    decl_h: u32,
    data: &gltf::image::Data,
) -> Result<()> {
    if data.width != decl_w || data.height != decl_h {
        bail!(
            "image dimensions mismatch header {}x{} vs decode {}x{}",
            decl_w,
            decl_h,
            data.width,
            data.height
        );
    }
    Ok(())
}

pub(super) fn probe_image_dimensions(encoded: &[u8]) -> Result<(u32, u32)> {
    if encoded.len() >= 8 && encoded.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut decoder = png::Decoder::new(Cursor::new(encoded));
        let info = decoder
            .read_header_info()
            .map_err(|e| anyhow!("png header: {e}"))?;
        return Ok((info.width, info.height));
    }
    if let Some(dims) = jpeg_sof_dimensions(encoded) {
        return Ok(dims);
    }
    bail!("unsupported image encoding for dimension probe")
}

/// SOF0–SOF15 (excluding DHT/DAC/…) width/height without Huffman decode.
fn jpeg_sof_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let marker = data[i + 1];
        i += 2;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        // Standalone markers have no length.
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            continue;
        }
        if i + 2 > data.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            return None;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            let height = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let width = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            return Some((width, height));
        }
        i += seg_len;
    }
    None
}

/// Convert imported image to RGBA8 (called once per glTF image at import).
fn image_to_rgba8(img: &gltf::image::Data) -> Option<CpuRgbaImage> {
    use gltf::image::Format;
    let n = (img.width as usize).checked_mul(img.height as usize)?;
    let pixels = match img.format {
        Format::R8 => {
            if img.pixels.len() < n {
                return None;
            }
            img.pixels[..n]
                .iter()
                .flat_map(|&r| [r, r, r, 255])
                .collect()
        }
        Format::R8G8 => {
            if img.pixels.len() < n * 2 {
                return None;
            }
            img.pixels[..n * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[0], c[0], c[1]])
                .collect()
        }
        Format::R8G8B8 => {
            if img.pixels.len() < n * 3 {
                return None;
            }
            img.pixels[..n * 3]
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect()
        }
        Format::R8G8B8A8 => {
            if img.pixels.len() < n * 4 {
                return None;
            }
            img.pixels[..n * 4].to_vec()
        }
        _ => return None,
    };
    Some(CpuRgbaImage {
        width: img.width,
        height: img.height,
        pixels,
    })
}
