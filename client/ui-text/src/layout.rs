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

/// Single-line metrics in dp / px (same units as `size_dp`).
///
/// Em box height is `size_dp`. `descent` is the distance from the line-box bottom
/// up to the baseline (`baseline_from_line_bottom_em * size`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    /// `ascent + descent` (== `size_dp` for the em box).
    pub line_height: f32,
}

/// Horizontal / vertical alignment inside a rect (canvas top-left / y-down).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// Conservative advance width (in em) for non-ASCII characters in Tier-1 layout estimation.
///
/// Fullwidth / CJK ideographs, Kana, and CJK punctuation occupy ~1.0 em in Noto Sans JP
/// (`Tier2Atlas`), whereas narrower non-ASCII punctuation (e.g. middle dot `·`) stays ~0.5 em.
#[inline]
pub(crate) fn non_ascii_advance_em(ch: char) -> f32 {
    let cp = ch as u32;
    let is_wide = matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    );
    if is_wide {
        1.0
    } else {
        0.5
    }
}

/// Measure one line. ASCII uses Tier-1 advances; mixed / non-ASCII uses the same wide/narrow
/// fallback advance as [`alchemy_ui_core::TextShaper::shape`] on [`crate::DefaultShaper`].
pub fn measure_line(text: &str, size_dp: f32) -> LineMetrics {
    let size = size_dp.max(1.0);
    let width = if text.is_ascii() {
        measure_ascii_width(text, size, 1.0)
    } else {
        // Match DefaultShaper: ASCII real metrics + wide/narrow non-ASCII fallback.
        let mut pen = 0.0_f32;
        let mut prev: Option<u8> = None;
        for ch in text.chars() {
            if ch.is_ascii() {
                let b = ch as u8;
                if !(ASCII_BASE..=0x7E).contains(&b) {
                    prev = None;
                    continue;
                }
                if let Some(p) = prev {
                    pen += kerning_em(p, b) * size;
                }
                let slot = u32::from(b - ASCII_BASE);
                let adv = metrics_for(slot)
                    .map(|m| m.advance_em * size)
                    .unwrap_or(size * 0.5);
                pen += adv;
                prev = Some(b);
            } else {
                pen += size * non_ascii_advance_em(ch);
                prev = None;
            }
        }
        pen
    };
    let descent = baseline_from_line_bottom_em() * size;
    let ascent = (size - descent).max(0.0);
    LineMetrics {
        width,
        ascent,
        descent,
        line_height: size,
    }
}

/// Top-left of the line box inside `rect` `[x, y, w, h]` (canvas y-down).
pub fn align_in_rect(
    metrics: LineMetrics,
    rect: [f32; 4],
    horizontal: Align,
    vertical: Align,
) -> [f32; 2] {
    let [x, y, w, h] = rect;
    let ox = match horizontal {
        Align::Start => x,
        Align::Center => x + (w - metrics.width) * 0.5,
        Align::End => x + (w - metrics.width),
    };
    let oy = match vertical {
        Align::Start => y,
        Align::Center => y + (h - metrics.line_height) * 0.5,
        Align::End => y + (h - metrics.line_height),
    };
    [ox, oy]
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
        assert!(ratio < 0.7, "i should be vertically biased, w/h={ratio}");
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
        let expected_second_pen =
            expected_pen_after_first + kerning_em(gs[0].ch, gs[1].ch) * size * tracking;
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

    #[test]
    fn measure_line_ascii_matches_width() {
        let m = measure_line("Hello", 16.0);
        assert!((m.width - measure_ascii_width("Hello", 16.0, 1.0)).abs() < 1e-3);
        assert!((m.line_height - 16.0).abs() < 1e-3);
        assert!((m.ascent + m.descent - m.line_height).abs() < 1e-3);
    }

    #[test]
    fn align_in_rect_centers() {
        let m = LineMetrics {
            width: 40.0,
            ascent: 12.0,
            descent: 4.0,
            line_height: 16.0,
        };
        let [ox, oy] = align_in_rect(m, [10.0, 20.0, 100.0, 40.0], Align::Center, Align::Center);
        assert!((ox - 40.0).abs() < 1e-3);
        assert!((oy - 32.0).abs() < 1e-3);
    }

    #[test]
    fn measure_line_reserves_fullwidth_for_cjk_and_mixed_scripts() {
        let size = 16.0;
        let ja = measure_line("表示設定", size);
        assert!(
            (ja.width - 4.0 * size).abs() < 1e-3,
            "4 CJK chars should reserve 4em, got {}",
            ja.width
        );
        let mixed = measure_line("田中 Alice", size);
        let expected = 2.0 * size + measure_ascii_width(" Alice", size, 1.0);
        assert!(
            (mixed.width - expected).abs() < 1e-3,
            "mixed width {} != expected {expected}",
            mixed.width
        );
    }
}
