//! Budget-gated PNG → RGBA8 decoder and cache key / fallback types (s-1042).

use std::io::Cursor;

use alchemy_shared_sim::TextureColorSpace;

use crate::asset_decode_budget::AssetDecodeBudget;

/// Default maximum width or height accepted for a `Texture2D` asset (pixels).
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub const TEXTURE_CACHE_DEFAULT_MAX_EDGE: u32 = 4096;
/// Default maximum number of resident GPU textures in [`super::GpuTextureCache`].
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub const TEXTURE_CACHE_DEFAULT_MAX_ENTRIES: usize = 128;
/// Default maximum cumulative GPU RGBA8 VRAM footprint in [`super::GpuTextureCache`] (128 MiB).
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub const TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES: usize = 128 * 1024 * 1024;

/// 1×1 opaque white RGBA8 texel (`[255, 255, 255, 255]`).
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub const DEFAULT_WHITE_RGBA: [u8; 4] = [255, 255, 255, 255];
/// 1×1 flat tangent-space normal RGBA8 texel (`(0, 0, 1)` encoded as `[128, 128, 255, 255]`).
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub const DEFAULT_FLAT_NORMAL_RGBA: [u8; 4] = [128, 128, 255, 255];

/// Content-addressed GPU texture cache key (`(blake3, color_space)` · s-1042).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureCacheKey {
    pub blake3: [u8; 32],
    pub color_space: TextureColorSpace,
}

impl TextureCacheKey {
    /// Construct a cache key from a 32-byte BLAKE3 digest and color space.
    // 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub const fn new(blake3: [u8; 32], color_space: TextureColorSpace) -> Self {
        Self {
            blake3,
            color_space,
        }
    }
}

/// Built-in 1×1 fallback texture selector for unset, missing, or corrupt texture slots (s-1042).
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefaultTextureKind {
    /// 1×1 opaque white in `Rgba8UnormSrgb` (e.g. BaseColor / Emission).
    WhiteSrgb,
    /// 1×1 opaque white in `Rgba8Unorm` (e.g. ShadowMask / AlphaMask / linear data).
    WhiteLinear,
    /// 1×1 flat tangent-space normal `[128, 128, 255, 255]` in `Rgba8Unorm`.
    FlatNormal,
}

impl DefaultTextureKind {
    /// Canonical 1×1 RGBA8 pixel bytes for this fallback texture.
    // 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub const fn rgba_pixel(self) -> [u8; 4] {
        match self {
            Self::WhiteSrgb | Self::WhiteLinear => DEFAULT_WHITE_RGBA,
            Self::FlatNormal => DEFAULT_FLAT_NORMAL_RGBA,
        }
    }

    /// Target wgpu texture format for this fallback texture.
    // 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub const fn wgpu_format(self) -> wgpu::TextureFormat {
        match self {
            Self::WhiteSrgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::WhiteLinear | Self::FlatNormal => wgpu::TextureFormat::Rgba8Unorm,
        }
    }
}

/// Map [`TextureColorSpace`] to its matching `wgpu::TextureFormat`.
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
#[inline]
#[must_use]
pub const fn wgpu_format_for_color_space(color_space: TextureColorSpace) -> wgpu::TextureFormat {
    match color_space {
        TextureColorSpace::Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        TextureColorSpace::Linear => wgpu::TextureFormat::Rgba8Unorm,
    }
}

/// CPU-decoded RGBA8 image ready for GPU texture upload.
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTextureRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedTextureRgba {
    /// Exact GPU RGBA8 VRAM footprint (`width * height * 4`).
    // 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub fn vram_bytes(&self) -> usize {
        self.rgba.len()
    }
}

/// Fail-closed error returned when a texture payload violates [`AssetDecodeBudget`] or is corrupt.
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextureDecodeError {
    EmptyPayload,
    InputBytesExceeded {
        actual: usize,
        max: usize,
    },
    DimensionsExceeded {
        width: u32,
        height: u32,
        max_edge: u32,
    },
    PixelBudgetExceeded {
        width: u32,
        height: u32,
        max_pixels: usize,
    },
    ExpandedBytesExceeded {
        bytes: usize,
        max_bytes: usize,
    },
    HeaderDecodeMismatch {
        header: (u32, u32),
        decoded: (u32, u32),
    },
    DecodeFailed(String),
}

impl std::fmt::Display for TextureDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPayload => f.write_str("empty texture payload"),
            Self::InputBytesExceeded { actual, max } => {
                write!(f, "texture input {actual} bytes exceeds budget {max} bytes")
            }
            Self::DimensionsExceeded {
                width,
                height,
                max_edge,
            } => write!(
                f,
                "texture dimensions {width}x{height} outside 1..={max_edge}"
            ),
            Self::PixelBudgetExceeded {
                width,
                height,
                max_pixels,
            } => write!(
                f,
                "texture {width}x{height} exceeds pixel budget {max_pixels}"
            ),
            Self::ExpandedBytesExceeded { bytes, max_bytes } => {
                write!(
                    f,
                    "texture expanded {bytes} bytes exceeds budget {max_bytes}"
                )
            }
            Self::HeaderDecodeMismatch { header, decoded } => write!(
                f,
                "texture header {}x{} mismatches decoded {}x{}",
                header.0, header.1, decoded.0, decoded.1
            ),
            Self::DecodeFailed(msg) => write!(f, "texture decode failed: {msg}"),
        }
    }
}

impl std::error::Error for TextureDecodeError {}

/// Decode a PNG payload into RGBA8 under strict [`AssetDecodeBudget`] enforcement (s-1042).
///
/// Enforces input byte ceiling, pre-decode PNG header edge & pixel caps, expanded byte ceiling,
/// and post-decode header/frame dimension agreement. Non-PNG or corrupt bytes fail closed.
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub fn decode_texture2d_rgba(
    bytes: &[u8],
    max_edge: u32,
    budget: &mut AssetDecodeBudget,
) -> Result<DecodedTextureRgba, TextureDecodeError> {
    if bytes.is_empty() {
        return Err(TextureDecodeError::EmptyPayload);
    }
    if budget.check_input_bytes(bytes.len()).is_err() {
        return Err(TextureDecodeError::InputBytesExceeded {
            actual: bytes.len(),
            max: budget.max_input_bytes,
        });
    }
    let effective_max_edge = max_edge.max(1);
    let decoder_byte_limit = budget
        .max_expanded_bytes
        .min((budget.max_image_pixels).saturating_mul(4))
        .saturating_add(256 * 1024);

    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: decoder_byte_limit,
        },
    );
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| TextureDecodeError::DecodeFailed(format!("read PNG info: {e}")))?;

    let header_w = reader.info().width;
    let header_h = reader.info().height;
    if header_w == 0
        || header_h == 0
        || header_w > effective_max_edge
        || header_h > effective_max_edge
    {
        return Err(TextureDecodeError::DimensionsExceeded {
            width: header_w,
            height: header_h,
            max_edge: effective_max_edge,
        });
    }
    if budget.add_image_pixels(header_w, header_h).is_err() {
        return Err(TextureDecodeError::PixelBudgetExceeded {
            width: header_w,
            height: header_h,
            max_pixels: budget.max_image_pixels,
        });
    }

    let out_size = reader.output_buffer_size();
    let expected_rgba = (header_w as usize)
        .checked_mul(header_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| TextureDecodeError::DecodeFailed("RGBA byte size overflow".into()))?;
    if out_size == 0 {
        return Err(TextureDecodeError::DecodeFailed(
            "PNG output buffer size is zero".into(),
        ));
    }
    let required_expanded_bytes = out_size.max(expected_rgba);
    if budget.add_expanded_bytes(required_expanded_bytes).is_err() {
        return Err(TextureDecodeError::ExpandedBytesExceeded {
            bytes: required_expanded_bytes,
            max_bytes: budget.max_expanded_bytes,
        });
    }

    let mut buf = vec![0u8; out_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| TextureDecodeError::DecodeFailed(format!("decode PNG frame: {e}")))?;
    if info.width != header_w || info.height != header_h {
        return Err(TextureDecodeError::HeaderDecodeMismatch {
            header: (header_w, header_h),
            decoded: (info.width, info.height),
        });
    }

    let frame_len = info.buffer_size();
    let rgba = frame_to_rgba8(buf, frame_len, info.width, info.height, info.color_type)?;
    if rgba.len() != expected_rgba {
        return Err(TextureDecodeError::DecodeFailed(format!(
            "RGBA length {} != expected {expected_rgba}",
            rgba.len()
        )));
    }
    Ok(DecodedTextureRgba {
        width: info.width,
        height: info.height,
        rgba,
    })
}

fn frame_to_rgba8(
    mut buf: Vec<u8>,
    frame_len: usize,
    width: u32,
    height: u32,
    color_type: png::ColorType,
) -> Result<Vec<u8>, TextureDecodeError> {
    let pixel_count = (width as usize).saturating_mul(height as usize);
    let usable_len = frame_len.min(buf.len());
    match color_type {
        png::ColorType::Rgba => {
            let need = pixel_count.saturating_mul(4);
            if usable_len < need {
                return Err(TextureDecodeError::DecodeFailed(
                    "truncated RGBA frame".into(),
                ));
            }
            buf.truncate(need);
            Ok(buf)
        }
        png::ColorType::Rgb => {
            let need = pixel_count.saturating_mul(3);
            if usable_len < need {
                return Err(TextureDecodeError::DecodeFailed(
                    "truncated RGB frame".into(),
                ));
            }
            let mut out = Vec::with_capacity(pixel_count.saturating_mul(4));
            for &[r, g, b] in buf[..need].as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            Ok(out)
        }
        png::ColorType::GrayscaleAlpha => {
            let need = pixel_count.saturating_mul(2);
            if usable_len < need {
                return Err(TextureDecodeError::DecodeFailed(
                    "truncated GrayscaleAlpha frame".into(),
                ));
            }
            let mut out = Vec::with_capacity(pixel_count.saturating_mul(4));
            for &[g, a] in buf[..need].as_chunks::<2>().0 {
                out.extend_from_slice(&[g, g, g, a]);
            }
            Ok(out)
        }
        png::ColorType::Grayscale => {
            if usable_len < pixel_count {
                return Err(TextureDecodeError::DecodeFailed(
                    "truncated Grayscale frame".into(),
                ));
            }
            let mut out = Vec::with_capacity(pixel_count.saturating_mul(4));
            for &g in &buf[..pixel_count] {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            Ok(out)
        }
        other => Err(TextureDecodeError::DecodeFailed(format!(
            "unsupported PNG color type: {other:?}"
        ))),
    }
}
