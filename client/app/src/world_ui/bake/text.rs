//! Text glyph packing (`Tier-1` ASCII MSDF and `Tier-2` CJK dynamic atlas) for `world_ui` baking.
//!
//! Guarantees:
//! - Caps emitted glyph primitives at [`MAX_PRIMS_PER_CANVAS`].
//! - Fails closed (emits nothing) when `Tier2Atlas` omits glyphs under pin pressure.

use crate::spatial_lens::msdf::{
    measure_ascii_width, msdf_glyph_payload, push_ascii_glyphs, AsciiGlyphBlit, DASH_ADVANCE_SCALE,
};
use crate::spatial_lens::prim::{pack_panel_kind, GpuUiPrim, UiPrimKind};
use crate::spatial_lens::Tier2GpuSlot;
use alchemy_ui_text::Tier2Atlas;

use super::canvas::MAX_PRIMS_PER_CANVAS;

/// Pack a single-line UTF-8 text label into `out` within `board_rect` and `board_clip`.
///
/// Returns `true` when any Tier-2 CJK glyph was emitted.
#[allow(clippy::too_many_arguments)]
pub(super) fn pack_ui_text(
    text: &str,
    board_rect: [f32; 4],
    board_clip: [f32; 4],
    size_px: f32,
    align: u32,
    color_rgba: u32,
    out: &mut Vec<GpuUiPrim>,
    tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
) -> bool {
    let remaining = MAX_PRIMS_PER_CANVAS.saturating_sub(out.len());
    if remaining == 0 {
        return false;
    }
    let origin_y = board_rect[1] + (board_rect[3] - size_px) * 0.5;
    if text.is_ascii() {
        let clipped = if text.len() > remaining {
            &text[..remaining]
        } else {
            text
        };
        let text_w = measure_ascii_width(clipped, size_px, DASH_ADVANCE_SCALE);
        let origin_x = match align {
            1 => board_rect[0] + (board_rect[2] - text_w) * 0.5,
            2 => board_rect[0] + (board_rect[2] - text_w - 6.0).max(0.0),
            _ => board_rect[0] + 6.0,
        };
        push_ascii_glyphs(
            out,
            AsciiGlyphBlit {
                panel: 0,
                origin_x,
                origin_y,
                size_px,
                tracking: DASH_ADVANCE_SCALE,
                clip: board_clip,
                color_rgba,
                binding_id: 0,
                text: clipped,
                flags_override: None,
            },
        );
        false
    } else if let Some((atlas, slot)) = tier2 {
        let base_origin_x = board_rect[0] + 6.0;
        let layout = atlas.layout_glyphs(text, base_origin_x, origin_y, size_px);
        // Fail-closed: do not emit partially truncated glyph runs when atlas pin pressure omits glyphs.
        if layout.omitted_glyphs {
            return false;
        }
        let text_w = layout
            .quads
            .iter()
            .map(|q| (q.rect[0] + q.rect[2]) - base_origin_x)
            .fold(0.0_f32, f32::max);
        let align_dx = match align {
            1 => (board_rect[2] - text_w) * 0.5 - 6.0,
            2 => (board_rect[2] - text_w - 12.0).max(-6.0),
            _ => 0.0,
        };
        let flags_or = slot.flags_or();
        let mut emitted = false;
        for q in layout.quads {
            if out.len() >= MAX_PRIMS_PER_CANVAS {
                break;
            }
            let mut rect = q.rect;
            rect[0] += align_dx;
            out.push(GpuUiPrim {
                rect,
                clip_rect: board_clip,
                payload: msdf_glyph_payload(q.uv),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::MsdfGlyph, q.flags | flags_or),
                color_rgba,
                border_rgba: 0,
                binding_id: 0,
            });
            emitted = true;
        }
        emitted
    } else {
        false
    }
}
