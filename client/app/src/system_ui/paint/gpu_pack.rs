//! Pack [`AdaptedLayout`] into board-space `GpuUiPrim`s and per-node GPU spans.

use alchemy_ui_core::{PaintKind, PaintPrim};
use alchemy_ui_text::Tier2Atlas;

use crate::spatial_lens::glass::MUTED;
use crate::spatial_lens::msdf::{
    flags_for_size, msdf_glyph_payload, push_ascii_glyphs, uv_for_icon, AsciiGlyphBlit, IconId,
    DASH_ADVANCE_SCALE,
};
use crate::spatial_lens::prim::{
    pack_direct_number, pack_panel_kind, rounded_box_payload, GpuUiPrim, UiPrimKind,
};
use crate::spatial_lens::Tier2GpuSlot;

use super::model::{flip_y, AdaptedLayout, DrawMeta, GpuPrimSpan};

/// Pack adapted paint into `GpuUiPrim`s (board y-up). Fills `spans` with GPU ranges per paint node.
///
/// - Label: **entire** string ASCII → Tier1 MsdfGlyphs; else if `tier2` is `Some`, Tier2
///   dynamic atlas glyphs (x00fe); else one placeholder rect
/// - Icon: [`map_dash_icon`] hit → MsdfGlyph with [`TEXT`]; else muted flat rect (PNG atlas not in S2)
/// - `clip: None` → **full panel** scissor (CPU `font` / blit when clip is absent)
/// - `clip: Some` → that canvas xywh, flipped to board minmax
/// - Mixed labels (e.g. `"Hi日本語"`) intentionally use the **full** Tier2 raster path
///   (not Tier1 MSDF for the ASCII half) so one atlas/shaper owns the run
/// - Tier2 pin epoch: caller must have invoked [`Tier2Atlas::begin_frame`] on **that**
///   atlas once this render frame before packing it
pub fn pack_paint_to_gpu(
    adapted: &AdaptedLayout,
    panel_width_px: f32,
    panel_height_px: f32,
    panel_index: u16,
    out: &mut Vec<GpuUiPrim>,
    spans: &mut Vec<GpuPrimSpan>,
    tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
) {
    pack_slices_to_gpu(
        &adapted.paint.prims,
        &adapted.meta,
        panel_width_px,
        panel_height_px,
        panel_index,
        out,
        spans,
        tier2,
    );
}

/// Shared low-level slice packer (`PaintPrim` + `DrawMeta` → board-space `GpuUiPrim`s).
///
/// Used by both Dash UIX layers (`dash_panel`) and non-Dash tool overlays (`paint`).
#[allow(clippy::too_many_arguments)]
pub fn pack_slices_to_gpu(
    prims: &[PaintPrim],
    meta_slice: &[DrawMeta],
    panel_width_px: f32,
    panel_height_px: f32,
    panel_index: u16,
    out: &mut Vec<GpuUiPrim>,
    spans: &mut Vec<GpuPrimSpan>,
    mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
) {
    out.clear();
    spans.clear();
    debug_assert_eq!(prims.len(), meta_slice.len(), "paint/meta length mismatch");
    let panel_w = panel_width_px.max(1.0);
    let panel_h = panel_height_px.max(1.0);
    let panel_clip_xywh = [0.0, 0.0, panel_w, panel_h];

    for (prim, meta) in prims.iter().zip(meta_slice) {
        let board_rect = flip_y(prim.rect, panel_h);
        let clip_xywh = meta.clip.unwrap_or(panel_clip_xywh);
        let clip = flip_y_clip(clip_xywh, panel_h);
        let gpu_start = out.len() as u32;

        match prim.kind {
            PaintKind::DirectNumber => {
                let Some(dn) = meta.direct_number else {
                    debug_assert!(
                        false,
                        "PaintKind::DirectNumber requires meta.direct_number; skipping"
                    );
                    continue;
                };
                out.push(GpuUiPrim {
                    rect: board_rect,
                    clip_rect: clip,
                    payload: pack_direct_number(dn.value, dn.decimals),
                    panel_and_kind: pack_panel_kind(panel_index, UiPrimKind::DirectNumber, 0),
                    color_rgba: prim.color.packed(),
                    border_rgba: meta.border_rgba.unwrap_or(0),
                    binding_id: prim.key.0,
                });
            }
            PaintKind::Rect => {
                debug_assert!(
                    meta.direct_number.is_none(),
                    "Rect paint must not carry direct_number sidecar"
                );
                if meta.brand_mark {
                    out.push(GpuUiPrim {
                        rect: board_rect,
                        clip_rect: clip,
                        payload: crate::spatial_lens::brand::brand_mark_payload(),
                        panel_and_kind: pack_panel_kind(panel_index, UiPrimKind::ImageQuad, 0),
                        color_rgba: prim.color.packed(),
                        border_rgba: 0,
                        binding_id: prim.key.0,
                    });
                } else if let Some(uv) = meta.thumbnail_uv {
                    out.push(GpuUiPrim {
                        rect: board_rect,
                        clip_rect: clip,
                        payload: [
                            uv[0].to_bits(),
                            uv[1].to_bits(),
                            uv[2].to_bits(),
                            uv[3].to_bits(),
                        ],
                        panel_and_kind: pack_panel_kind(panel_index, UiPrimKind::ImageQuad, 1),
                        color_rgba: prim.color.packed(),
                        border_rgba: 0,
                        binding_id: prim.key.0,
                    });
                } else {
                    let payload = meta.rounded_payload.unwrap_or_else(|| {
                        rounded_box_payload(prim.radius_dp, prim.border_dp, 0.0)
                    });
                    let color_rgba = prim.color.packed();
                    let border_rgba = meta.border_rgba.unwrap_or(0);
                    let fill_alpha = (color_rgba >> 24) & 0xff;
                    let border_alpha = (border_rgba >> 24) & 0xff;
                    if fill_alpha != 0 || border_alpha != 0 {
                        let is_flat = payload[0] == 0
                            && payload[1] == 0
                            && payload[2] == 0
                            && border_alpha == 0;
                        let kind = if is_flat {
                            UiPrimKind::FlatRect
                        } else {
                            UiPrimKind::RoundedBox
                        };
                        out.push(GpuUiPrim {
                            rect: board_rect,
                            clip_rect: clip,
                            payload,
                            panel_and_kind: pack_panel_kind(panel_index, kind, 0),
                            color_rgba,
                            border_rgba,
                            binding_id: prim.key.0,
                        });
                    }
                }
            }
            PaintKind::GlyphRun => {
                if let Some(name) = meta.icon {
                    if let Some(id) = map_dash_icon(name) {
                        let uv = uv_for_icon(id);
                        let icon_h = board_rect[3].max(1.0);
                        let flags = flags_for_size(icon_h);
                        out.push(GpuUiPrim {
                            rect: board_rect,
                            clip_rect: clip,
                            payload: msdf_glyph_payload(uv),
                            panel_and_kind: pack_panel_kind(
                                panel_index,
                                UiPrimKind::MsdfGlyph,
                                flags,
                            ),
                            // Honor push_icon_colored tint (locked MUTED · x0141).
                            color_rgba: prim.color.packed(),
                            border_rgba: 0,
                            binding_id: prim.key.0,
                        });
                    } else {
                        // Unmapped Dash PNG icons → flat muted rect until icon atlas path exists.
                        out.push(placeholder_rect(
                            panel_index,
                            board_rect,
                            clip,
                            MUTED.packed(),
                            prim.key.0,
                        ));
                    }
                } else if let Some(label) = &meta.label {
                    if label_is_tier1_ascii(label.text.as_str()) {
                        // Keep host scale (size_dp/12); do not floor at 1.0 or small text overflows.
                        let scale = label.scale.max(0.5);
                        // x00f9: em size; layout quad = bearing + plane_* (pen uses advance).
                        let size_px = (12.0 * scale).max(8.0);
                        // Center the em box in taller GlyphRun rects so icons + labels share a midline.
                        let (origin_x, origin_y) = glyph_run_origin(panel_h, prim.rect, size_px);
                        let tracking = meta.advance_scale.unwrap_or(DASH_ADVANCE_SCALE);
                        let n = push_ascii_glyphs(
                            out,
                            AsciiGlyphBlit {
                                panel: panel_index,
                                origin_x,
                                origin_y,
                                size_px,
                                tracking,
                                clip,
                                color_rgba: prim.color.packed(),
                                binding_id: prim.key.0,
                                text: label.text.as_str(),
                                flags_override: None,
                            },
                        );
                        if n == 0 {
                            out.push(placeholder_rect(
                                panel_index,
                                board_rect,
                                clip,
                                prim.color.packed(),
                                prim.key.0,
                            ));
                        }
                    } else if let Some((atlas, which)) = tier2.as_mut() {
                        let scale = label.scale.max(0.5);
                        let size_px = (12.0 * scale).max(8.0);
                        let (origin_x, origin_y) = glyph_run_origin(panel_h, prim.rect, size_px);
                        let layout =
                            atlas.layout_glyphs(label.text.as_str(), origin_x, origin_y, size_px);
                        let flags_or = which.flags_or();
                        // Atlas pressure / pin: omit ⇒ whole-label placeholder (no partial text).
                        if layout.omitted_glyphs || layout.quads.is_empty() {
                            out.push(placeholder_rect(
                                panel_index,
                                board_rect,
                                clip,
                                prim.color.packed(),
                                prim.key.0,
                            ));
                        } else {
                            for q in layout.quads {
                                out.push(GpuUiPrim {
                                    rect: q.rect,
                                    clip_rect: clip,
                                    payload: msdf_glyph_payload(q.uv),
                                    panel_and_kind: pack_panel_kind(
                                        panel_index,
                                        UiPrimKind::MsdfGlyph,
                                        q.flags | flags_or,
                                    ),
                                    color_rgba: prim.color.packed(),
                                    border_rgba: 0,
                                    binding_id: prim.key.0,
                                });
                            }
                        }
                    } else {
                        out.push(placeholder_rect(
                            panel_index,
                            board_rect,
                            clip,
                            prim.color.packed(),
                            prim.key.0,
                        ));
                    }
                } else {
                    out.push(placeholder_rect(
                        panel_index,
                        board_rect,
                        clip,
                        prim.color.packed(),
                        prim.key.0,
                    ));
                }
            }
        }

        spans.push(GpuPrimSpan {
            key: prim.key,
            start: gpu_start,
            count: (out.len() as u32).saturating_sub(gpu_start),
        });
    }
}

/// Tier-1 path: every char is ASCII (empty → false → placeholder).
#[inline]
fn label_is_tier1_ascii(text: &str) -> bool {
    !text.is_empty() && text.is_ascii()
}

/// Board y-up origin for a label em box vertically centered in a GlyphRun rect.
///
/// Latin MSDF caps sit high in the em box; nudge down so titles share a midline
/// with square brand marks / icons.
#[inline]
fn glyph_run_origin(panel_h: f32, rect: [f32; 4], size_px: f32) -> (f32, f32) {
    let y_off = ((rect[3] - size_px) * 0.5).max(0.0) + size_px * 0.18;
    let canvas_top = rect[1] + y_off;
    let origin_y = panel_h - canvas_top - size_px;
    (rect[0], origin_y)
}

#[inline]
fn flip_y_clip(rect: [f32; 4], panel_h: f32) -> [f32; 4] {
    xywh_to_minmax(flip_y(rect, panel_h))
}

#[inline]
fn xywh_to_minmax(r: [f32; 4]) -> [f32; 4] {
    [r[0], r[1], r[0] + r[2], r[1] + r[3]]
}

/// Only names with a Tier-1 [`IconId`]. All other Dash PNG names stay placeholders (S2/S3).
pub(super) fn map_dash_icon(name: &str) -> Option<IconId> {
    match name {
        "close" => Some(IconId::Close),
        "check" => Some(IconId::Check),
        "chevron_right" => Some(IconId::ChevronRight),
        "chevron_down" => Some(IconId::ChevronDown),
        "link" => Some(IconId::Link),
        "server" => Some(IconId::Server),
        "home" => Some(IconId::Home),
        "inventory" | "inventory_2" => Some(IconId::Inventory),
        "public" | "sync" => Some(IconId::Public),
        "settings" => Some(IconId::Settings),
        "power" | "exit_to_app" => Some(IconId::Power),
        "wifi" | "streaming" => Some(IconId::Wifi),
        "shop" | "shopping_bag" => Some(IconId::Shop),
        "market" | "storefront" => Some(IconId::Market),
        "mic_mute" | "mic_off" => Some(IconId::MicMute),
        "mic_whisper" => Some(IconId::MicWhisper),
        "mic_normal" | "mic" => Some(IconId::MicNormal),
        "mic_shout" => Some(IconId::MicShout),
        "mic_broadcast" => Some(IconId::MicBroadcast),
        "volume_up" | "speaker" => Some(IconId::Speaker),
        "shield" | "hearing" => Some(IconId::Shield),
        _ => None,
    }
}

fn placeholder_rect(
    panel: u16,
    rect: [f32; 4],
    clip: [f32; 4],
    color: u32,
    binding: u32,
) -> GpuUiPrim {
    GpuUiPrim {
        rect,
        clip_rect: clip,
        payload: rounded_box_payload(0.0, 0.0, 0.0),
        panel_and_kind: pack_panel_kind(panel, UiPrimKind::RoundedBox, 0),
        color_rgba: color,
        border_rgba: 0,
        binding_id: binding,
    }
}
