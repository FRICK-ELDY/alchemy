//! Tier-1 Static MSDF / raster atlas facade (x00ed → x00f9 / foundation F2.5).
//!
//! Guarantees: re-exports [`alchemy_ui_text`] atlas UV / AA contracts used by Spatial Lens
//! and `paint_adapter`. Glyph placement goes through [`alchemy_ui_text::layout_ascii_glyphs`]
//! (pen = advance+kern; quad = bearing + plane from em-fixed bake). Atlas from Source Sans 3.
//! Tier2 CJK dynamic atlas lives in [`alchemy_ui_text::Tier2Atlas`] (x00fe).
//! Non-guarantees: Y-flip in WGSL (`1.0 - local_uv.y`) is intentional
//! (board y-up vs atlas row-down); on-device visual sign-off is separate.

#![forbid(unsafe_code)]

#[allow(unused_imports)] // facade re-exports for Lens / paint_adapter callers
pub use alchemy_ui_text::{
    atlas_aa_half_wgsl_const, atlas_ascii_base_wgsl_const, atlas_cell_wgsl_const,
    atlas_grid_wgsl_const, atlas_pad_wgsl_const, atlas_size_wgsl_const, direct_number_code_uv,
    flags_for_size, glyph_payload as msdf_glyph_payload, layout_ascii_glyphs, measure_ascii_width,
    metrics_for, msdf_atlas_rgba, raster_atlas_rgba, select_atlas, uv_for_ascii, uv_for_icon,
    AtlasKind, IconId, LayoutAscii, ASCII_BASE, ATLAS_SIZE, FLAG_RASTER, FLAG_TIER2,
    MSDF_AA_HALF_WIDTH, MSDF_AA_HALF_WIDTH_WGSL, TIER2_ATLAS_SIZE,
};

use super::prim::{pack_panel_kind, GpuUiPrim, UiPrimKind};

/// Default tracking for Spatial Lens chrome (slightly tight).
pub const MSDF_ADVANCE_SCALE: f32 = 0.7;
/// Dash labels: slight extra tracking.
pub const DASH_ADVANCE_SCALE: f32 = 1.05;

/// Args for [`push_ascii_glyphs`].
pub struct AsciiGlyphBlit<'a> {
    pub panel: u16,
    pub origin_x: f32,
    pub origin_y: f32,
    /// Em size in px (pen uses advance_em × size × tracking; quad uses plane_* × size).
    pub size_px: f32,
    pub tracking: f32,
    pub clip: [f32; 4],
    pub color_rgba: u32,
    pub binding_id: u32,
    pub text: &'a str,
    /// When `None`, flags come from [`select_atlas`] / [`layout_ascii_glyphs`].
    pub flags_override: Option<u8>,
}

/// Emit one MsdfGlyph prim per ink ASCII glyph via shared ui-text layout (kern + advance).
pub fn push_ascii_glyphs(out: &mut Vec<GpuUiPrim>, args: AsciiGlyphBlit<'_>) -> usize {
    debug_assert!(
        args.text.is_ascii(),
        "Tier-1 MsdfGlyph labels must be ASCII; got {:?}",
        args.text
    );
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
        let flags = args.flags_override.unwrap_or(g.flags);
        out.push(GpuUiPrim {
            rect: [g.x, g.y, g.w, g.h],
            clip_rect: args.clip,
            payload: msdf_glyph_payload(g.uv),
            panel_and_kind: pack_panel_kind(args.panel, UiPrimKind::MsdfGlyph, flags),
            color_rgba: args.color_rgba,
            border_rgba: 0,
            binding_id: args.binding_id,
        });
    }
    n
}

/// Resident Static MSDF atlas (RGBA8) — ui-text bake.
pub fn bake_static_atlas() -> &'static [u8] {
    msdf_atlas_rgba()
}

/// Resident raster atlas (RGBA8 grayscale).
pub fn bake_raster_atlas() -> &'static [u8] {
    raster_atlas_rgba()
}

#[cfg(test)]
mod tests {
    use super::super::prim::unpack_kind;
    use super::*;

    #[test]
    fn atlas_size_and_coverage() {
        let atlas = bake_static_atlas();
        assert_eq!(atlas.len(), (ATLAS_SIZE * ATLAS_SIZE * 4) as usize);
        assert!(std::ptr::eq(atlas.as_ptr(), bake_static_atlas().as_ptr()));
        let uv = uv_for_ascii(b'0').expect("digit 0");
        assert!(cell_has_ink(atlas, uv), "digit 0 cell should have MSDF ink");
        let uv_a = uv_for_ascii(b'A').expect("A");
        assert!(cell_has_ink(atlas, uv_a), "A cell should have MSDF ink");
    }

    #[test]
    fn ascii_uv_and_unknown() {
        assert!(uv_for_ascii(b'9').is_some());
        assert!(uv_for_ascii(0x01).is_none());
        assert!(uv_for_ascii(0x7F).is_none());
        let icon = uv_for_icon(IconId::Close);
        assert!(icon[2] > icon[0] && icon[3] > icon[1]);
    }

    #[test]
    fn aa_half_wgsl_literal_matches_f32() {
        let parsed: f32 = MSDF_AA_HALF_WIDTH_WGSL.parse().expect("AA literal");
        assert_eq!(parsed, MSDF_AA_HALF_WIDTH);
    }

    #[test]
    fn push_ascii_emits_msdf_prims_with_advance_widths() {
        let mut out = Vec::new();
        let n = push_ascii_glyphs(
            &mut out,
            AsciiGlyphBlit {
                panel: 0,
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: 16.0,
                tracking: 1.0,
                clip: [0.0, 0.0, 200.0, 100.0],
                color_rgba: 0xffffffff,
                binding_id: 0,
                text: "Hi",
                flags_override: Some(0),
            },
        );
        assert_eq!(n, 2);
        assert_eq!(out.len(), 2);
        assert_eq!(unpack_kind(out[0].panel_and_kind), UiPrimKind::MsdfGlyph);
        assert_eq!(unpack_kind(out[1].panel_and_kind), UiPrimKind::MsdfGlyph);
        // Plane quads: positive size; second glyph pen advances past first ink.
        assert!(out[0].rect[2] > 0.0 && out[0].rect[3] > 0.0);
        assert!(out[1].rect[0] > out[0].rect[0]);
        // Narrow vs wide plane: 'i' plane_w < 'W' plane_w at same size.
        let mut narrow = Vec::new();
        push_ascii_glyphs(
            &mut narrow,
            AsciiGlyphBlit {
                panel: 0,
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: 20.0,
                tracking: 1.0,
                clip: [0.0, 0.0, 100.0, 100.0],
                color_rgba: 0xffffffff,
                binding_id: 0,
                text: "i",
                flags_override: Some(0),
            },
        );
        let mut wide = Vec::new();
        push_ascii_glyphs(
            &mut wide,
            AsciiGlyphBlit {
                panel: 0,
                origin_x: 0.0,
                origin_y: 0.0,
                size_px: 20.0,
                tracking: 1.0,
                clip: [0.0, 0.0, 100.0, 100.0],
                color_rgba: 0xffffffff,
                binding_id: 0,
                text: "W",
                flags_override: Some(0),
            },
        );
        assert!(
            narrow[0].rect[2] < wide[0].rect[2],
            "i width {} should be < W width {}",
            narrow[0].rect[2],
            wide[0].rect[2]
        );
    }

    fn cell_has_ink(atlas: &[u8], uv: [f32; 4]) -> bool {
        let u0 = (uv[0] * ATLAS_SIZE as f32) as u32;
        let v0 = (uv[1] * ATLAS_SIZE as f32) as u32;
        let u1 = (uv[2] * ATLAS_SIZE as f32).ceil() as u32;
        let v1 = (uv[3] * ATLAS_SIZE as f32).ceil() as u32;
        for v in v0..v1.min(ATLAS_SIZE) {
            for u in u0..u1.min(ATLAS_SIZE) {
                let i = ((v * ATLAS_SIZE + u) * 4) as usize;
                if (32..224).contains(&atlas[i]) {
                    return true;
                }
            }
        }
        false
    }
}
