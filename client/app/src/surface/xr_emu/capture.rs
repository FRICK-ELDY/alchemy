//! Stereo eye PNG capture for the XR emulator (x0122).
//!
//! Guarantees: `capture` / F9 writes left+right PNG under
//! `ALCHEMY_XR_EMU_CAPTURE_DIR` using existing `png` (no new deps).
//! Non-guarantees: bit-exact GPU determinism across drivers; live socket control.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

const ENV_CAPTURE_DIR: &str = "ALCHEMY_XR_EMU_CAPTURE_DIR";

pub fn capture_dir_from_env() -> Option<PathBuf> {
    let Ok(raw) = std::env::var(ENV_CAPTURE_DIR) else {
        return None;
    };
    let path = PathBuf::from(raw.trim());
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(path)
    }
}

/// Sanitize a capture tag into a filename stem (no path separators).
pub fn sanitize_tag(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    for c in tag.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "capture".into()
    } else {
        out
    }
}

/// Convert tightly packed texture bytes to RGBA8 for PNG (handles BGRA surfaces).
pub fn to_rgba8(format: wgpu::TextureFormat, raw: &[u8]) -> Result<Vec<u8>> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => Ok(raw.to_vec()),
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => {
            if !raw.len().is_multiple_of(4) {
                bail!("BGRA byte length {} not divisible by 4", raw.len());
            }
            let mut out = Vec::with_capacity(raw.len());
            for px in raw.as_chunks::<4>().0 {
                // B G R A → R G B A
                out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
            Ok(out)
        }
        other => bail!("unsupported capture texture format {other:?}"),
    }
}

/// Encode raw RGBA8 (row-major, no padding) to PNG.
pub fn write_rgba8_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .context("png dimensions overflow")?;
    if rgba.len() != expected {
        bail!(
            "rgba len {} != width*height*4 ({expected}) for {}",
            rgba.len(),
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create capture dir {}", parent.display()))?;
    }
    let file = File::create(path).with_context(|| format!("create {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .with_context(|| format!("png header {}", path.display()))?;
    writer
        .write_image_data(rgba)
        .with_context(|| format!("png data {}", path.display()))?;
    Ok(())
}

/// GPU readback of a single 2D color texture into tightly packed RGBA8 bytes.
///
/// Works for 8-bit RGBA formats (`Rgba8Unorm` / `Rgba8UnormSrgb`). Bytes are the
/// texture storage (sRGB-encoded when the format is sRGB) — suitable for PNG.
pub fn readback_rgba8(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    let width = width.max(1);
    let height = height.max(1);
    let unpadded_bytes_per_row = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
    let buffer_size = u64::from(padded_bytes_per_row) * u64::from(height);

    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xr-emu-capture-staging"),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("xr-emu-capture-readback"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv()
        .context("capture map_async channel closed")?
        .context("capture map_async failed")?;

    let data = slice.get_mapped_range();
    let mut rgba = Vec::with_capacity((unpadded_bytes_per_row * height) as usize);
    for row in 0..height {
        let start = (row * padded_bytes_per_row) as usize;
        let end = start + unpadded_bytes_per_row as usize;
        rgba.extend_from_slice(&data[start..end]);
    }
    drop(data);
    staging.unmap();
    Ok(rgba)
}

/// Write `{dir}/{tag}_left.png` and `{dir}/{tag}_right.png`.
pub fn write_stereo_pngs(
    dir: &Path,
    tag: &str,
    width: u32,
    height: u32,
    left_rgba: &[u8],
    right_rgba: &[u8],
) -> Result<(PathBuf, PathBuf)> {
    let stem = sanitize_tag(tag);
    let left_path = dir.join(format!("{stem}_left.png"));
    let right_path = dir.join(format!("{stem}_right.png"));
    write_rgba8_png(&left_path, width, height, left_rgba)?;
    write_rgba8_png(&right_path, width, height, right_rgba)?;
    log::info!(
        "xr-emu: captured {tag} → {} / {}",
        left_path.display(),
        right_path.display()
    );
    Ok((left_path, right_path))
}

pub struct EyeCapture<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub left: &'a wgpu::Texture,
    pub right: &'a wgpu::Texture,
    pub eye_w: u32,
    pub eye_h: u32,
    pub format: wgpu::TextureFormat,
}

/// Helper used by session loop: read published eye textures and write PNGs.
pub fn capture_eyes_to_dir(eyes: EyeCapture<'_>, dir: &Path, tag: &str) -> Result<()> {
    let left_raw = readback_rgba8(eyes.device, eyes.queue, eyes.left, eyes.eye_w, eyes.eye_h)?;
    let right_raw = readback_rgba8(eyes.device, eyes.queue, eyes.right, eyes.eye_w, eyes.eye_h)?;
    let left_rgba = to_rgba8(eyes.format, &left_raw)?;
    let right_rgba = to_rgba8(eyes.format, &right_raw)?;
    write_stereo_pngs(dir, tag, eyes.eye_w, eyes.eye_h, &left_rgba, &right_rgba)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn sanitize_strips_path_chars() {
        assert_eq!(sanitize_tag("dash/open"), "dash_open");
        assert_eq!(sanitize_tag("a b"), "a_b");
        assert_eq!(sanitize_tag(""), "capture");
    }

    #[test]
    fn bgra_swizzle_to_rgba() {
        let raw = [10u8, 20, 30, 255]; // B G R A
        let rgba = to_rgba8(wgpu::TextureFormat::Bgra8UnormSrgb, &raw).unwrap();
        assert_eq!(rgba, vec![30, 20, 10, 255]);
    }

    #[test]
    fn write_rgba8_png_roundtrip_header() {
        let dir = std::env::temp_dir().join(format!(
            "alchemy-emu-capture-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("t.png");
        let rgba = vec![10u8, 20, 30, 255, 1, 2, 3, 255];
        write_rgba8_png(&path, 2, 1, &rgba).unwrap();
        let file = File::open(&path).unwrap();
        let decoder = png::Decoder::new(file);
        let reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().width, 2);
        assert_eq!(reader.info().height, 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
