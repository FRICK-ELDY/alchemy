//! T1 [`TextShaper`] over bundled metrics + measure LRU.

use std::collections::HashMap;

use alchemy_ui_core::{FontId, LineMetrics as CoreLineMetrics, ShapedRun, TextShaper};

use crate::atlas::{metrics_for, select_atlas, AtlasKind, ASCII_BASE, FLAG_RASTER};
use crate::chain::{FontChain, BUNDLED_DEFAULT};
use crate::layout::{
    layout_ascii_glyphs, measure_ascii_width, measure_line, non_ascii_advance_em, LayoutAscii,
};

const MEASURE_LRU_CAP: usize = 256;

/// Default bundled-font shaper (foundation F2.5).
#[derive(Debug, Default)]
pub struct DefaultShaper {
    pub chain: FontChain,
    measure_cache: HashMap<(u64, u16, u32), f32>,
    /// LRU order: front = oldest, back = newest.
    measure_order: Vec<(u64, u16, u32)>,
}

impl DefaultShaper {
    pub fn new(chain: FontChain) -> Self {
        Self {
            chain,
            measure_cache: HashMap::new(),
            measure_order: Vec::new(),
        }
    }

    fn font_has_ascii(&self, font: FontId) -> bool {
        font == BUNDLED_DEFAULT
    }

    fn hash_text(text: &str) -> u64 {
        let mut h = 0xcbf29ce484222325u64;
        for b in text.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }

    fn size_key(size_dp: f32) -> u32 {
        size_dp.to_bits()
    }

    fn touch_lru(&mut self, key: (u64, u16, u32)) {
        if let Some(i) = self.measure_order.iter().position(|k| *k == key) {
            self.measure_order.remove(i);
        }
        self.measure_order.push(key);
    }
}

impl TextShaper for DefaultShaper {
    fn shape(&mut self, text: &str, font_id: FontId, size_dp: f32) -> ShapedRun {
        let _ = self.chain.resolve_for_glyph(|f| {
            self.font_has_ascii(f) || (f == font_id && self.font_has_ascii(f))
        });
        let size = size_dp.max(1.0);
        // Pen contract matches measure_ascii_width / layout (advance + kern).
        // Quad placement is layout_ascii_glyphs only — shaped.x is pen, not bearing.
        let mut run = ShapedRun::default();
        let mut pen = 0.0_f32;
        let mut prev: Option<u8> = None;
        for (cluster, ch) in text.chars().enumerate() {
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
                run.glyph_id.push(slot as u16);
                run.font_id.push(BUNDLED_DEFAULT.0);
                run.x.push(pen);
                run.advance.push(adv);
                run.cluster.push(cluster as u32);
                pen += adv;
                prev = Some(b);
            } else {
                let adv = size * non_ascii_advance_em(ch);
                run.glyph_id.push(0);
                run.font_id.push(BUNDLED_DEFAULT.0);
                run.x.push(pen);
                run.advance.push(adv);
                run.cluster.push(cluster as u32);
                pen += adv;
                prev = None;
            }
        }
        run
    }

    fn measure_width(&mut self, text: &str, font_id: FontId, size_dp: f32) -> f32 {
        let key = (Self::hash_text(text), font_id.0, Self::size_key(size_dp));
        if let Some(w) = self.measure_cache.get(&key).copied() {
            self.touch_lru(key);
            return w;
        }
        let w = if text.is_ascii() {
            measure_ascii_width(text, size_dp, 1.0)
        } else {
            self.shape(text, font_id, size_dp).width()
        };
        if self.measure_cache.len() >= MEASURE_LRU_CAP {
            if let Some(old) = self.measure_order.first().copied() {
                self.measure_cache.remove(&old);
                self.measure_order.remove(0);
            }
        }
        self.measure_cache.insert(key, w);
        self.measure_order.push(key);
        w
    }

    fn measure_line(&mut self, text: &str, font_id: FontId, size_dp: f32) -> CoreLineMetrics {
        let _ = font_id;
        let m = measure_line(text, size_dp);
        CoreLineMetrics {
            width: m.width,
            ascent: m.ascent,
            descent: m.descent,
            line_height: m.line_height,
        }
    }
}

/// Sparse ASCII kerning from bake. Missing pair → 0.
pub(crate) fn kerning_em(left: u8, right: u8) -> f32 {
    let table = KERN.get_or_init(load_kern);
    let key = (u16::from(left) << 8) | u16::from(right);
    table
        .binary_search_by_key(&key, |e| e.0)
        .ok()
        .map(|i| table[i].1)
        .unwrap_or(0.0)
}

static KERN: std::sync::OnceLock<Vec<(u16, f32)>> = std::sync::OnceLock::new();

fn load_kern() -> Vec<(u16, f32)> {
    let raw = include_bytes!(concat!(env!("OUT_DIR"), "/kern_pairs.bin"));
    if raw.len() < 4 {
        return Vec::new();
    }
    let count = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
    let mut out = Vec::with_capacity(count);
    let mut o = 4;
    for _ in 0..count {
        if o + 8 > raw.len() {
            break;
        }
        let key = u16::from_le_bytes(raw[o..o + 2].try_into().unwrap());
        o += 4; // key u16 + pad u16
        let v = f32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
        o += 4;
        out.push((key, v));
    }
    out.sort_by_key(|e| e.0);
    out
}

/// Args for emitting GPU glyph quads from a shaped ASCII label.
pub struct ShapedGlyphBlit<'a> {
    pub origin_x: f32,
    pub origin_y: f32,
    pub size_px: f32,
    pub tracking: f32,
    pub text: &'a str,
    pub push: &'a mut dyn FnMut(GlyphQuad),
}

/// One glyph quad in board space (caller maps to GpuUiPrim).
#[derive(Clone, Copy, Debug)]
pub struct GlyphQuad {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub flags: u8,
}

/// Emit glyph quads via [`layout_ascii_glyphs`] (O(n); shared with Dash / Lens).
pub fn push_shaped_glyphs(_shaper: &mut DefaultShaper, args: ShapedGlyphBlit<'_>) -> usize {
    let laid = layout_ascii_glyphs(
        args.text,
        LayoutAscii {
            origin_x: args.origin_x,
            origin_y: args.origin_y,
            size_px: args.size_px,
            tracking: args.tracking,
        },
    );
    let n = laid.len();
    for g in laid {
        (args.push)(GlyphQuad {
            rect: [g.x, g.y, g.w, g.h],
            uv: g.uv,
            flags: g.flags,
        });
    }
    n
}

/// Atlas flags for a chrome / icon size (no string).
pub fn flags_for_size(size_px: f32) -> u8 {
    match select_atlas(size_px, "A") {
        AtlasKind::Raster => FLAG_RASTER,
        AtlasKind::Msdf => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_ascii_width() {
        let mut s = DefaultShaper::default();
        let w = s.measure_width("Hi", BUNDLED_DEFAULT, 16.0);
        assert!(w > 0.0);
        let w2 = s.measure_width("Hi", BUNDLED_DEFAULT, 16.0);
        assert_eq!(w, w2);
        let run = s.shape("Hi", BUNDLED_DEFAULT, 16.0);
        assert!((run.width() - w).abs() < 1e-3);
        assert!((w - measure_ascii_width("Hi", 16.0, 1.0)).abs() < 1e-3);
    }

    #[test]
    fn push_shaped_matches_layout_count() {
        let mut s = DefaultShaper::default();
        let mut n = 0;
        let pushed = push_shaped_glyphs(
            &mut s,
            ShapedGlyphBlit {
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: 16.0,
                tracking: 1.0,
                text: "Hi",
                push: &mut |_| n += 1,
            },
        );
        assert_eq!(pushed, 2);
        assert_eq!(n, 2);
    }
}
