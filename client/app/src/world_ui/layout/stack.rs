//! 2-pass stack measurement, 3-tier main-axis distribution (Min -> Preferred -> Flexible),
//! cross-axis alignment, and anchored rectangle resolution.
//!
//! Guarantees:
//! - Deterministic, monotonic size distribution without heap allocation (writes into caller's
//!   `out_sizes` scratch buffer).
//! - Preserves Wave 1 equal-split behavior when a child has no `LayoutElement` main-axis constraints.

use std::collections::BTreeMap;

use alchemy_shared_sim::{ComponentId, EntityId, SceneStore};

use super::soa::{
    ChildAxisMeasure, LaidOutNodes, LayoutAlign, LayoutDirection, LayoutScratch, UiRectPx,
    MAX_NODES_PER_CANVAS,
};
use super::spec::{
    read_layout_element_spec, read_rect_spec, LayoutContainerSpec, LayoutElementSpec, RectSpec,
};

/// Resolve an anchored child rectangle inside `parent`.
#[inline]
pub(super) fn resolve_anchored_rect(parent: UiRectPx, spec: RectSpec) -> UiRectPx {
    let x0 = parent.x + parent.w * spec.anchors[0] + spec.offsets[0];
    let y0 = parent.y + parent.h * spec.anchors[1] + spec.offsets[1];
    let x1 = parent.x + parent.w * spec.anchors[2] + spec.offsets[2];
    let y1 = parent.y + parent.h * spec.anchors[3] + spec.offsets[3];
    UiRectPx {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

/// Extract main/cross axis sizing constraints for one stack-participating child (Pass 1).
pub(super) fn measure_child(
    entity_id: EntityId,
    elem: Option<LayoutElementSpec>,
    direction: LayoutDirection,
) -> ChildAxisMeasure {
    let Some(e) = elem else {
        return ChildAxisMeasure {
            entity_id,
            main_min: 0.0,
            main_pref: 0.0,
            main_flex: 1.0,
            cross_min: 0.0,
            cross_pref: 0.0,
            cross_flex: 0.0,
            has_cross_constraint: false,
        };
    };

    let (raw_main_min, raw_main_pref, raw_main_flex, raw_cross_min, raw_cross_pref, raw_cross_flex) =
        match direction {
            LayoutDirection::Vertical => (e.min_h, e.pref_h, e.flex_h, e.min_w, e.pref_w, e.flex_w),
            LayoutDirection::Horizontal => {
                (e.min_w, e.pref_w, e.flex_w, e.min_h, e.pref_h, e.flex_h)
            }
        };

    let (main_min, main_pref, main_flex) =
        if raw_main_min < 0.0 && raw_main_pref < 0.0 && raw_main_flex < 0.0 {
            (0.0, 0.0, 1.0)
        } else {
            let min = raw_main_min.max(0.0);
            let pref = if raw_main_pref >= 0.0 {
                raw_main_pref.max(min)
            } else {
                min
            };
            let flex = raw_main_flex.max(0.0);
            (min, pref, flex)
        };

    let has_cross_constraint =
        raw_cross_min >= 0.0 || raw_cross_pref >= 0.0 || raw_cross_flex >= 0.0;
    let cross_min = raw_cross_min.max(0.0);
    let cross_pref = if raw_cross_pref >= 0.0 {
        raw_cross_pref.max(cross_min)
    } else {
        cross_min
    };
    let cross_flex = raw_cross_flex.max(0.0);

    ChildAxisMeasure {
        entity_id,
        main_min,
        main_pref,
        main_flex,
        cross_min,
        cross_pref,
        cross_flex,
        has_cross_constraint,
    }
}

/// Pass-2 3-tier distribution along main axis: Min -> Preferred -> Flexible.
pub(super) fn distribute_main_axis(
    measures: &[ChildAxisMeasure],
    avail: f32,
    out_sizes: &mut Vec<f32>,
) {
    let mut sum_min = 0.0_f32;
    let mut sum_pref = 0.0_f32;
    let mut sum_flex = 0.0_f32;
    for m in measures {
        sum_min += m.main_min;
        sum_pref += m.main_pref;
        sum_flex += m.main_flex;
    }

    if avail <= sum_min {
        let scale = if sum_min > 0.0 { avail / sum_min } else { 0.0 };
        for m in measures {
            out_sizes.push((m.main_min * scale).max(0.0));
        }
    } else if avail <= sum_pref {
        let denom = sum_pref - sum_min;
        let t = if denom > 0.0 {
            ((avail - sum_min) / denom).clamp(0.0, 1.0)
        } else {
            0.0
        };
        for m in measures {
            let size = m.main_min + (m.main_pref - m.main_min) * t;
            out_sizes.push(size.max(0.0));
        }
    } else {
        let extra = avail - sum_pref;
        for m in measures {
            let flex_add = if sum_flex > 0.0 {
                extra * (m.main_flex / sum_flex)
            } else {
                0.0
            };
            out_sizes.push((m.main_pref + flex_add).max(0.0));
        }
    }
}

/// Resolve a child's final rect inside its stack cell, honoring cross-axis `LayoutElement` and align.
pub(super) fn resolve_stack_child_rect(
    cell: UiRectPx,
    rect_spec: RectSpec,
    measure: ChildAxisMeasure,
    layout: LayoutContainerSpec,
) -> UiRectPx {
    if measure.has_cross_constraint {
        let inner_cross = match layout.direction {
            LayoutDirection::Vertical => cell.w,
            LayoutDirection::Horizontal => cell.h,
        };
        let target_cross = if layout.align == LayoutAlign::Stretch && measure.cross_flex > 0.0 {
            inner_cross
        } else if measure.cross_pref > 0.0 || measure.cross_min > 0.0 {
            measure.cross_pref.max(measure.cross_min).min(inner_cross)
        } else {
            inner_cross
        };
        return match layout.direction {
            LayoutDirection::Vertical => {
                let x = match layout.align {
                    LayoutAlign::Start | LayoutAlign::Stretch => cell.x,
                    LayoutAlign::Center => cell.x + (cell.w - target_cross) * 0.5,
                    LayoutAlign::End => cell.x + (cell.w - target_cross),
                };
                UiRectPx {
                    x,
                    y: cell.y,
                    w: target_cross,
                    h: cell.h,
                }
            }
            LayoutDirection::Horizontal => {
                let y = match layout.align {
                    LayoutAlign::Start | LayoutAlign::Stretch => cell.y,
                    LayoutAlign::Center => cell.y + (cell.h - target_cross) * 0.5,
                    LayoutAlign::End => cell.y + (cell.h - target_cross),
                };
                UiRectPx {
                    x: cell.x,
                    y,
                    w: cell.w,
                    h: target_cross,
                }
            }
        };
    }

    match layout.align {
        LayoutAlign::Stretch => resolve_anchored_rect(cell, rect_spec),
        LayoutAlign::Start | LayoutAlign::Center | LayoutAlign::End => {
            let resolved = resolve_anchored_rect(cell, rect_spec);
            match layout.direction {
                LayoutDirection::Vertical => {
                    let w = resolved.w.min(cell.w);
                    let x = match layout.align {
                        LayoutAlign::Start => cell.x,
                        LayoutAlign::Center => cell.x + (cell.w - w) * 0.5,
                        LayoutAlign::End => cell.x + (cell.w - w),
                        LayoutAlign::Stretch => cell.x,
                    };
                    UiRectPx {
                        x,
                        y: resolved.y,
                        w,
                        h: resolved.h,
                    }
                }
                LayoutDirection::Horizontal => {
                    let h = resolved.h.min(cell.h);
                    let y = match layout.align {
                        LayoutAlign::Start => cell.y,
                        LayoutAlign::Center => cell.y + (cell.h - h) * 0.5,
                        LayoutAlign::End => cell.y + (cell.h - h),
                        LayoutAlign::Stretch => cell.y,
                    };
                    UiRectPx {
                        x: resolved.x,
                        y,
                        w: resolved.w,
                        h,
                    }
                }
            }
        }
    }
}

/// Lay out direct children of a `VerticalLayout` / `HorizontalLayout` container using 2-pass measurement.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_stack_children<F>(
    store: &SceneStore,
    parent_rect: UiRectPx,
    child_clip: UiRectPx,
    depth: usize,
    enclosing_scroll_cid: Option<ComponentId>,
    modal_z_order: Option<u32>,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
    layout: LayoutContainerSpec,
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
            visit_child(
                store,
                m.entity_id,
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

    scratch.size_pool.truncate(size_base);
    scratch.measure_pool.truncate(measure_base);
    scratch.ignored_pool.truncate(ignored_base);
}
