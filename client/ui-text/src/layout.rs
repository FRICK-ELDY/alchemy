//! Single layout path: pen = advance+kern; quad = bearing + plane (em-fixed bake).

use crate::atlas::{
    baseline_from_line_bottom_em, metrics_for, select_atlas, AtlasKind, GlyphMetrics, ASCII_BASE,
    FLAG_RASTER,
};
use crate::shaper::kerning_em;

/// One placed glyph quad. `origin_y` is the **bottom of the em line box** (board y-up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaidOutGlyph {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub uv: [f32; 4],
    pub flags: u8,
    pub ch: u8,
    pub slot: u32,
    /// Pen x after this glyph (for tests / measure).
    pub pen_after: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct LayoutAscii {
    pub origin_x: f32,
    /// Bottom of the em line box (board y-up).
    pub origin_y: f32,
    pub size_px: f32,
    pub tracking: f32,
}

/// Lay out printable ASCII.
///
/// # Contract
/// - Pen: `x += kern(prev,cur) * size * tracking`, then `x += advance_em * size * tracking`.
/// - Quad: `bearing + plane_*` at baseline (not width=advance). Em-fixed bake keeps aspect.
/// - `origin_y` = line-box bottom; baseline = `origin_y + baseline_from_line_bottom_em * size`.
pub fn layout_ascii_glyphs(text: &str, opts: LayoutAscii) -> Vec<LaidOutGlyph> {
    let size = opts.size_px.max(1.0);
    let tracking = opts.tracking.max(0.1);
    let flags = match select_atlas(size, text) {
        AtlasKind::Raster => FLAG_RASTER,
        AtlasKind::Msdf => 0,
    };
    let baseline = opts.origin_y + baseline_from_line_bottom_em() * size;
    let mut out = Vec::new();
    let mut pen = opts.origin_x;
    let mut prev: Option<u8> = None;
    for ch in text.chars() {
        if !ch.is_ascii() {
            prev = None;
            continue;
        }
        let b = ch as u8;
        if !(ASCII_BASE..=0x7E).contains(&b) {
            prev = None;
            continue;
        }
        let slot = u32::from(b - ASCII_BASE);
        let m = metrics_for(slot).unwrap_or(GlyphMetrics {
            advance_em: 0.5,
            bearing_x_em: 0.0,
            bearing_y_em: 0.0,
            plane_w_em: 0.0,
            plane_h_em: 0.0,
            uv: [0.0; 4],
            has_ink: false,
        });
        if let Some(p) = prev {
            pen += kerning_em(p, b) * size * tracking;
        }
        let advance = m.advance_em * size * tracking;
        if b != b' ' && m.has_ink && m.plane_w_em > 0.0 && m.plane_h_em > 0.0 {
            let x = pen + m.bearing_x_em * size;
            let y = baseline + m.bearing_y_em * size;
            let w = m.plane_w_em * size;
            let h = m.plane_h_em * size;
            out.push(LaidOutGlyph {
                x,
                y,
                w,
                h,
                uv: m.uv,
                flags,
                ch: b,
                slot,
                pen_after: pen + advance,
            });
        }
        pen += advance;
        prev = Some(b);
    }
    out
}

pub fn measure_ascii_width(text: &str, size_px: f32, tracking: f32) -> f32 {
    let size = size_px.max(1.0);
    let tracking = tracking.max(0.1);
    let mut pen = 0.0_f32;
    let mut prev: Option<u8> = None;
    for ch in text.chars() {
        if !ch.is_ascii() {
            prev = None;
            continue;
        }
        let b = ch as u8;
        if !(ASCII_BASE..=0x7E).contains(&b) {
            prev = None;
            continue;
        }
        let slot = u32::from(b - ASCII_BASE);
        let m = metrics_for(slot).unwrap_or(GlyphMetrics {
            advance_em: 0.5,
            bearing_x_em: 0.0,
            bearing_y_em: 0.0,
            plane_w_em: 0.0,
            plane_h_em: 0.0,
            uv: [0.0; 4],
            has_ink: false,
        });
        if let Some(p) = prev {
            pen += kerning_em(p, b) * size * tracking;
        }
        pen += m.advance_em * size * tracking;
        prev = Some(b);
    }
    pen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shaper::kerning_em;

    #[test]
    fn plane_aspect_narrower_for_i_than_w() {
        let gs = layout_ascii_glyphs(
            "iW",
            LayoutAscii {
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: 20.0,
                tracking: 1.0,
            },
        );
        assert_eq!(gs.len(), 2);
        assert!(
            gs[0].w < gs[1].w,
            "i width {} should be < W width {}",
            gs[0].w,
            gs[1].w
        );
        // Heights roughly similar (em-fixed plane, not advance-stretched).
        let ratio = gs[0].w / gs[0].h;
        assert!(
            ratio < 0.7,
            "i should be vertically biased, w/h={ratio}"
        );
    }

    #[test]
    fn pen_step_matches_advance_plus_kern() {
        let size = 16.0;
        let tracking = 1.0;
        let text = "AV"; // often has kern
        let gs = layout_ascii_glyphs(
            text,
            LayoutAscii {
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: size,
                tracking,
            },
        );
        assert!(gs.len() >= 2);
        let m0 = metrics_for(gs[0].slot).unwrap();
        let expected_pen_after_first = m0.advance_em * size * tracking;
        assert!((gs[0].pen_after - expected_pen_after_first).abs() < 1e-3);
        let expected_second_pen = expected_pen_after_first
            + kerning_em(gs[0].ch, gs[1].ch) * size * tracking;
        let m1 = metrics_for(gs[1].slot).unwrap();
        // Quad x = pen + bearing (not pen alone).
        assert!((gs[1].x - (expected_second_pen + m1.bearing_x_em * size)).abs() < 1e-3);
        let w = measure_ascii_width(text, size, tracking);
        assert!((w - gs.last().unwrap().pen_after).abs() < 1e-3);
    }

    #[test]
    fn measure_matches_final_pen() {
        let text = "Hi";
        let w = measure_ascii_width(text, 16.0, 1.0);
        let gs = layout_ascii_glyphs(
            text,
            LayoutAscii {
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: 16.0,
                tracking: 1.0,
            },
        );
        assert!((w - gs.last().unwrap().pen_after).abs() < 1e-3);
    }
}
