//! Primitive emission, text glyph packing, and scene property readers for `UiCanvas` baking.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR, UI_IMAGE_DEFAULT_BORDER_COLOR,
    UI_IMAGE_DEFAULT_BORDER_WIDTH, UI_IMAGE_DEFAULT_COLOR, UI_IMAGE_DEFAULT_CORNER_RADIUS,
    UI_TEXT_DEFAULT_COLOR, UI_TEXT_DEFAULT_SIZE,
};
use alchemy_shared_sim::{ComponentId, PropValue, SceneStore};
use alchemy_ui_text::Tier2Atlas;

use crate::spatial_lens::msdf::{
    measure_ascii_width, msdf_glyph_payload, push_ascii_glyphs, AsciiGlyphBlit, DASH_ADVANCE_SCALE,
};
use crate::spatial_lens::prim::{
    pack_panel_kind, pack_rgba8, rounded_box_payload, GpuUiPrim, UiPrimKind,
};
use crate::spatial_lens::Tier2GpuSlot;

use super::super::layout::{LaidOutNode, UiRectPx};
use super::cache::{ButtonHitRect, WorldUiHoverState, MAX_PRIMS_PER_CANVAS};

/// Emit GPU primitives and interactive button hit rects for one laid-out `UiCanvas`.
///
/// Returns `(prims, buttons, used_tier2_glyphs)`.
pub(super) fn emit_canvas_prims(
    scene: &SceneStore,
    layout: &[LaidOutNode],
    res_x: f32,
    res_y: f32,
    bg_color: [f32; 4],
    hover: WorldUiHoverState,
    mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
) -> (Vec<GpuUiPrim>, Vec<ButtonHitRect>, bool) {
    let mut prims = Vec::new();
    let mut buttons = Vec::new();
    let mut has_tier2_glyphs = false;
    let full_clip = [0.0, 0.0, res_x, res_y];

    // Canvas background plate.
    if bg_color[3] > 0.001 && prims.len() < MAX_PRIMS_PER_CANVAS {
        prims.push(GpuUiPrim {
            rect: [0.0, 0.0, res_x, res_y],
            clip_rect: full_clip,
            payload: rounded_box_payload(12.0, 1.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba_f32(bg_color),
            border_rgba: pack_rgba8(90, 108, 138, 180),
            binding_id: 0,
        });
    }

    for node in layout {
        let board_rect = canvas_to_board_rect(node.rect, res_y);
        let board_clip = canvas_to_board_clip(node.clip, res_y);

        // Always register interactive buttons even if prim budget is already full.
        let button_override = node.button_cid.and_then(|bcid| {
            let pulse = match scene.component_property(bcid, edit_field_id::UI_BUTTON_PULSE) {
                Some(PropValue::U32(p)) => *p,
                _ => 0,
            };
            buttons.push(ButtonHitRect {
                entity_id: node.entity_id,
                component_id: bcid,
                rect: node.rect,
                clip: node.clip,
                current_pulse: pulse,
            });
            if hover.pressed_button == Some(bcid) {
                Some(read_rgba(
                    scene,
                    bcid,
                    edit_field_id::UI_BUTTON_PRESS_COLOR,
                    UI_BUTTON_DEFAULT_PRESS_COLOR,
                ))
            } else if hover.hovered_button == Some(bcid) {
                Some(read_rgba(
                    scene,
                    bcid,
                    edit_field_id::UI_BUTTON_HOVER_COLOR,
                    UI_BUTTON_DEFAULT_HOVER_COLOR,
                ))
            } else {
                None
            }
        });

        if prims.len() >= MAX_PRIMS_PER_CANVAS {
            continue;
        }

        // UiImage (or fallback button plate when UiButton is attached without UiImage).
        if let Some(icid) = node.image_cid {
            let fill = button_override.unwrap_or_else(|| {
                read_rgba(
                    scene,
                    icid,
                    edit_field_id::UI_IMAGE_COLOR,
                    UI_IMAGE_DEFAULT_COLOR,
                )
            });
            let border = read_rgba(
                scene,
                icid,
                edit_field_id::UI_IMAGE_BORDER_COLOR,
                UI_IMAGE_DEFAULT_BORDER_COLOR,
            );
            let radius = read_f32_range(
                scene,
                icid,
                edit_field_id::UI_IMAGE_CORNER_RADIUS,
                0.0,
                256.0,
                UI_IMAGE_DEFAULT_CORNER_RADIUS,
            );
            let border_w = read_f32_range(
                scene,
                icid,
                edit_field_id::UI_IMAGE_BORDER_WIDTH,
                0.0,
                64.0,
                UI_IMAGE_DEFAULT_BORDER_WIDTH,
            );
            if prims.len() < MAX_PRIMS_PER_CANVAS {
                prims.push(GpuUiPrim {
                    rect: board_rect,
                    clip_rect: board_clip,
                    payload: rounded_box_payload(radius, border_w, 0.0),
                    panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                    color_rgba: pack_rgba_f32(fill),
                    border_rgba: pack_rgba_f32(border),
                    binding_id: 0,
                });
            }
        } else if node.button_cid.is_some() && prims.len() < MAX_PRIMS_PER_CANVAS {
            let fill = button_override.unwrap_or(UI_IMAGE_DEFAULT_COLOR);
            prims.push(GpuUiPrim {
                rect: board_rect,
                clip_rect: board_clip,
                payload: rounded_box_payload(8.0, 1.0, 0.0),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                color_rgba: pack_rgba_f32(fill),
                border_rgba: pack_rgba_f32(UI_IMAGE_DEFAULT_BORDER_COLOR),
                binding_id: 0,
            });
        }

        // UiText label.
        if let Some(tcid) = node.text_cid {
            let text = match scene.component_property(tcid, edit_field_id::UI_TEXT_CONTENT) {
                Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("Label"),
                _ => "Label",
            };
            if !text.is_empty() && prims.len() < MAX_PRIMS_PER_CANVAS {
                let color = read_rgba(
                    scene,
                    tcid,
                    edit_field_id::UI_TEXT_COLOR,
                    UI_TEXT_DEFAULT_COLOR,
                );
                let size_px = read_f32_range(
                    scene,
                    tcid,
                    edit_field_id::UI_TEXT_SIZE,
                    8.0,
                    160.0,
                    UI_TEXT_DEFAULT_SIZE,
                );
                let align = match scene.component_property(tcid, edit_field_id::UI_TEXT_ALIGN) {
                    Some(PropValue::U32(a)) if *a <= 2 => *a,
                    _ => 0,
                };
                let used_tier2 = pack_ui_text(
                    text,
                    board_rect,
                    board_clip,
                    size_px,
                    align,
                    pack_rgba_f32(color),
                    &mut prims,
                    tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                );
                has_tier2_glyphs |= used_tier2;
            }
        }
    }

    (prims, buttons, has_tier2_glyphs)
}

#[allow(clippy::too_many_arguments)]
fn pack_ui_text(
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

/// Convert canvas-space rect (top-left origin, Y-down) to board-space rect (bottom-left, Y-up).
#[inline]
fn canvas_to_board_rect(r: UiRectPx, canvas_h: f32) -> [f32; 4] {
    [r.x, canvas_h - (r.y + r.h), r.w, r.h]
}

/// Convert canvas-space clip rect to board-space `[min_x, min_y, max_x, max_y]`.
#[inline]
fn canvas_to_board_clip(c: UiRectPx, canvas_h: f32) -> [f32; 4] {
    [c.x, canvas_h - (c.y + c.h), c.x + c.w, canvas_h - c.y]
}

/// Pack `[r, g, b, a]` in `0.0..=1.0` into premultiplied-ready RGBA8 `u32`.
#[inline]
fn pack_rgba_f32(c: [f32; 4]) -> u32 {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    pack_rgba8(to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(c[3]))
}

pub(super) fn read_f32_range(
    store: &SceneStore,
    cid: ComponentId,
    field_id: u32,
    min: f32,
    max: f32,
    default: f32,
) -> f32 {
    match store.component_property(cid, field_id) {
        Some(PropValue::F32(v)) if v.is_finite() && (*v >= min && *v <= max) => *v,
        _ => default,
    }
}

pub(super) fn read_rgba(
    store: &SceneStore,
    cid: ComponentId,
    field_id: u32,
    default: [f32; 4],
) -> [f32; 4] {
    match store.component_property(cid, field_id) {
        Some(PropValue::F32x4(c)) if c.iter().all(|v| v.is_finite()) => *c,
        _ => default,
    }
}
