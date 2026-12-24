//! Wave 3 interactive widget primitive emission and hit-rect registration (`ScrollRect`,
//! `Checkbox`, `Slider` with volatile preview, and `InteractionBlock` · s-868).
//!
//! All widgets emit standard 64B `GpuUiPrim` entries into the canvas primitive buffer with zero
//! extra draw calls.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    CHECKBOX_DEFAULT_CHECK_COLOR, CHECKBOX_DEFAULT_HOVER_COLOR, SLIDER_DEFAULT_FILL_COLOR,
    SLIDER_DEFAULT_HANDLE_COLOR, UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR,
    UI_IMAGE_DEFAULT_COLOR,
};
use alchemy_shared_sim::{ComponentId, EntityId, PropValue, SceneStore};

use crate::spatial_lens::prim::{
    pack_panel_kind, pack_rgba8, rounded_box_payload, GpuUiPrim, UiPrimKind,
};

use super::super::layout::{
    read_interaction_block_spec_by_cid, read_scroll_rect_spec_by_cid, read_slider_spec_by_cid,
    SliderDirection, UiRectPx,
};
use super::canvas::{
    PolarArcHit, WidgetHitRect, WorldUiHoverState, WorldUiWidgetKind, MAX_PRIMS_PER_CANVAS,
};

/// Resolve the packed RGBA8 fill color for a button's plate given current hover/press state.
#[inline]
pub(super) fn resolve_button_fill_rgba(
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
pub(super) fn resolve_checkbox_fill_rgba(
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

/// Per-node context for emitting Wave 3/4 interactive widgets.
pub(super) struct Wave3NodeCtx {
    pub(super) entity_id: EntityId,
    pub(super) node_rect: UiRectPx,
    pub(super) node_clip: UiRectPx,
    pub(super) board_clip: [f32; 4],
    pub(super) res_y: f32,
    pub(super) image_cid: Option<ComponentId>,
    pub(super) outlined_arc_cid: Option<ComponentId>,
    pub(super) polar_arc: Option<PolarArcHit>,
    pub(super) interactive_prim_index: Option<usize>,
    pub(super) scroll_parent: Option<ComponentId>,
}

/// Optional Wave 3 component handles attached to a single laid-out UI node.
pub(super) struct Wave3NodeWidgets {
    pub(super) scroll_rect_cid: Option<ComponentId>,
    pub(super) scroll_content_size: [f32; 2],
    pub(super) button_cid: Option<ComponentId>,
    pub(super) checkbox_cid: Option<ComponentId>,
    pub(super) slider_cid: Option<ComponentId>,
    pub(super) interaction_block_cid: Option<ComponentId>,
}

/// Emit primitives and register hit rects for `ScrollRect`, `Button`, `Checkbox`, `Slider`,
/// and `InteractionBlock` attached to a single UI node.
pub(super) fn emit_node_widgets(
    scene: &SceneStore,
    ctx: &Wave3NodeCtx,
    widgets: Wave3NodeWidgets,
    slider_preview: Option<(ComponentId, f32)>,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) {
    // ScrollRect registers before children so descendant widgets win on top.
    if let Some(scid) = widgets.scroll_rect_cid {
        let spec = read_scroll_rect_spec_by_cid(scene, scid);
        let content_w = if spec.content_w > 0.0 {
            spec.content_w
        } else {
            widgets.scroll_content_size[0]
        };
        let content_h = if spec.content_h > 0.0 {
            spec.content_h
        } else {
            widgets.scroll_content_size[1]
        };
        out_widgets.push(WidgetHitRect {
            entity_id: ctx.entity_id,
            component_id: scid,
            rect: ctx.node_rect,
            clip: ctx.node_clip,
            kind: WorldUiWidgetKind::ScrollRect {
                horizontal: spec.horizontal,
                vertical: spec.vertical,
                content_w,
                content_h,
                sensitivity: spec.sensitivity,
            },
            prim_index: None,
            polar_arc: None,
            image_cid: ctx.image_cid,
            outlined_arc_cid: None,
            scroll_parent: Some(scid),
        });
    }

    // Button hit registration.
    if let Some(bcid) = widgets.button_cid {
        let pulse = match scene.component_property(bcid, edit_field_id::UI_BUTTON_PULSE) {
            Some(PropValue::U32(p)) => *p,
            _ => 0,
        };
        out_widgets.push(WidgetHitRect {
            entity_id: ctx.entity_id,
            component_id: bcid,
            rect: ctx.node_rect,
            clip: ctx.node_clip,
            kind: WorldUiWidgetKind::Button {
                current_pulse: pulse,
            },
            polar_arc: ctx.polar_arc,
            prim_index: ctx.interactive_prim_index,
            image_cid: ctx.image_cid,
            outlined_arc_cid: ctx.outlined_arc_cid,
            scroll_parent: ctx.scroll_parent,
        });
    }

    // Checkbox indicator + hit registration.
    if let Some(ccid) = widgets.checkbox_cid {
        emit_checkbox(scene, ctx, ccid, out_prims, out_widgets);
    }

    // Slider fill + handle primitives (using local volatile preview override when active).
    if let Some(scid) = widgets.slider_cid {
        emit_slider(scene, ctx, scid, slider_preview, out_prims, out_widgets);
    }

    // InteractionBlock ray sink registration.
    if let Some(ibcid) = widgets.interaction_block_cid {
        let spec = read_interaction_block_spec_by_cid(scene, ibcid);
        if spec.blocks_rays {
            out_widgets.push(WidgetHitRect {
                entity_id: ctx.entity_id,
                component_id: ibcid,
                rect: ctx.node_rect,
                clip: ctx.node_clip,
                kind: WorldUiWidgetKind::InteractionBlock {
                    cursor_kind: spec.cursor_kind,
                },
                polar_arc: None,
                prim_index: None,
                image_cid: ctx.image_cid,
                outlined_arc_cid: None,
                scroll_parent: ctx.scroll_parent,
            });
        }
    }
}

fn emit_checkbox(
    scene: &SceneStore,
    ctx: &Wave3NodeCtx,
    ccid: ComponentId,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) {
    let checked = matches!(
        scene.component_property(ccid, edit_field_id::CHECKBOX_CHECKED),
        Some(PropValue::Bool(true))
    );
    if checked && out_prims.len() < MAX_PRIMS_PER_CANVAS {
        let inset = (ctx.node_rect.w.min(ctx.node_rect.h) * 0.22).clamp(2.0, 12.0);
        let inner = UiRectPx {
            x: ctx.node_rect.x + inset,
            y: ctx.node_rect.y + inset,
            w: (ctx.node_rect.w - inset * 2.0).max(2.0),
            h: (ctx.node_rect.h - inset * 2.0).max(2.0),
        };
        let check_color = read_rgba(
            scene,
            ccid,
            edit_field_id::CHECKBOX_CHECK_COLOR,
            CHECKBOX_DEFAULT_CHECK_COLOR,
        );
        out_prims.push(GpuUiPrim {
            rect: canvas_to_board_rect(inner, ctx.res_y),
            clip_rect: ctx.board_clip,
            payload: rounded_box_payload(3.0, 0.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba_f32(check_color),
            border_rgba: 0,
            binding_id: 0,
        });
    }
    out_widgets.push(WidgetHitRect {
        entity_id: ctx.entity_id,
        component_id: ccid,
        rect: ctx.node_rect,
        clip: ctx.node_clip,
        kind: WorldUiWidgetKind::Checkbox { checked },
        polar_arc: None,
        prim_index: ctx.interactive_prim_index,
        image_cid: ctx.image_cid,
        outlined_arc_cid: None,
        scroll_parent: ctx.scroll_parent,
    });
}

fn emit_slider(
    scene: &SceneStore,
    ctx: &Wave3NodeCtx,
    scid: ComponentId,
    slider_preview: Option<(ComponentId, f32)>,
    out_prims: &mut Vec<GpuUiPrim>,
    out_widgets: &mut Vec<WidgetHitRect>,
) {
    let spec = read_slider_spec_by_cid(scene, scid);
    let effective_value = match slider_preview {
        Some((pcid, pval)) if pcid == scid && pval.is_finite() => pval.clamp(spec.min, spec.max),
        _ => spec.value,
    };
    let span = spec.max - spec.min;
    let norm = if span > 1e-6 {
        ((effective_value - spec.min) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fill_color = read_rgba(
        scene,
        scid,
        edit_field_id::SLIDER_FILL_COLOR,
        SLIDER_DEFAULT_FILL_COLOR,
    );
    let handle_color = read_rgba(
        scene,
        scid,
        edit_field_id::SLIDER_HANDLE_COLOR,
        SLIDER_DEFAULT_HANDLE_COLOR,
    );
    let (fill_rect, handle_rect) = match spec.direction {
        SliderDirection::Horizontal => {
            let fill_w = (ctx.node_rect.w * norm).max(0.0);
            let knob_w = (ctx.node_rect.h * 0.65)
                .clamp(6.0, 24.0)
                .min(ctx.node_rect.w);
            let knob_x = ctx.node_rect.x + (ctx.node_rect.w - knob_w) * norm;
            (
                UiRectPx {
                    x: ctx.node_rect.x,
                    y: ctx.node_rect.y,
                    w: fill_w,
                    h: ctx.node_rect.h,
                },
                UiRectPx {
                    x: knob_x,
                    y: ctx.node_rect.y,
                    w: knob_w,
                    h: ctx.node_rect.h,
                },
            )
        }
        SliderDirection::Vertical => {
            let fill_h = (ctx.node_rect.h * norm).max(0.0);
            let knob_h = (ctx.node_rect.w * 0.65)
                .clamp(6.0, 24.0)
                .min(ctx.node_rect.h);
            let fill_y = ctx.node_rect.y + (ctx.node_rect.h - fill_h);
            let knob_y = ctx.node_rect.y + (ctx.node_rect.h - knob_h) * (1.0 - norm);
            (
                UiRectPx {
                    x: ctx.node_rect.x,
                    y: fill_y,
                    w: ctx.node_rect.w,
                    h: fill_h,
                },
                UiRectPx {
                    x: ctx.node_rect.x,
                    y: knob_y,
                    w: ctx.node_rect.w,
                    h: knob_h,
                },
            )
        }
    };
    if fill_rect.w > 0.5 && fill_rect.h > 0.5 && out_prims.len() < MAX_PRIMS_PER_CANVAS {
        out_prims.push(GpuUiPrim {
            rect: canvas_to_board_rect(fill_rect, ctx.res_y),
            clip_rect: ctx.board_clip,
            payload: rounded_box_payload(5.0, 0.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba_f32(fill_color),
            border_rgba: 0,
            binding_id: 0,
        });
    }
    if out_prims.len() < MAX_PRIMS_PER_CANVAS {
        out_prims.push(GpuUiPrim {
            rect: canvas_to_board_rect(handle_rect, ctx.res_y),
            clip_rect: ctx.board_clip,
            payload: rounded_box_payload(5.0, 1.0, 0.0),
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            color_rgba: pack_rgba_f32(handle_color),
            border_rgba: pack_rgba8(24, 32, 48, 220),
            binding_id: 0,
        });
    }
    out_widgets.push(WidgetHitRect {
        entity_id: ctx.entity_id,
        component_id: scid,
        rect: ctx.node_rect,
        clip: ctx.node_clip,
        kind: WorldUiWidgetKind::Slider {
            value: effective_value,
            min: spec.min,
            max: spec.max,
            whole_numbers: spec.whole_numbers,
            direction: spec.direction,
        },
        polar_arc: None,
        prim_index: None,
        image_cid: ctx.image_cid,
        outlined_arc_cid: None,
        scroll_parent: ctx.scroll_parent,
    });
}

/// Convert canvas-space rect (top-left origin, Y-down) to board-space rect (bottom-left, Y-up).
#[inline]
pub(super) fn canvas_to_board_rect(r: UiRectPx, canvas_h: f32) -> [f32; 4] {
    [r.x, canvas_h - (r.y + r.h), r.w, r.h]
}

/// Convert canvas-space clip rect to board-space `[min_x, min_y, max_x, max_y]`.
#[inline]
pub(super) fn canvas_to_board_clip(c: UiRectPx, canvas_h: f32) -> [f32; 4] {
    [c.x, canvas_h - (c.y + c.h), c.x + c.w, canvas_h - c.y]
}

/// Pack `[r, g, b, a]` in `0.0..=1.0` into premultiplied-ready RGBA8 `u32`.
#[inline]
pub(super) fn pack_rgba_f32(c: [f32; 4]) -> u32 {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    pack_rgba8(to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(c[3]))
}

pub(crate) fn read_f32_range(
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

pub(crate) fn read_rgba(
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
