//! Phase B widget primitive emission (`ModalOverlay` backdrop + `TextField` · s-1119).

use alchemy_shared_sim::{ComponentId, EntityId, SceneStore};
use alchemy_ui_text::Tier2Atlas;

use crate::spatial_lens::prim::{
    pack_panel_kind, pack_rgba8, rounded_box_payload, GpuUiPrim, UiPrimKind,
};
use crate::spatial_lens::Tier2GpuSlot;

use super::super::layout::{
    read_modal_overlay_spec_by_cid, read_text_field_spec_by_cid, UiRectPx,
};
use super::super::text_field::TextFieldEditState;
use super::canvas::{WidgetHitRect, WorldUiWidgetKind, MAX_PRIMS_PER_CANVAS};
use super::text::pack_ui_text;
use super::widgets::{canvas_to_board_rect, pack_rgba_f32, Wave3NodeCtx};

/// Emit a full-canvas dimmed backdrop and ray-blocking hit region for an active `ModalOverlay`.
pub(super) fn emit_modal_backdrop(
    scene: &SceneStore,
    entity_id: EntityId,
    mcid: ComponentId,
    res_x: f32,
    res_y: f32,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) {
    let spec = read_modal_overlay_spec_by_cid(scene, mcid);
    if !spec.active {
        return;
    }
    let full_rect = UiRectPx {
        x: 0.0,
        y: 0.0,
        w: res_x,
        h: res_y,
    };
    let full_clip = [0.0, 0.0, res_x, res_y];
    if spec.dim_color[3] > 0.001 && out_prims.len() < MAX_PRIMS_PER_CANVAS {
        out_prims.push(GpuUiPrim {
            rect: [0.0, 0.0, res_x, res_y],
            clip_rect: full_clip,
            payload: rounded_box_payload(0.0, 0.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba_f32(spec.dim_color),
            border_rgba: 0,
            binding_id: 0,
        });
    }
    out_widgets.push(WidgetHitRect {
        entity_id,
        component_id: mcid,
        rect: full_rect,
        clip: full_rect,
        kind: WorldUiWidgetKind::ModalBackdrop {
            close_on_backdrop: spec.close_on_backdrop,
            z_order: spec.z_order,
        },
        polar_arc: None,
        prim_index: None,
        image_cid: None,
        outlined_arc_cid: None,
        scroll_parent: None,
    });
}

/// Emit primitives (selection highlight, masked/plain text + IME preedit, caret) and hit region
/// for a `TextField` widget. Returns `true` when any Tier-2 CJK glyph was emitted.
pub(super) fn emit_text_field(
    scene: &SceneStore,
    ctx: &Wave3NodeCtx,
    tf_cid: ComponentId,
    text_field_state: Option<&TextFieldEditState>,
    tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) -> bool {
    let spec = read_text_field_spec_by_cid(scene, tf_cid);
    let focused_state = text_field_state.filter(|st| st.focused_component() == Some(tf_cid));
    let is_focused = focused_state.is_some();

    if is_focused && out_prims.len() < MAX_PRIMS_PER_CANVAS {
        out_prims.push(GpuUiPrim {
            rect: canvas_to_board_rect(ctx.node_rect, ctx.res_y),
            clip_rect: ctx.board_clip,
            payload: rounded_box_payload(6.0, 2.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba8(20, 30, 48, 90),
            border_rgba: pack_rgba_f32(spec.caret_color),
            binding_id: 0,
        });
    }

    let pad_x = 8.0_f32.min(ctx.node_rect.w * 0.15);
    let text_rect = UiRectPx {
        x: ctx.node_rect.x + pad_x,
        y: ctx.node_rect.y,
        w: (ctx.node_rect.w - pad_x * 2.0).max(2.0),
        h: ctx.node_rect.h,
    };
    let approx_char_w = (spec.font_size * 0.56).max(4.0);

    if let Some(st) = focused_state {
        if let Some((sel_start, sel_end)) = st.selection_range() {
            if sel_end > sel_start && out_prims.len() < MAX_PRIMS_PER_CANVAS {
                let sx = text_rect.x + (sel_start as f32) * approx_char_w;
                let sw = ((sel_end - sel_start) as f32 * approx_char_w)
                    .min((text_rect.x + text_rect.w - sx).max(0.0));
                if sw > 0.5 {
                    let sel_h = (spec.font_size * 1.2).min(ctx.node_rect.h - 4.0).max(4.0);
                    let sy = ctx.node_rect.y + (ctx.node_rect.h - sel_h) * 0.5;
                    out_prims.push(GpuUiPrim {
                        rect: canvas_to_board_rect(
                            UiRectPx {
                                x: sx,
                                y: sy,
                                w: sw,
                                h: sel_h,
                            },
                            ctx.res_y,
                        ),
                        clip_rect: ctx.board_clip,
                        payload: rounded_box_payload(2.0, 0.0, 0.0),
                        panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                        color_rgba: pack_rgba_f32(spec.selection_color),
                        border_rgba: 0,
                        binding_id: 0,
                    });
                }
            }
        }
    }

    let (display_str, is_placeholder) = if let Some(st) = focused_state {
        let s = st.display_text();
        if s.is_empty() && !spec.placeholder.is_empty() {
            (spec.placeholder.clone(), true)
        } else {
            (s, false)
        }
    } else if !spec.text.is_empty() {
        if spec.is_password {
            ("*".repeat(spec.text.chars().count()), false)
        } else {
            (spec.text.clone(), false)
        }
    } else if !spec.placeholder.is_empty() {
        (spec.placeholder.clone(), true)
    } else {
        (String::new(), false)
    };

    let mut used_tier2 = false;
    if !display_str.is_empty() && out_prims.len() < MAX_PRIMS_PER_CANVAS {
        let text_color = if is_placeholder {
            [
                spec.text_color[0],
                spec.text_color[1],
                spec.text_color[2],
                spec.text_color[3] * 0.45,
            ]
        } else {
            spec.text_color
        };
        used_tier2 = pack_ui_text(
            &display_str,
            canvas_to_board_rect(text_rect, ctx.res_y),
            ctx.board_clip,
            spec.font_size,
            0,
            pack_rgba_f32(text_color),
            out_prims,
            tier2,
        );
    }

    if let Some(st) = focused_state {
        if !spec.read_only && out_prims.len() < MAX_PRIMS_PER_CANVAS {
            let caret_cols = st.caret() + st.ime_preedit().chars().count();
            let cx = (text_rect.x + (caret_cols as f32) * approx_char_w)
                .min(text_rect.x + text_rect.w - 2.0)
                .max(text_rect.x);
            let ch = (spec.font_size * 1.15).min(ctx.node_rect.h - 6.0).max(4.0);
            let cy = ctx.node_rect.y + (ctx.node_rect.h - ch) * 0.5;
            out_prims.push(GpuUiPrim {
                rect: canvas_to_board_rect(
                    UiRectPx {
                        x: cx,
                        y: cy,
                        w: 2.0,
                        h: ch,
                    },
                    ctx.res_y,
                ),
                clip_rect: ctx.board_clip,
                payload: rounded_box_payload(1.0, 0.0, 0.0),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                color_rgba: pack_rgba_f32(spec.caret_color),
                border_rgba: 0,
                binding_id: 0,
            });
        }
    }

    out_widgets.push(WidgetHitRect {
        entity_id: ctx.entity_id,
        component_id: tf_cid,
        rect: ctx.node_rect,
        clip: ctx.node_clip,
        kind: WorldUiWidgetKind::TextField {
            read_only: spec.read_only,
            is_password: spec.is_password,
        },
        polar_arc: None,
        prim_index: ctx.interactive_prim_index,
        image_cid: ctx.image_cid,
        outlined_arc_cid: None,
        scroll_parent: ctx.scroll_parent,
    });

    used_tier2
}
