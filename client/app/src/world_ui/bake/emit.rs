//! Primitive emission, text glyph packing, and O(1) hover color patching for `Canvas` baking.
//!
//! Guarantees:
//! - Writes into caller-provided `out_prims` / `out_widgets` buffers (zero per-frame allocation).
//! - Honors `Mask` `suppress_image` flag (`ShowMaskGraphic = false`) while propagating `clip_rect`.
//! - Renders `Button`, `Checkbox`, `Slider` (with local volatile preview value override),
//!   `ScrollRect`, and `InteractionBlock` using 64B `GpuUiPrim` instances (0 extra DrawCalls).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    CHECKBOX_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR,
    UI_IMAGE_DEFAULT_BORDER_COLOR, UI_IMAGE_DEFAULT_BORDER_WIDTH, UI_IMAGE_DEFAULT_COLOR,
    UI_IMAGE_DEFAULT_CORNER_RADIUS, UI_TEXT_DEFAULT_COLOR, UI_TEXT_DEFAULT_SIZE,
};
use alchemy_shared_sim::{ComponentId, PropValue, SceneStore};
use alchemy_ui_text::Tier2Atlas;

use crate::spatial_lens::prim::{
    pack_panel_kind, pack_rgba8, rounded_box_payload, GpuUiPrim, UiPrimKind,
};
use crate::spatial_lens::Tier2GpuSlot;

use super::super::layout::LaidOutNodes;
use super::super::text_field::TextFieldEditState;
use super::arc::{emit_outlined_arc_prim, polar_hit_from_sector, resolve_outlined_arc_fill_rgba};
use super::canvas::{WidgetHitRect, WorldUiHoverState, WorldUiWidgetKind, MAX_PRIMS_PER_CANVAS};
use super::phase_b::{emit_modal_backdrop, emit_text_field};
use super::text::pack_ui_text;
pub(crate) use super::widgets::{read_f32_range, read_rgba};
pub(super) use super::widgets::{canvas_to_board_rect, pack_rgba_f32};
use super::widgets::{canvas_to_board_clip, emit_node_widgets, Wave3NodeCtx, Wave3NodeWidgets};

/// Resolve the packed RGBA8 fill color for a button's plate given current hover/press state.
#[inline]
fn resolve_button_fill_rgba(
    scene: &SceneStore,
    button_cid: ComponentId,
    image_cid: Option<ComponentId>,
    hover: WorldUiHoverState,
) -> u32 {
    let color = if hover.pressed_widget == Some(button_cid) {
        read_rgba(
            scene,
            button_cid,
            edit_field_id::UI_BUTTON_PRESS_COLOR,
            UI_BUTTON_DEFAULT_PRESS_COLOR,
        )
    } else if hover.hovered_widget == Some(button_cid) {
        read_rgba(
            scene,
            button_cid,
            edit_field_id::UI_BUTTON_HOVER_COLOR,
            UI_BUTTON_DEFAULT_HOVER_COLOR,
        )
    } else if let Some(icid) = image_cid {
        read_rgba(
            scene,
            icid,
            edit_field_id::UI_IMAGE_COLOR,
            UI_IMAGE_DEFAULT_COLOR,
        )
    } else {
        UI_IMAGE_DEFAULT_COLOR
    };
    pack_rgba_f32(color)
}

/// Resolve the packed RGBA8 fill color for a checkbox's plate given current hover state.
#[inline]
fn resolve_checkbox_fill_rgba(
    scene: &SceneStore,
    checkbox_cid: ComponentId,
    image_cid: Option<ComponentId>,
    hover: WorldUiHoverState,
) -> u32 {
    let color = if hover.hovered_widget == Some(checkbox_cid)
        || hover.pressed_widget == Some(checkbox_cid)
    {
        read_rgba(
            scene,
            checkbox_cid,
            edit_field_id::CHECKBOX_HOVER_COLOR,
            CHECKBOX_DEFAULT_HOVER_COLOR,
        )
    } else if let Some(icid) = image_cid {
        read_rgba(
            scene,
            icid,
            edit_field_id::UI_IMAGE_COLOR,
            UI_IMAGE_DEFAULT_COLOR,
        )
    } else {
        UI_IMAGE_DEFAULT_COLOR
    };
    pack_rgba_f32(color)
}

/// Patch interactive widget primitive colors in place when only hover/press state changed.
///
/// Returns `true` if at least one primitive was inspected/updated.
pub(crate) fn apply_hover_patch(
    scene: &SceneStore,
    widgets: &[WidgetHitRect],
    prims: &mut [GpuUiPrim],
    prev_hover: WorldUiHoverState,
    next_hover: WorldUiHoverState,
) -> bool {
    let mut updated = false;
    for w in widgets {
        let was_active = prev_hover.references(w.component_id);
        let is_active = next_hover.references(w.component_id);
        if !was_active && !is_active {
            continue;
        }
        let Some(idx) = w.prim_index else {
            continue;
        };
        let Some(prim) = prims.get_mut(idx) else {
            continue;
        };
        match w.kind {
            WorldUiWidgetKind::Button { .. } => {
                prim.color_rgba = if let Some(arc_cid) = w.outlined_arc_cid {
                    resolve_outlined_arc_fill_rgba(scene, arc_cid, Some(w.component_id), next_hover)
                } else {
                    resolve_button_fill_rgba(scene, w.component_id, w.image_cid, next_hover)
                };
                updated = true;
            }
            WorldUiWidgetKind::Checkbox { .. } => {
                prim.color_rgba =
                    resolve_checkbox_fill_rgba(scene, w.component_id, w.image_cid, next_hover);
                updated = true;
            }
            _ => {}
        }
    }
    updated
}

/// Emit GPU primitives and interactive widget hit rects into reusable buffers for one `Canvas`.
///
/// Renders normal nodes first, then active `ModalOverlay` subtrees sorted by ascending `z_order`
/// so modals always paint on top and block pointer/ray penetration behind them (s-1119).
///
/// Returns `true` when any Tier-2 CJK glyph was emitted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_canvas_prims(
    scene: &SceneStore,
    layout: &LaidOutNodes,
    res_x: f32,
    res_y: f32,
    bg_color: [f32; 4],
    hover: WorldUiHoverState,
    slider_preview: Option<(ComponentId, f32)>,
    text_field_state: Option<&TextFieldEditState>,
    mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) -> bool {
    out_prims.clear();
    out_widgets.clear();
    let mut has_tier2_glyphs = false;
    let full_clip = [0.0, 0.0, res_x, res_y];

    // Canvas background plate.
    if bg_color[3] > 0.001 && out_prims.len() < MAX_PRIMS_PER_CANVAS {
        out_prims.push(GpuUiPrim {
            rect: [0.0, 0.0, res_x, res_y],
            clip_rect: full_clip,
            payload: rounded_box_payload(12.0, 1.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba_f32(bg_color),
            border_rgba: pack_rgba8(90, 108, 138, 180),
            binding_id: 0,
        });
    }

    let node_count = layout.len();
    let mut has_modals = false;
    for i in 0..node_count {
        if layout.modal_z_orders[i].is_some() {
            has_modals = true;
            continue;
        }
        has_tier2_glyphs |= emit_single_node(
            scene,
            layout,
            i,
            res_x,
            res_y,
            hover,
            slider_preview,
            text_field_state,
            tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
            out_prims,
            out_widgets,
        );
    }

    // Pass 2: active ModalOverlay subtrees sorted by ascending z_order (top-most wins).
    // Up to 16 distinct z_order tiers are sorted stack-locally with 0 heap allocations;
    // any additional distinct tiers beyond 16 still render in a final fallback pass so no modal is dropped.
    if has_modals {
        let mut z_levels = [0u32; 16];
        let mut z_len = 0usize;
        let mut has_overflow_z = false;
        for &mz in &layout.modal_z_orders {
            if let Some(z) = mz {
                if !z_levels[..z_len].contains(&z) {
                    if z_len < z_levels.len() {
                        z_levels[z_len] = z;
                        z_len += 1;
                    } else {
                        has_overflow_z = true;
                    }
                }
            }
        }
        z_levels[..z_len].sort_unstable();
        for &z in &z_levels[..z_len] {
            for i in 0..node_count {
                if layout.modal_z_orders[i] != Some(z) {
                    continue;
                }
                has_tier2_glyphs |= emit_single_node(
                    scene, layout, i, res_x, res_y, hover, slider_preview, text_field_state,
                    tier2.as_mut().map(|(a, s)| (&mut **a, *s)), out_prims, out_widgets,
                );
            }
        }
        if has_overflow_z {
            for i in 0..node_count {
                if let Some(z) = layout.modal_z_orders[i] {
                    if !z_levels[..z_len].contains(&z) {
                        has_tier2_glyphs |= emit_single_node(
                            scene, layout, i, res_x, res_y, hover, slider_preview,
                            text_field_state, tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                            out_prims, out_widgets,
                        );
                    }
                }
            }
        }
    }

    has_tier2_glyphs
}

#[allow(clippy::too_many_arguments)]
fn emit_single_node(
    scene: &SceneStore,
    layout: &LaidOutNodes,
    i: usize,
    res_x: f32,
    res_y: f32,
    hover: WorldUiHoverState,
    slider_preview: Option<(ComponentId, f32)>,
    text_field_state: Option<&TextFieldEditState>,
    mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) -> bool {
    let mut has_tier2_glyphs = false;
    let entity_id = layout.entity_ids[i];
    let node_rect = layout.rects[i];
    let node_clip = layout.clips[i];
    let image_cid = layout.image_cids[i];
    let outlined_arc_cid = layout.outlined_arc_cids[i];
    let arc_sector = layout.arc_sectors[i];
    let text_cid = layout.text_cids[i];
    let button_cid = layout.button_cids[i];
    let checkbox_cid = layout.checkbox_cids[i];
    let slider_cid = layout.slider_cids[i];
    let scroll_rect_cid = layout.scroll_rect_cids[i];
    let interaction_block_cid = layout.interaction_block_cids[i];
    let text_field_cid = layout.text_field_cids[i];
    let modal_overlay_cid = layout.modal_overlay_cids[i];
    let scroll_parent = layout.enclosing_scroll_cids[i];
    let suppress_image = layout.suppress_image[i];

    // Emit full-canvas dim backdrop & ray-blocking hit region before modal root's own content.
    if let Some(mcid) = modal_overlay_cid {
        emit_modal_backdrop(scene, entity_id, mcid, res_x, res_y, out_prims, out_widgets);
    }

    let board_rect = canvas_to_board_rect(node_rect, res_y);
    let board_clip = canvas_to_board_clip(node_clip, res_y);

    let mut interactive_prim_index: Option<usize> = None;

    // Emit OutlinedArc, Image (unless suppressed by `Mask.ShowMaskGraphic == false`), or fallback plate.
    if out_prims.len() < MAX_PRIMS_PER_CANVAS {
        if let Some(arc_cid) = outlined_arc_cid {
            if !suppress_image {
                if let Some(sector) = arc_sector {
                    let prim_idx = emit_outlined_arc_prim(
                        scene, arc_cid, button_cid, sector, board_clip, res_y, hover, out_prims,
                    );
                    if button_cid.is_some() {
                        interactive_prim_index = prim_idx;
                    }
                }
            }
        } else if let Some(icid) = image_cid {
            if !suppress_image {
                let fill_rgba = if let Some(bcid) = button_cid {
                    resolve_button_fill_rgba(scene, bcid, Some(icid), hover)
                } else if let Some(ccid) = checkbox_cid {
                    resolve_checkbox_fill_rgba(scene, ccid, Some(icid), hover)
                } else {
                    pack_rgba_f32(read_rgba(
                        scene,
                        icid,
                        edit_field_id::UI_IMAGE_COLOR,
                        UI_IMAGE_DEFAULT_COLOR,
                    ))
                };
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
                let prim_idx = out_prims.len();
                out_prims.push(GpuUiPrim {
                    rect: board_rect,
                    clip_rect: board_clip,
                    payload: rounded_box_payload(radius, border_w, 0.0),
                    panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                    color_rgba: fill_rgba,
                    border_rgba: pack_rgba_f32(border),
                    binding_id: 0,
                });
                if button_cid.is_some() || checkbox_cid.is_some() || text_field_cid.is_some() {
                    interactive_prim_index = Some(prim_idx);
                }
            }
        } else if let Some(bcid) = button_cid {
            let fill_rgba = resolve_button_fill_rgba(scene, bcid, None, hover);
            let prim_idx = out_prims.len();
            out_prims.push(GpuUiPrim {
                rect: board_rect,
                clip_rect: board_clip,
                payload: rounded_box_payload(8.0, 1.0, 0.0),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                color_rgba: fill_rgba,
                border_rgba: pack_rgba_f32(UI_IMAGE_DEFAULT_BORDER_COLOR),
                binding_id: 0,
            });
            interactive_prim_index = Some(prim_idx);
        } else if let Some(ccid) = checkbox_cid {
            let fill_rgba = resolve_checkbox_fill_rgba(scene, ccid, None, hover);
            let prim_idx = out_prims.len();
            out_prims.push(GpuUiPrim {
                rect: board_rect,
                clip_rect: board_clip,
                payload: rounded_box_payload(6.0, 1.5, 0.0),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                color_rgba: fill_rgba,
                border_rgba: pack_rgba_f32(UI_IMAGE_DEFAULT_BORDER_COLOR),
                binding_id: 0,
            });
            interactive_prim_index = Some(prim_idx);
        } else if slider_cid.is_some() {
            out_prims.push(GpuUiPrim {
                rect: board_rect,
                clip_rect: board_clip,
                payload: rounded_box_payload(6.0, 1.0, 0.0),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                color_rgba: pack_rgba8(32, 40, 56, 220),
                border_rgba: pack_rgba_f32(UI_IMAGE_DEFAULT_BORDER_COLOR),
                binding_id: 0,
            });
        } else if text_field_cid.is_some() {
            let prim_idx = out_prims.len();
            out_prims.push(GpuUiPrim {
                rect: board_rect,
                clip_rect: board_clip,
                payload: rounded_box_payload(6.0, 1.0, 0.0),
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                color_rgba: pack_rgba8(18, 22, 34, 240),
                border_rgba: pack_rgba8(90, 110, 145, 220),
                binding_id: 0,
            });
            interactive_prim_index = Some(prim_idx);
        }
    }

    // Fail-closed: if `OutlinedArc` is attached with invalid geometry (`arc_sector.is_none()`),
    // suppress `Button` hit registration rather than falling back to a rectangular hit.
    let effective_button_cid = if outlined_arc_cid.is_some() && arc_sector.is_none() {
        None
    } else {
        button_cid
    };
    let polar_arc = arc_sector.map(polar_hit_from_sector);

    let node_ctx = Wave3NodeCtx {
        entity_id,
        node_rect: arc_sector.map(|s| s.label_rect).unwrap_or(node_rect),
        node_clip,
        board_clip,
        res_y,
        image_cid,
        outlined_arc_cid,
        polar_arc,
        interactive_prim_index,
        scroll_parent,
    };

    emit_node_widgets(
        scene,
        &node_ctx,
        Wave3NodeWidgets {
            scroll_rect_cid,
            scroll_content_size: layout.scroll_content_sizes[i],
            button_cid: effective_button_cid,
            checkbox_cid,
            slider_cid,
            interaction_block_cid,
        },
        slider_preview,
        out_prims,
        out_widgets,
    );

    if let Some(tf_cid) = text_field_cid {
        has_tier2_glyphs |= emit_text_field(
            scene,
            &node_ctx,
            tf_cid,
            text_field_state,
            tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
            out_prims,
            out_widgets,
        );
    }

    // Text label (for `OutlinedArc`, center on the resolved sector `label_rect`).
    let text_board_rect = arc_sector
        .map(|s| canvas_to_board_rect(s.label_rect, res_y))
        .unwrap_or(board_rect);
    if let Some(tcid) = text_cid {
        let text = match scene.component_property(tcid, edit_field_id::UI_TEXT_CONTENT) {
            Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("Label"),
            _ => "Label",
        };
        if !text.is_empty() && out_prims.len() < MAX_PRIMS_PER_CANVAS {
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
                text_board_rect,
                board_clip,
                size_px,
                align,
                pack_rgba_f32(color),
                out_prims,
                tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
            );
            has_tier2_glyphs |= used_tier2;
        }
    }

    has_tier2_glyphs
}
