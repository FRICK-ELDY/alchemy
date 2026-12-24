//! SoA DFS layout traversal supporting `RectTransform`, 2-pass `VerticalLayout` /
//! `HorizontalLayout` + `LayoutElement`, and `Mask` clip propagation.
//!
//! Guarantees:
//! - Zero inter-frame heap allocations when reusing [`LayoutScratch`] and [`LaidOutNodes`].
//! - Deterministic DFS traversal with cycle protection and ceilings (`MAX_NODES_PER_CANVAS`,
//!   `MAX_UI_TREE_DEPTH`).
//! - `Mask` intersects `clip_rect` for all descendants (0 extra DrawCalls) and suppresses the
//!   mask node's own `Image` when `ShowMaskGraphic = false`.

use std::collections::BTreeMap;

use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, SceneStore};

use super::arc::{
    layout_arc_children, read_arc_layout_spec, read_outlined_arc_geometry_by_cid,
    resolve_standalone_outlined_arc, ResolvedArcSector,
};
use super::grid::{
    apply_content_size_fitter, layout_grid_children, measure_fitter_before_children,
};
use super::phase_b_spec::{
    read_content_size_fitter_spec, read_grid_layout_spec, read_modal_overlay_spec_by_cid,
};
use super::soa::{
    LaidOutNodes, LayoutScratch, UiRectPx, MAX_NODES_PER_CANVAS, MAX_UI_TREE_DEPTH,
};
use super::spec::{
    first_enabled_component, is_node_active, read_layout_spec, read_mask_spec, read_rect_spec,
    read_scroll_rect_spec_by_cid,
};
use super::stack::{layout_stack_children, resolve_anchored_rect};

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
#[cfg(test)]
pub fn compute_canvas_layout(
    store: &SceneStore,
    canvas_entity: EntityId,
    res_x: f32,
    res_y: f32,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
) {
    let empty = BTreeMap::new();
    compute_canvas_layout_with_scroll(store, canvas_entity, res_x, res_y, &empty, scratch, out);
}

/// Compute laid-out 2D rectangles applying local volatile `ScrollRect` offsets (s-868).
pub fn compute_canvas_layout_with_scroll(
    store: &SceneStore,
    canvas_entity: EntityId,
    res_x: f32,
    res_y: f32,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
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
        None,
        None,
        None,
        scroll_offsets,
        scratch,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn visit_node(
    store: &SceneStore,
    entity_id: EntityId,
    mut rect: UiRectPx,
    clip: UiRectPx,
    depth: usize,
    is_canvas_root: bool,
    enclosing_scroll_cid: Option<ComponentId>,
    modal_z_order: Option<u32>,
    assigned_arc_sector: Option<ResolvedArcSector>,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
) {
    if out.len() >= MAX_NODES_PER_CANVAS {
        return;
    }

    let modal_overlay_cid = first_enabled_component(store, entity_id, ComponentKind::ModalOverlay);
    let next_modal_z = if let Some(mcid) = modal_overlay_cid {
        let mspec = read_modal_overlay_spec_by_cid(store, mcid);
        if !mspec.active {
            return;
        }
        Some(modal_z_order.map_or(mspec.z_order, |pz| pz.max(mspec.z_order)))
    } else {
        modal_z_order
    };

    let image_cid = first_enabled_component(store, entity_id, ComponentKind::Image);
    let outlined_arc_cid = first_enabled_component(store, entity_id, ComponentKind::OutlinedArc);
    let text_cid = first_enabled_component(store, entity_id, ComponentKind::Text);
    let button_cid = first_enabled_component(store, entity_id, ComponentKind::Button);
    let checkbox_cid = first_enabled_component(store, entity_id, ComponentKind::Checkbox);
    let slider_cid = first_enabled_component(store, entity_id, ComponentKind::Slider);
    let scroll_rect_cid = first_enabled_component(store, entity_id, ComponentKind::ScrollRect);
    let interaction_block_cid =
        first_enabled_component(store, entity_id, ComponentKind::InteractionBlock);
    let text_field_cid = first_enabled_component(store, entity_id, ComponentKind::TextField);
    let mask_spec = read_mask_spec(store, entity_id);
    let suppress_image = mask_spec.is_some_and(|m| !m.show_mask_graphic);
    let next_enclosing_scroll = scroll_rect_cid.or(enclosing_scroll_cid);

    let child_base = scratch.child_pool.len();
    if depth < MAX_UI_TREE_DEPTH {
        for &cid in store.children_of(Some(entity_id)) {
            if !scratch.is_visited(cid)
                && is_node_active(store, cid)
                && first_enabled_component(store, cid, ComponentKind::Canvas).is_none()
            {
                scratch.child_pool.push(cid);
            }
        }
    }
    let child_end = scratch.child_pool.len();

    let fitter_spec = read_content_size_fitter_spec(store, entity_id);
    let mut fitter_applied = false;
    if let Some(fitter) = fitter_spec {
        if let Some((min_w, min_h, pref_w, pref_h)) = measure_fitter_before_children(
            store,
            entity_id,
            rect,
            &scratch.child_pool[child_base..child_end],
        ) {
            rect = apply_content_size_fitter(rect, fitter, min_w, min_h, pref_w, pref_h);
            fitter_applied = true;
        }
    }

    let resolved_arc_sector = outlined_arc_cid.and_then(|arc_cid| {
        assigned_arc_sector.or_else(|| {
            let (start_deg, sweep_deg, inner, outer) =
                read_outlined_arc_geometry_by_cid(store, arc_cid)?;
            resolve_standalone_outlined_arc(rect, start_deg, sweep_deg, inner, outer)
        })
    });

    let has_emitted_component = image_cid.is_some()
        || outlined_arc_cid.is_some()
        || text_cid.is_some()
        || button_cid.is_some()
        || checkbox_cid.is_some()
        || slider_cid.is_some()
        || scroll_rect_cid.is_some()
        || interaction_block_cid.is_some()
        || text_field_cid.is_some()
        || modal_overlay_cid.is_some();

    if !is_canvas_root || has_emitted_component {
        out.push(
            entity_id,
            rect,
            clip,
            image_cid,
            outlined_arc_cid,
            resolved_arc_sector,
            text_cid,
            button_cid,
            checkbox_cid,
            slider_cid,
            scroll_rect_cid,
            interaction_block_cid,
            text_field_cid,
            modal_overlay_cid,
            next_modal_z,
            next_enclosing_scroll,
            suppress_image,
        );
    }

    if depth >= MAX_UI_TREE_DEPTH || out.len() >= MAX_NODES_PER_CANVAS || child_base == child_end {
        scratch.child_pool.truncate(child_base);
        return;
    }

    let self_idx = if !is_canvas_root || has_emitted_component {
        Some(out.len().saturating_sub(1))
    } else {
        None
    };

    let child_clip = if mask_spec.is_some() {
        intersect_rect(clip, rect)
    } else {
        clip
    };

    const MAX_AUTO_SCROLL_PX: f32 = 16_384.0;
    let scroll_state = scroll_rect_cid.map(|scid| {
        let sspec = read_scroll_rect_spec_by_cid(store, scid);
        let raw = scroll_offsets.get(&scid).copied().unwrap_or([0.0, 0.0]);
        let max_x = if sspec.horizontal {
            if sspec.content_w > 0.0 {
                (sspec.content_w - rect.w).max(0.0)
            } else {
                MAX_AUTO_SCROLL_PX
            }
        } else {
            0.0
        };
        let max_y = if sspec.vertical {
            if sspec.content_h > 0.0 {
                (sspec.content_h - rect.h).max(0.0)
            } else {
                MAX_AUTO_SCROLL_PX
            }
        } else {
            0.0
        };
        let ox = if raw[0].is_finite() {
            raw[0].clamp(0.0, max_x)
        } else {
            0.0
        };
        let oy = if raw[1].is_finite() {
            raw[1].clamp(0.0, max_y)
        } else {
            0.0
        };
        let content_rect = UiRectPx {
            x: rect.x - ox,
            y: rect.y - oy,
            w: if sspec.horizontal && sspec.content_w > 0.0 {
                sspec.content_w.max(rect.w)
            } else {
                rect.w
            },
            h: if sspec.vertical && sspec.content_h > 0.0 {
                sspec.content_h.max(rect.h)
            } else {
                rect.h
            },
        };
        (sspec, ox, oy, content_rect)
    });
    let content_rect = scroll_state.map(|(_, _, _, cr)| cr).unwrap_or(rect);
    let desc_start = out.len();

    if let Some(arc_res) = read_arc_layout_spec(store, entity_id) {
        if let Ok(arc_spec) = arc_res {
            layout_arc_children(
                store,
                content_rect,
                child_clip,
                depth,
                next_enclosing_scroll,
                scroll_offsets,
                arc_spec,
                child_base,
                child_end,
                scratch,
                out,
                |s, cid, crect, cclip, d, esc, sec, soff, sc, o| {
                    visit_node(
                        s,
                        cid,
                        crect,
                        cclip,
                        d,
                        false,
                        esc,
                        next_modal_z,
                        sec,
                        soff,
                        sc,
                        o,
                    );
                },
            );
        }
    } else if let Some(grid_spec) = read_grid_layout_spec(store, entity_id) {
        layout_grid_children(
            store,
            content_rect,
            child_clip,
            depth,
            next_enclosing_scroll,
            next_modal_z,
            scroll_offsets,
            grid_spec,
            child_base,
            child_end,
            scratch,
            out,
            |s, cid, crect, cclip, d, esc, mz, soff, sc, o| {
                visit_node(s, cid, crect, cclip, d, false, esc, mz, None, soff, sc, o);
            },
        );
    } else if let Some(layout) = read_layout_spec(store, entity_id) {
        layout_stack_children(
            store,
            content_rect,
            child_clip,
            depth,
            next_enclosing_scroll,
            next_modal_z,
            scroll_offsets,
            layout,
            child_base,
            child_end,
            scratch,
            out,
            |s, cid, crect, cclip, d, esc, mz, soff, sc, o| {
                visit_node(s, cid, crect, cclip, d, false, esc, mz, None, soff, sc, o);
            },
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
            let child_rect = resolve_anchored_rect(content_rect, read_rect_spec(store, child_id));
            visit_node(
                store,
                child_id,
                child_rect,
                child_clip,
                depth + 1,
                false,
                next_enclosing_scroll,
                next_modal_z,
                None,
                scroll_offsets,
                scratch,
                out,
            );
        }
    }

    if let (Some(fitter), false, Some(sidx)) = (fitter_spec, fitter_applied, self_idx) {
        let mut bw = 0.0_f32;
        let mut bh = 0.0_f32;
        for r in &out.rects[desc_start..] {
            let right = (r.x + r.w) - rect.x;
            let bottom = (r.y + r.h) - rect.y;
            if right.is_finite() {
                bw = bw.max(right);
            }
            if bottom.is_finite() {
                bh = bh.max(bottom);
            }
        }
        out.rects[sidx] = apply_content_size_fitter(rect, fitter, bw, bh, bw, bh);
    }

    if let Some((sspec, ox, oy, _)) = scroll_state {
        let mut auto_w = 0.0_f32;
        let mut auto_h = 0.0_f32;
        for r in &out.rects[desc_start..] {
            let right = (r.x + ox) + r.w - rect.x;
            let bottom = (r.y + oy) + r.h - rect.y;
            if right.is_finite() {
                auto_w = auto_w.max(right);
            }
            if bottom.is_finite() {
                auto_h = auto_h.max(bottom);
            }
        }
        let resolved_w = if sspec.content_w > 0.0 {
            sspec.content_w
        } else {
            auto_w.clamp(0.0, MAX_AUTO_SCROLL_PX)
        };
        let resolved_h = if sspec.content_h > 0.0 {
            sspec.content_h
        } else {
            auto_h.clamp(0.0, MAX_AUTO_SCROLL_PX)
        };
        if let Some(sidx) = self_idx {
            out.scroll_content_sizes[sidx] = [resolved_w, resolved_h];
        }
        let clamped_ox = if sspec.horizontal {
            ox.clamp(0.0, (resolved_w - rect.w).max(0.0))
        } else {
            0.0
        };
        let clamped_oy = if sspec.vertical {
            oy.clamp(0.0, (resolved_h - rect.h).max(0.0))
        } else {
            0.0
        };
        let dx = ox - clamped_ox;
        let dy = oy - clamped_oy;
        if dx.abs() > 1e-4 || dy.abs() > 1e-4 {
            for r in &mut out.rects[desc_start..] {
                r.x += dx;
                r.y += dy;
            }
            for s in out.arc_sectors[desc_start..].iter_mut().flatten() {
                s.translate(dx, dy);
            }
        }
    }

    scratch.child_pool.truncate(child_base);
}
