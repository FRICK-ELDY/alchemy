//! Deterministic 2D `GridLayout` solver and `ContentSizeFitter` measurement helpers (s-1119).
//!
//! Guarantees:
//! - Deterministic row-major placement of participating children in ascending `EntityId` order.
//! - Overflow-resilient arithmetic: non-finite, negative, or oversized cell/spacing inputs are
//!   clamped to safe bounds (`MAX_FITTED_EXTENT_PX`), never producing `NaN`, `Inf`, or negative sizes.
//! - `IgnoreLayout` children bypass the grid and use standard `RectTransform` anchor resolution.
//!
//! Non-guarantees:
//! - Variable-span CSS Grid tracks or multi-pass masonry packing.

use std::collections::BTreeMap;

use alchemy_shared_sim::{ComponentId, EntityId, SceneStore};

use alchemy_shared_sim::scene_store::ContentFitMode;

use super::phase_b_spec::{
    read_grid_layout_spec, ContentSizeFitterSpec, GridLayoutSpec,
};
use super::soa::{LaidOutNodes, LayoutAlign, LayoutScratch, UiRectPx, MAX_NODES_PER_CANVAS};
use super::spec::{read_layout_element_spec, read_layout_spec, read_rect_spec};
use super::stack::resolve_anchored_rect;

/// Upper bound on fitted width/height produced by `ContentSizeFitter` (overflow ceiling).
pub(super) const MAX_FITTED_EXTENT_PX: f32 = 4096.0;

/// Compute the deterministic column count for a `GridLayout` container.
///
/// When `spec.columns > 0`, returns that fixed count (clamped to `1..=64`).
/// Otherwise, derives how many `cell_w` cells + `spacing_x` gaps fit inside `inner_w`,
/// always returning at least `1`.
#[inline]
pub(crate) fn resolve_grid_columns(spec: GridLayoutSpec, inner_w: f32) -> usize {
    if spec.columns > 0 {
        return (spec.columns as usize).clamp(1, 64);
    }
    if !inner_w.is_finite() || inner_w <= 0.0 {
        return 1;
    }
    let cell_w = spec.cell_w.max(1.0);
    let step = (cell_w + spec.spacing_x.max(0.0)).max(1.0);
    let cols = ((inner_w + spec.spacing_x.max(0.0)) / step).floor();
    if !cols.is_finite() || cols < 1.0 {
        1
    } else {
        (cols as usize).clamp(1, 64)
    }
}

/// Measure intrinsic `(min_w, min_h, pref_w, pref_h)` of a `GridLayout` for `child_count` items.
#[inline]
pub(super) fn measure_grid_content(
    spec: GridLayoutSpec,
    inner_w: f32,
    child_count: usize,
) -> (f32, f32, f32, f32) {
    let pad_h = (spec.padding[1] + spec.padding[3]).clamp(0.0, MAX_FITTED_EXTENT_PX);
    let pad_v = (spec.padding[0] + spec.padding[2]).clamp(0.0, MAX_FITTED_EXTENT_PX);
    if child_count == 0 {
        return (pad_h, pad_v, pad_h, pad_v);
    }
    let cols = resolve_grid_columns(spec, inner_w).min(child_count);
    let rows = child_count.div_ceil(cols);
    let cols_f = cols as f32;
    let rows_f = rows as f32;
    let grid_w = (cols_f * spec.cell_w + (cols_f - 1.0).max(0.0) * spec.spacing_x + pad_h)
        .clamp(0.0, MAX_FITTED_EXTENT_PX);
    let grid_h = (rows_f * spec.cell_h + (rows_f - 1.0).max(0.0) * spec.spacing_y + pad_v)
        .clamp(0.0, MAX_FITTED_EXTENT_PX);
    let min_w = (spec.cell_w + pad_h).clamp(0.0, MAX_FITTED_EXTENT_PX);
    let min_h = (spec.cell_h + pad_v).clamp(0.0, MAX_FITTED_EXTENT_PX);
    (min_w, min_h, grid_w, grid_h)
}

/// Apply a [`ContentSizeFitterSpec`] to `rect` given measured `(min_w, min_h, pref_w, pref_h)`.
#[inline]
pub(super) fn apply_content_size_fitter(
    mut rect: UiRectPx,
    fitter: ContentSizeFitterSpec,
    min_w: f32,
    min_h: f32,
    pref_w: f32,
    pref_h: f32,
) -> UiRectPx {
    match fitter.horizontal {
        ContentFitMode::Unconstrained => {}
        ContentFitMode::MinSize => {
            if min_w.is_finite() {
                rect.w = min_w.clamp(0.0, MAX_FITTED_EXTENT_PX);
            }
        }
        ContentFitMode::PreferredSize => {
            if pref_w.is_finite() {
                rect.w = pref_w.clamp(0.0, MAX_FITTED_EXTENT_PX);
            }
        }
    }
    match fitter.vertical {
        ContentFitMode::Unconstrained => {}
        ContentFitMode::MinSize => {
            if min_h.is_finite() {
                rect.h = min_h.clamp(0.0, MAX_FITTED_EXTENT_PX);
            }
        }
        ContentFitMode::PreferredSize => {
            if pref_h.is_finite() {
                rect.h = pref_h.clamp(0.0, MAX_FITTED_EXTENT_PX);
            }
        }
    }
    rect
}

/// Compute `(min_w, min_h, pref_w, pref_h)` for a `ContentSizeFitter` node before laying out children.
/// Returns `Some((min_w, min_h, pref_w, pref_h))` for `GridLayout`, `VerticalLayout`/`HorizontalLayout`,
/// or leaf nodes with `LayoutElement`; returns `None` when bounding-box fallback after children is needed.
pub(super) fn measure_fitter_before_children(
    store: &SceneStore,
    entity_id: EntityId,
    rect: UiRectPx,
    children: &[EntityId],
) -> Option<(f32, f32, f32, f32)> {
    if let Some(grid) = read_grid_layout_spec(store, entity_id) {
        let count = children
            .iter()
            .filter(|&&cid| !read_layout_element_spec(store, cid).is_some_and(|e| e.ignore_layout))
            .count();
        let inner_w = (rect.w - grid.padding[1] - grid.padding[3]).max(0.0);
        return Some(measure_grid_content(grid, inner_w, count));
    }
    if let Some(layout) = read_layout_spec(store, entity_id) {
        let pad_h = (layout.padding[1] + layout.padding[3]).clamp(0.0, MAX_FITTED_EXTENT_PX);
        let pad_v = (layout.padding[0] + layout.padding[2]).clamp(0.0, MAX_FITTED_EXTENT_PX);
        let mut count = 0usize;
        let mut min_main = 0.0_f32;
        let mut pref_main = 0.0_f32;
        let mut min_cross = 0.0_f32;
        let mut pref_cross = 0.0_f32;
        for &cid in children {
            let elem = read_layout_element_spec(store, cid);
            if elem.is_some_and(|e| e.ignore_layout) {
                continue;
            }
            count += 1;
            let (mw, mh, pw, ph) = if let Some(e) = elem {
                (
                    e.min_w.max(0.0),
                    e.min_h.max(0.0),
                    if e.pref_w >= 0.0 {
                        e.pref_w
                    } else {
                        e.min_w.max(0.0)
                    },
                    if e.pref_h >= 0.0 {
                        e.pref_h
                    } else {
                        e.min_h.max(0.0)
                    },
                )
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            match layout.direction {
                super::soa::LayoutDirection::Vertical => {
                    min_main += mh;
                    pref_main += ph;
                    min_cross = min_cross.max(mw);
                    pref_cross = pref_cross.max(pw);
                }
                super::soa::LayoutDirection::Horizontal => {
                    min_main += mw;
                    pref_main += pw;
                    min_cross = min_cross.max(mh);
                    pref_cross = pref_cross.max(ph);
                }
            }
        }
        let gap = layout.spacing * (count.saturating_sub(1) as f32);
        return match layout.direction {
            super::soa::LayoutDirection::Vertical => Some((
                (min_cross + pad_h).clamp(0.0, MAX_FITTED_EXTENT_PX),
                (min_main + gap + pad_v).clamp(0.0, MAX_FITTED_EXTENT_PX),
                (pref_cross + pad_h).clamp(0.0, MAX_FITTED_EXTENT_PX),
                (pref_main + gap + pad_v).clamp(0.0, MAX_FITTED_EXTENT_PX),
            )),
            super::soa::LayoutDirection::Horizontal => Some((
                (min_main + gap + pad_h).clamp(0.0, MAX_FITTED_EXTENT_PX),
                (min_cross + pad_v).clamp(0.0, MAX_FITTED_EXTENT_PX),
                (pref_main + gap + pad_h).clamp(0.0, MAX_FITTED_EXTENT_PX),
                (pref_cross + pad_v).clamp(0.0, MAX_FITTED_EXTENT_PX),
            )),
        };
    }
    if children.is_empty() {
        if let Some(e) = read_layout_element_spec(store, entity_id) {
            let min_w = e.min_w.max(0.0);
            let min_h = e.min_h.max(0.0);
            let pref_w = if e.pref_w >= 0.0 { e.pref_w } else { min_w };
            let pref_h = if e.pref_h >= 0.0 { e.pref_h } else { min_h };
            return Some((min_w, min_h, pref_w, pref_h));
        }
    }
    None
}

/// Lay out direct children of a `GridLayout` container in deterministic row-major order.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_grid_children<F>(
    store: &SceneStore,
    parent_rect: UiRectPx,
    child_clip: UiRectPx,
    depth: usize,
    enclosing_scroll_cid: Option<ComponentId>,
    modal_z_order: Option<u32>,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
    spec: GridLayoutSpec,
    child_base: usize,
    child_end: usize,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
    mut visit_child: F,
) where
    F: FnMut(
        &SceneStore,
        EntityId,
        UiRectPx,
        UiRectPx,
        usize,
        Option<ComponentId>,
        Option<u32>,
        &BTreeMap<ComponentId, [f32; 2]>,
        &mut LayoutScratch,
        &mut LaidOutNodes,
    ),
{
    let pad_top = spec.padding[0];
    let pad_right = spec.padding[1];
    let pad_bottom = spec.padding[2];
    let pad_left = spec.padding[3];
    let inner = UiRectPx {
        x: parent_rect.x + pad_left,
        y: parent_rect.y + pad_top,
        w: (parent_rect.w - pad_left - pad_right).max(0.0),
        h: (parent_rect.h - pad_top - pad_bottom).max(0.0),
    };

    let grid_base = scratch.grid_child_pool.len();
    let ignored_base = scratch.ignored_pool.len();
    for idx in child_base..child_end {
        let child_id = scratch.child_pool[idx];
        let elem = read_layout_element_spec(store, child_id);
        if elem.is_some_and(|e| e.ignore_layout) {
            scratch.ignored_pool.push(child_id);
        } else {
            scratch.grid_child_pool.push(child_id);
        }
    }
    let grid_end = scratch.grid_child_pool.len();
    let ignored_end = scratch.ignored_pool.len();

    let count = grid_end - grid_base;
    if count > 0 {
        let cols = resolve_grid_columns(spec, inner.w);
        let cell_w = match spec.align {
            LayoutAlign::Stretch if inner.w > 0.0 => {
                let total_gap_x = spec.spacing_x * (cols.saturating_sub(1) as f32);
                ((inner.w - total_gap_x).max(0.0) / (cols as f32)).max(1.0)
            }
            _ => spec.cell_w,
        };
        let used_row_w = (cols.min(count) as f32) * cell_w
            + ((cols.min(count).saturating_sub(1)) as f32) * spec.spacing_x;
        let row_start_x = match spec.align {
            LayoutAlign::Start | LayoutAlign::Stretch => inner.x,
            LayoutAlign::Center => inner.x + ((inner.w - used_row_w) * 0.5).max(0.0),
            LayoutAlign::End => inner.x + (inner.w - used_row_w).max(0.0),
        };
        let cell_h = spec.cell_h;
        let step_x = cell_w + spec.spacing_x;
        let step_y = cell_h + spec.spacing_y;

        for i in 0..count {
            if out.len() >= MAX_NODES_PER_CANVAS {
                break;
            }
            let child_id = scratch.grid_child_pool[grid_base + i];
            if !scratch.mark_visited(child_id) {
                continue;
            }
            let col = i % cols;
            let row = i / cols;
            let cx = row_start_x + (col as f32) * step_x;
            let cy = inner.y + (row as f32) * step_y;
            let cell_rect = UiRectPx {
                x: if cx.is_finite() { cx } else { inner.x },
                y: if cy.is_finite() { cy } else { inner.y },
                w: cell_w.clamp(0.0, MAX_FITTED_EXTENT_PX),
                h: cell_h.clamp(0.0, MAX_FITTED_EXTENT_PX),
            };
            visit_child(
                store,
                child_id,
                cell_rect,
                child_clip,
                depth + 1,
                enclosing_scroll_cid,
                modal_z_order,
                scroll_offsets,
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
        visit_child(
            store,
            child_id,
            child_rect,
            child_clip,
            depth + 1,
            enclosing_scroll_cid,
            modal_z_order,
            scroll_offsets,
            scratch,
            out,
        );
    }

    scratch.grid_child_pool.truncate(grid_base);
    scratch.ignored_pool.truncate(ignored_base);
}
