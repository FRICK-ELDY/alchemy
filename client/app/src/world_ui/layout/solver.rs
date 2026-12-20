//! SoA DFS layout traversal supporting `RectTransform`, 2-pass `VerticalLayout` /
//! `HorizontalLayout` + `LayoutElement`, and `Mask` clip propagation.
//!
//! Guarantees:
//! - Zero inter-frame heap allocations when reusing [`LayoutScratch`] and [`LaidOutNodes`].
//! - Deterministic DFS traversal with cycle protection and ceilings (`MAX_NODES_PER_CANVAS`,
//!   `MAX_UI_TREE_DEPTH`).
//! - `Mask` intersects `clip_rect` for all descendants (0 extra DrawCalls) and suppresses the
//!   mask node's own `Image` when `ShowMaskGraphic = false`.

use alchemy_shared_sim::{ComponentKind, EntityId, SceneStore};

use super::soa::{
    LaidOutNodes, LayoutDirection, LayoutScratch, UiRectPx, MAX_NODES_PER_CANVAS, MAX_UI_TREE_DEPTH,
};
use super::spec::{
    first_enabled_component, is_node_active, read_layout_element_spec, read_layout_spec,
    read_mask_spec, read_rect_spec, LayoutContainerSpec,
};
use super::stack::{
    distribute_main_axis, measure_child, resolve_anchored_rect, resolve_stack_child_rect,
};

/// Intersect two rectangles for `Mask` / canvas clipping.
#[inline]
fn intersect_rect(a: UiRectPx, b: UiRectPx) -> UiRectPx {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    UiRectPx {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

/// Compute laid-out 2D rectangles for all active UI nodes under `canvas_entity` into SoA `out`.
///
/// Nested descendant `Canvas` subtrees are skipped so they bake as independent canvases.
pub fn compute_canvas_layout(
    store: &SceneStore,
    canvas_entity: EntityId,
    res_x: f32,
    res_y: f32,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
) {
    out.clear();
    scratch.clear_for_canvas();
    if !is_node_active(store, canvas_entity) || !res_x.is_finite() || !res_y.is_finite() {
        return;
    }
    let root_rect = UiRectPx {
        x: 0.0,
        y: 0.0,
        w: res_x.max(1.0),
        h: res_y.max(1.0),
    };
    if !scratch.mark_visited(canvas_entity) {
        return;
    }
    visit_node(
        store,
        canvas_entity,
        root_rect,
        root_rect,
        0,
        true,
        scratch,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn visit_node(
    store: &SceneStore,
    entity_id: EntityId,
    rect: UiRectPx,
    clip: UiRectPx,
    depth: usize,
    is_canvas_root: bool,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
) {
    if out.len() >= MAX_NODES_PER_CANVAS {
        return;
    }

    let image_cid = first_enabled_component(store, entity_id, ComponentKind::Image);
    let text_cid = first_enabled_component(store, entity_id, ComponentKind::Text);
    let button_cid = first_enabled_component(store, entity_id, ComponentKind::Button);
    let mask_spec = read_mask_spec(store, entity_id);
    let suppress_image = mask_spec.is_some_and(|m| !m.show_mask_graphic);

    if !is_canvas_root || image_cid.is_some() || text_cid.is_some() || button_cid.is_some() {
        out.push(
            entity_id,
            rect,
            clip,
            image_cid,
            text_cid,
            button_cid,
            suppress_image,
        );
    }

    if depth >= MAX_UI_TREE_DEPTH || out.len() >= MAX_NODES_PER_CANVAS {
        return;
    }

    let child_base = scratch.child_pool.len();
    for &cid in store.children_of(Some(entity_id)) {
        if !scratch.is_visited(cid)
            && is_node_active(store, cid)
            && first_enabled_component(store, cid, ComponentKind::Canvas).is_none()
        {
            scratch.child_pool.push(cid);
        }
    }
    let child_end = scratch.child_pool.len();
    if child_base == child_end {
        return;
    }

    let child_clip = if mask_spec.is_some() {
        intersect_rect(clip, rect)
    } else {
        clip
    };

    if let Some(layout) = read_layout_spec(store, entity_id) {
        layout_stack_children(
            store, rect, child_clip, depth, layout, child_base, child_end, scratch, out,
        );
    } else {
        for idx in child_base..child_end {
            if out.len() >= MAX_NODES_PER_CANVAS {
                break;
            }
            let child_id = scratch.child_pool[idx];
            if !scratch.mark_visited(child_id) {
                continue;
            }
            let child_rect = resolve_anchored_rect(rect, read_rect_spec(store, child_id));
            visit_node(
                store,
                child_id,
                child_rect,
                child_clip,
                depth + 1,
                false,
                scratch,
                out,
            );
        }
    }

    scratch.child_pool.truncate(child_base);
}

#[allow(clippy::too_many_arguments)]
fn layout_stack_children(
    store: &SceneStore,
    parent_rect: UiRectPx,
    child_clip: UiRectPx,
    depth: usize,
    layout: LayoutContainerSpec,
    child_base: usize,
    child_end: usize,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
) {
    let pad_top = layout.padding[0];
    let pad_right = layout.padding[1];
    let pad_bottom = layout.padding[2];
    let pad_left = layout.padding[3];
    let inner = UiRectPx {
        x: parent_rect.x + pad_left,
        y: parent_rect.y + pad_top,
        w: (parent_rect.w - pad_left - pad_right).max(0.0),
        h: (parent_rect.h - pad_top - pad_bottom).max(0.0),
    };

    let measure_base = scratch.measure_pool.len();
    let ignored_base = scratch.ignored_pool.len();
    for idx in child_base..child_end {
        let child_id = scratch.child_pool[idx];
        let elem = read_layout_element_spec(store, child_id);
        if elem.is_some_and(|e| e.ignore_layout) {
            scratch.ignored_pool.push(child_id);
            continue;
        }
        scratch
            .measure_pool
            .push(measure_child(child_id, elem, layout.direction));
    }
    let measure_end = scratch.measure_pool.len();
    let ignored_end = scratch.ignored_pool.len();

    let count = measure_end - measure_base;
    let size_base = scratch.size_pool.len();
    if count > 0 {
        let inner_main = match layout.direction {
            LayoutDirection::Vertical => inner.h,
            LayoutDirection::Horizontal => inner.w,
        };
        let total_gap = layout.spacing * (count.saturating_sub(1) as f32);
        let avail = (inner_main - total_gap).max(0.0);
        distribute_main_axis(
            &scratch.measure_pool[measure_base..measure_end],
            avail,
            &mut scratch.size_pool,
        );

        let mut cursor = match layout.direction {
            LayoutDirection::Vertical => inner.y,
            LayoutDirection::Horizontal => inner.x,
        };
        for i in 0..count {
            if out.len() >= MAX_NODES_PER_CANVAS {
                break;
            }
            let m = scratch.measure_pool[measure_base + i];
            let main_size = scratch.size_pool[size_base + i];
            if !scratch.mark_visited(m.entity_id) {
                cursor += main_size + layout.spacing;
                continue;
            }
            let cell = match layout.direction {
                LayoutDirection::Vertical => UiRectPx {
                    x: inner.x,
                    y: cursor,
                    w: inner.w,
                    h: main_size,
                },
                LayoutDirection::Horizontal => UiRectPx {
                    x: cursor,
                    y: inner.y,
                    w: main_size,
                    h: inner.h,
                },
            };
            cursor += main_size + layout.spacing;
            let child_rect =
                resolve_stack_child_rect(cell, read_rect_spec(store, m.entity_id), m, layout);
            visit_node(
                store,
                m.entity_id,
                child_rect,
                child_clip,
                depth + 1,
                false,
                scratch,
                out,
            );
        }
    }

    for idx in ignored_base..ignored_end {
        if out.len() >= MAX_NODES_PER_CANVAS {
            break;
        }
        let child_id = scratch.ignored_pool[idx];
        if !scratch.mark_visited(child_id) {
            continue;
        }
        let child_rect = resolve_anchored_rect(parent_rect, read_rect_spec(store, child_id));
        visit_node(
            store,
            child_id,
            child_rect,
            child_clip,
            depth + 1,
            false,
            scratch,
            out,
        );
    }

    scratch.size_pool.truncate(size_base);
    scratch.measure_pool.truncate(measure_base);
    scratch.ignored_pool.truncate(ignored_base);
}
