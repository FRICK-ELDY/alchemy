//! Unit tests for `AssetDecodeBudget`-guarded `Texture2D` decode, LRU cache index,
//! cache-hit reuse, and 1×1 default fallback contracts (s-1042).

use alchemy_shared_sim::TextureColorSpace;

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::material::{
    decode_texture2d_rgba, wgpu_format_for_color_space, DefaultTextureKind, TextureCacheIndex,
    TextureCacheKey, TextureDecodeError, DEFAULT_FLAT_NORMAL_RGBA, DEFAULT_WHITE_RGBA,
};

fn encode_test_png_with_color(
    width: u32,
    height: u32,
    color_type: png::ColorType,
    pixels: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        let Ok(mut writer) = encoder.write_header() else {
            panic!("test PNG header encode failed");
        };
        if let Err(err) = writer.write_image_data(pixels) {
            panic!("test PNG data encode failed: {err}");
        }
    }
    out
}

fn encode_test_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    encode_test_png_with_color(width, height, png::ColorType::Rgba, rgba)
}

fn encode_test_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let Ok(mut writer) = encoder.write_header() else {
            panic!("test RGB PNG header encode failed");
        };
        if let Err(err) = writer.write_image_data(rgb) {
            panic!("test RGB PNG data encode failed: {err}");
        }
    }
    out
}

#[test]
fn decode_texture2d_rgba_succeeds_for_valid_rgba_and_rgb_pngs() {
    let rgba_in = [
        255u8, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 255, 255, 255, 64,
    ];
    let png_bytes = encode_test_png(2, 2, &rgba_in);
    let mut budget = AssetDecodeBudget::standard();
    let decoded = match decode_texture2d_rgba(&png_bytes, 4096, &mut budget) {
        Ok(d) => d,
        Err(err) => panic!("expected valid RGBA PNG to decode: {err}"),
    };
    assert_eq!(decoded.width, 2);
    assert_eq!(decoded.height, 2);
    assert_eq!(decoded.rgba, rgba_in);
    assert_eq!(decoded.vram_bytes(), 16);

    let rgb_png = encode_test_rgb_png(2, 1, &[10, 20, 30, 40, 50, 60]);
    let mut budget2 = AssetDecodeBudget::standard();
    let decoded_rgb = match decode_texture2d_rgba(&rgb_png, 4096, &mut budget2) {
        Ok(d) => d,
        Err(err) => panic!("expected valid RGB PNG to decode: {err}"),
    };
    assert_eq!(decoded_rgb.width, 2);
    assert_eq!(decoded_rgb.height, 1);
    assert_eq!(decoded_rgb.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);
}

#[test]
fn decode_texture2d_rgba_enforces_budget_and_rejects_corrupt_bytes() {
    let png_4x4 = encode_test_png(4, 4, &[200u8; 4 * 4 * 4]);

    // Empty payload -> EmptyPayload
    let mut b_empty = AssetDecodeBudget::standard();
    assert_eq!(
        decode_texture2d_rgba(&[], 4096, &mut b_empty),
        Err(TextureDecodeError::EmptyPayload)
    );

    // Input bytes exceeded
    let mut b_input = AssetDecodeBudget::for_test(8, 1024 * 1024, 100, 100, 1024);
    assert!(matches!(
        decode_texture2d_rgba(&png_4x4, 4096, &mut b_input),
        Err(TextureDecodeError::InputBytesExceeded { .. })
    ));

    // Edge dimension exceeded (4x4 > max_edge=2)
    let mut b_edge = AssetDecodeBudget::standard();
    assert_eq!(
        decode_texture2d_rgba(&png_4x4, 2, &mut b_edge),
        Err(TextureDecodeError::DimensionsExceeded {
            width: 4,
            height: 4,
            max_edge: 2,
        })
    );

    // Pixel budget exceeded (4*4 = 16 > 8)
    let mut b_pixels = AssetDecodeBudget::for_test(1024 * 1024, 1024 * 1024, 100, 100, 8);
    assert_eq!(
        decode_texture2d_rgba(&png_4x4, 4096, &mut b_pixels),
        Err(TextureDecodeError::PixelBudgetExceeded {
            width: 4,
            height: 4,
            max_pixels: 8,
        })
    );

    // Expanded bytes exceeded (4*4*4 = 64 > 32)
    let mut b_expanded = AssetDecodeBudget::for_test(1024 * 1024, 32, 100, 100, 1024);
    assert!(matches!(
        decode_texture2d_rgba(&png_4x4, 4096, &mut b_expanded),
        Err(TextureDecodeError::ExpandedBytesExceeded { .. })
    ));

    // Grayscale PNG: PNG decoder output is 2 B/px (Grayscale+ALPHA = 32 B for 4x4),
    // while final RGBA8 buffer is 4 B/px (64 B). Budget in [32, 64) must fail closed.
    let png_gray_4x4 = encode_test_png_with_color(4, 4, png::ColorType::Grayscale, &[128u8; 4 * 4]);
    let mut b_gray_expanded = AssetDecodeBudget::for_test(1024 * 1024, 48, 100, 100, 1024);
    assert_eq!(
        decode_texture2d_rgba(&png_gray_4x4, 4096, &mut b_gray_expanded),
        Err(TextureDecodeError::ExpandedBytesExceeded {
            bytes: 64,
            max_bytes: 48,
        })
    );

    // Corrupt / truncated / non-PNG bytes fail closed.
    let mut b_corrupt = AssetDecodeBudget::standard();
    assert!(matches!(
        decode_texture2d_rgba(b"not-a-png-payload", 4096, &mut b_corrupt),
        Err(TextureDecodeError::DecodeFailed(_))
    ));
    let truncated = &png_4x4[..png_4x4.len() / 2];
    assert!(matches!(
        decode_texture2d_rgba(truncated, 4096, &mut b_corrupt),
        Err(TextureDecodeError::DecodeFailed(_))
    ));
}

#[test]
fn texture_cache_index_lru_vram_caps_and_color_space_key_isolation() {
    let k1_srgb = TextureCacheKey::new([1u8; 32], TextureColorSpace::Srgb);
    let k1_linear = TextureCacheKey::new([1u8; 32], TextureColorSpace::Linear);
    let k2_srgb = TextureCacheKey::new([2u8; 32], TextureColorSpace::Srgb);
    let k3_srgb = TextureCacheKey::new([3u8; 32], TextureColorSpace::Srgb);

    // Cap: 2 entries, 128 bytes VRAM.
    let mut idx: TextureCacheIndex<&'static str> = TextureCacheIndex::new(2, 128);
    assert!(idx.is_empty());

    // Same blake3 with different color_space are distinct entries.
    assert!(idx.insert(k1_srgb, "tex1-srgb", 64));
    assert!(idx.insert(k1_linear, "tex1-linear", 64));
    assert_eq!(idx.len(), 2);
    assert_eq!(idx.total_vram_bytes(), 128);

    // Cache hit refreshes k1_srgb so k1_linear becomes the LRU victim.
    assert_eq!(idx.get_mut(&k1_srgb), Some(&"tex1-srgb"));
    assert!(idx.insert(k2_srgb, "tex2-srgb", 64));
    assert_eq!(idx.len(), 2);
    assert_eq!(idx.total_vram_bytes(), 128);
    assert!(idx.contains_key(&k1_srgb));
    assert!(!idx.contains_key(&k1_linear));
    assert!(idx.contains_key(&k2_srgb));

    // Inserting a 96-byte texture evicts k1_srgb (LRU) and k2_srgb so total <= 128.
    assert!(idx.insert(k3_srgb, "tex3-srgb", 96));
    assert_eq!(idx.len(), 1);
    assert_eq!(idx.total_vram_bytes(), 96);
    assert_eq!(idx.get_mut(&k3_srgb), Some(&"tex3-srgb"));

    // Oversized single entry (> max_vram_bytes) fails closed without evicting existing entries.
    assert!(!idx.can_admit(256));
    assert!(!idx.insert(k2_srgb, "oversized", 256));
    assert_eq!(idx.len(), 1);
    assert_eq!(idx.total_vram_bytes(), 96);
    assert!(idx.contains_key(&k3_srgb));

    // Zero-entry cap refuses admission fail-closed.
    let mut zero_idx: TextureCacheIndex<&'static str> = TextureCacheIndex::new(0, 128);
    assert!(!zero_idx.can_admit(4));
    assert!(!zero_idx.insert(k1_srgb, "never", 4));
    assert!(zero_idx.is_empty());

    // Overflow boundary at max_vram_bytes == usize::MAX evicts rather than saturating.
    let mut max_idx: TextureCacheIndex<&'static str> = TextureCacheIndex::new(4, usize::MAX);
    assert!(max_idx.insert(k1_srgb, "huge-a", usize::MAX - 10));
    assert!(max_idx.insert(k2_srgb, "huge-b", 32));
    assert_eq!(max_idx.len(), 1);
    assert!(!max_idx.contains_key(&k1_srgb));
    assert!(max_idx.contains_key(&k2_srgb));
    assert_eq!(max_idx.total_vram_bytes(), 32);

    idx.clear();
    assert!(idx.is_empty());
    assert_eq!(idx.total_vram_bytes(), 0);
}

#[test]
fn default_fallback_textures_match_srgb_linear_and_flat_normal_contracts() {
    assert_eq!(
        DefaultTextureKind::WhiteSrgb.rgba_pixel(),
        DEFAULT_WHITE_RGBA
    );
    assert_eq!(
        DefaultTextureKind::WhiteSrgb.wgpu_format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert_eq!(
        DefaultTextureKind::WhiteLinear.rgba_pixel(),
        DEFAULT_WHITE_RGBA
    );
    assert_eq!(
        DefaultTextureKind::WhiteLinear.wgpu_format(),
        wgpu::TextureFormat::Rgba8Unorm
    );
    assert_eq!(
        DefaultTextureKind::FlatNormal.rgba_pixel(),
        DEFAULT_FLAT_NORMAL_RGBA
    );
    assert_eq!(
        DefaultTextureKind::FlatNormal.rgba_pixel(),
        [128, 128, 255, 255]
    );
    assert_eq!(
        DefaultTextureKind::FlatNormal.wgpu_format(),
        wgpu::TextureFormat::Rgba8Unorm
    );
    assert_eq!(
        wgpu_format_for_color_space(TextureColorSpace::Srgb),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert_eq!(
        wgpu_format_for_color_space(TextureColorSpace::Linear),
        wgpu::TextureFormat::Rgba8Unorm
    );
}
