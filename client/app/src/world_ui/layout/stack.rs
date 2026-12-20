//! 2-pass stack measurement, 3-tier main-axis distribution (Min -> Preferred -> Flexible),
//! cross-axis alignment, and anchored rectangle resolution.
//!
//! Guarantees:
//! - Deterministic, monotonic size distribution without heap allocation (writes into caller's
//!   `out_sizes` scratch buffer).
//! - Preserves Wave 1 equal-split behavior when a child has no `LayoutElement` main-axis constraints.

use alchemy_shared_sim::EntityId;

use super::soa::{ChildAxisMeasure, LayoutAlign, LayoutDirection, UiRectPx};
use super::spec::{LayoutContainerSpec, LayoutElementSpec, RectSpec};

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
