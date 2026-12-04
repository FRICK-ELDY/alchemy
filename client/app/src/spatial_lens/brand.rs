//! Official Alchemy mark baked into the MSDF atlas quadrant (x0137).
//!
//! Guarantees: decode bundled `alchemy-mark.png` into atlas UV for [`super::prim::UiPrimKind::ImageQuad`].
//! Non-guarantees: general PNG icon atlas; trademark license for forks (see TRADEMARKS.md).

#![forbid(unsafe_code)]

use std::io::Cursor;

use super::msdf::ATLAS_SIZE;

/// Bundled 256² product mark (official client only).
const MARK_PNG: &[u8] = include_bytes!("../../assets/brand/alchemy-mark.png");

/// Atlas UV for the mark (bottom-right quadrant of the 512² MSDF atlas).
pub const BRAND_MARK_UV: [f32; 4] = [0.5, 0.5, 1.0, 1.0];

const MARK_ORIGIN: u32 = ATLAS_SIZE / 2;
const MARK_SIZE: u32 = ATLAS_SIZE / 2;

/// Why [`blit_brand_mark_into_atlas`] failed (startup path only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrandBlitError {
    AtlasLen,
    Decode,
    ColorType,
}

impl std::fmt::Display for BrandBlitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AtlasLen => write!(f, "msdf atlas buffer length mismatch"),
            Self::Decode => write!(f, "alchemy-mark.png decode failed"),
            Self::ColorType => write!(f, "alchemy-mark.png color type not Rgba/Rgb"),
        }
    }
}

/// Blit the official mark into the bottom-right quadrant of an RGBA8 atlas buffer.
pub fn blit_brand_mark_into_atlas(atlas: &mut [u8]) -> Result<(), BrandBlitError> {
    let expected = (ATLAS_SIZE * ATLAS_SIZE * 4) as usize;
    if atlas.len() != expected {
        return Err(BrandBlitError::AtlasLen);
    }
    let (src_w, src_h, pixels) = decode_mark_rgba()?;
    // Nearest-neighbor scale into MARK_SIZE².
    for dy in 0..MARK_SIZE {
        for dx in 0..MARK_SIZE {
            let sx = (dx as u64 * src_w as u64 / MARK_SIZE as u64) as u32;
            let sy = (dy as u64 * src_h as u64 / MARK_SIZE as u64) as u32;
            let si = ((sy * src_w + sx) * 4) as usize;
            let di = (((MARK_ORIGIN + dy) * ATLAS_SIZE + (MARK_ORIGIN + dx)) * 4) as usize;
            if si + 4 <= pixels.len() && di + 4 <= atlas.len() {
                atlas[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
            }
        }
    }
    Ok(())
}

fn decode_mark_rgba() -> Result<(u32, u32, Vec<u8>), BrandBlitError> {
    let decoder = png::Decoder::new(Cursor::new(MARK_PNG));
    let mut reader = decoder.read_info().map_err(|_| BrandBlitError::Decode)?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|_| BrandBlitError::Decode)?;
    let w = info.width;
    let h = info.height;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => {
            let rgb = &buf[..info.buffer_size()];
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for &[r, g, b] in rgb.as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            out
        }
        _ => return Err(BrandBlitError::ColorType),
    };
    Ok((w, h, rgba))
}

/// Payload bits for ImageQuad (`[u0,v0,u1,v1]` as f32 bits).
#[inline]
pub fn brand_mark_payload() -> [u32; 4] {
    [
        BRAND_MARK_UV[0].to_bits(),
        BRAND_MARK_UV[1].to_bits(),
        BRAND_MARK_UV[2].to_bits(),
        BRAND_MARK_UV[3].to_bits(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_png_decodes_square() {
        let (w, h, px) = decode_mark_rgba().expect("decode mark");
        assert_eq!(w, h);
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(w >= 64);
    }

    #[test]
    fn blit_writes_quadrant() {
        let mut atlas = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
        blit_brand_mark_into_atlas(&mut atlas).expect("blit mark");
        // Center of brand quadrant should be non-zero after blit.
        let cx = MARK_ORIGIN + MARK_SIZE / 2;
        let cy = MARK_ORIGIN + MARK_SIZE / 2;
        let i = ((cy * ATLAS_SIZE + cx) * 4) as usize;
        let sum = u32::from(atlas[i]) + u32::from(atlas[i + 1]) + u32::from(atlas[i + 2]);
        assert!(sum > 0, "expected brand pixels in atlas quadrant");
    }

    #[test]
    fn blit_rejects_wrong_atlas_len() {
        let mut bad = vec![0u8; 16];
        assert_eq!(
            blit_brand_mark_into_atlas(&mut bad),
            Err(BrandBlitError::AtlasLen)
        );
    }
}
