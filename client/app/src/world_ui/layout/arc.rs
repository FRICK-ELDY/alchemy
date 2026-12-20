//! Polar annular sector layout solver (`ArcLayout`) and standalone `OutlinedArc` geometry
//! resolution (Canvas space: top-left origin, Y-down; angles: visual Y-up degrees · s-869).
//!
//! Guarantees:
//! - Deterministic sector angles, angular gaps, and label centers for `N` participating children
//!   with zero heap allocations (reuses `LayoutScratch` pools).
//! - Fail-closed rejection of invalid angles, inverted/degenerate radii (`inner >= outer`),
//!   non-finite parameters, or zero-area bounds.
//! - Honors `LayoutElement.IgnoreLayout = true` so hub/status overlays inside an `ArcLayout`
//!   keep regular anchored `RectTransform` layout.
//!
//! Non-guarantees:
//! - Nested `ArcLayout` radial warping or non-circular elliptical rings.

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    validate_arc_layout_geometry, validate_outlined_arc_geometry, ARC_LAYOUT_DEFAULT_INNER_RADIUS,
    ARC_LAYOUT_DEFAULT_LABEL_RADIUS, ARC_LAYOUT_DEFAULT_OUTER_RADIUS,
    ARC_LAYOUT_DEFAULT_SEPARATION, ARC_LAYOUT_DEFAULT_START_ANGLE, ARC_LAYOUT_DEFAULT_TOTAL_ARC,
    OUTLINED_ARC_DEFAULT_INNER_RADIUS, OUTLINED_ARC_DEFAULT_OUTER_RADIUS,
    OUTLINED_ARC_DEFAULT_START_ANGLE, OUTLINED_ARC_DEFAULT_SWEEP_ANGLE,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

use super::soa::{LaidOutNodes, LayoutScratch, UiRectPx, MAX_NODES_PER_CANVAS};
use super::spec::{first_enabled_component, read_layout_element_spec, read_rect_spec};
use super::stack::resolve_anchored_rect;

/// Read-only parameters for [`alchemy_shared_sim::ComponentKind::ArcLayout`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcLayoutSpec {
    pub start_angle_deg: f32,
    pub total_arc_deg: f32,
    pub separation_deg: f32,
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub clockwise: bool,
    /// Normalized label radius (`0.0` = auto midpoint of `inner_radius` and `outer_radius`).
    pub label_radius: f32,
}

/// Resolved polar annular sector geometry in canvas virtual pixels (top-left origin, Y-down).
///
/// Angles follow the visual Y-up convention (`0° = +X right`, `90° = +Y up / 12 o'clock`),
/// matching `instanced_prim.wgsl` (`UiPrimKind::OutlinedArc`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedArcSector {
    /// Bounding rectangle of the full arc ring in canvas virtual px.
    pub bounds_rect: UiRectPx,
    /// Ring center `(cx, cy)` in canvas virtual px.
    pub center: [f32; 2],
    /// Reference outer circle radius `min(bounds_rect.w, bounds_rect.h) * 0.5` in virtual px.
    pub max_r_px: f32,
    /// Sector midpoint angle in visual Y-up degrees.
    pub mid_angle_deg: f32,
    /// Sector angular span in degrees (`(0, 360]`).
    pub sweep_angle_deg: f32,
    /// Normalized inner radius ratio (`0.0..=1.0`, `< outer_radius`).
    pub inner_radius: f32,
    /// Normalized outer radius ratio (`0.0..=1.0`, `> inner_radius`).
    pub outer_radius: f32,
    /// Deterministic label center `(lx, ly)` in canvas virtual px (Y-down).
    pub label_center: [f32; 2],
    /// Deterministic label rectangle centered on `label_center`.
    pub label_rect: UiRectPx,
}

impl ResolvedArcSector {
    /// Translate all canvas-space positions by `(dx, dy)` (e.g. `ScrollRect` auto-scroll clamp).
    #[inline]
    pub(super) fn translate(&mut self, dx: f32, dy: f32) {
        self.bounds_rect.x += dx;
        self.bounds_rect.y += dy;
        self.center[0] += dx;
        self.center[1] += dy;
        self.label_center[0] += dx;
        self.label_center[1] += dy;
        self.label_rect.x += dx;
        self.label_rect.y += dy;
    }
}

/// Compute the `index`-th polar sector out of `count` children inside `parent_rect`.
///
/// Angle convention:
/// - Full circle (`total_arc_deg >= 360°`): `start_angle_deg` is the **center angle** of sector `0`
///   (e.g. `90°` centers sector `0` at 12 o'clock, matching radial menus).
/// - Partial arc (`total_arc_deg < 360°`): `start_angle_deg` is the **leading edge angle** of
///   sector `0`, sweeping `total_arc_deg` in the chosen direction (`clockwise` or CCW).
///
/// Returns `None` fail-closed if geometry parameters are invalid, radii are inverted/degenerate,
/// `count == 0`, `index >= count`, or `parent_rect` has non-positive area.
pub fn compute_arc_sector(
    parent_rect: UiRectPx,
    spec: ArcLayoutSpec,
    index: usize,
    count: usize,
) -> Option<ResolvedArcSector> {
    if count == 0 || index >= count {
        return None;
    }
    if !validate_arc_layout_geometry(
        spec.start_angle_deg,
        spec.total_arc_deg,
        spec.separation_deg,
        spec.inner_radius,
        spec.outer_radius,
        spec.label_radius,
    ) {
        return None;
    }
    let max_r_px = parent_rect.w.min(parent_rect.h) * 0.5;
    if !max_r_px.is_finite() || max_r_px <= 0.0 {
        return None;
    }

    let dir = if spec.clockwise { -1.0_f32 } else { 1.0_f32 };
    let (mid_angle_deg, sweep_angle_deg) = if spec.total_arc_deg >= 360.0 - 1e-4 {
        let slot_arc = 360.0 / (count as f32);
        let eff_sep = if count <= 1 {
            0.0
        } else {
            spec.separation_deg.min(slot_arc)
        };
        let sweep = (slot_arc - eff_sep).max(0.0);
        let mid = spec.start_angle_deg + dir * (index as f32) * slot_arc;
        (mid, sweep)
    } else {
        let gaps = count.saturating_sub(1) as f32;
        let eff_sep = if count <= 1 {
            0.0
        } else {
            spec.separation_deg.min(spec.total_arc_deg / gaps)
        };
        let sweep = ((spec.total_arc_deg - eff_sep * gaps) / (count as f32)).max(0.0);
        let step = sweep + eff_sep;
        let mid = spec.start_angle_deg + dir * (sweep * 0.5 + (index as f32) * step);
        (mid, sweep)
    };

    if !sweep_angle_deg.is_finite() || sweep_angle_deg <= 1e-4 {
        return None;
    }

    let label_r_ratio = if spec.label_radius > 0.0 {
        spec.label_radius
    } else {
        0.5 * (spec.inner_radius + spec.outer_radius)
    };
    Some(build_resolved_sector(
        parent_rect,
        max_r_px,
        mid_angle_deg,
        sweep_angle_deg,
        spec.inner_radius,
        spec.outer_radius,
        label_r_ratio,
    ))
}

/// Resolve a standalone `OutlinedArc` (not governed by an `ArcLayout` parent) inside `node_rect`.
///
/// Returns `None` fail-closed if geometry parameters are invalid or radii are inverted/degenerate.
pub(super) fn resolve_standalone_outlined_arc(
    node_rect: UiRectPx,
    start_angle_deg: f32,
    sweep_angle_deg: f32,
    inner_radius: f32,
    outer_radius: f32,
) -> Option<ResolvedArcSector> {
    if !validate_outlined_arc_geometry(start_angle_deg, sweep_angle_deg, inner_radius, outer_radius)
    {
        return None;
    }
    let max_r_px = node_rect.w.min(node_rect.h) * 0.5;
    if !max_r_px.is_finite() || max_r_px <= 0.0 {
        return None;
    }
    let mid_angle_deg = start_angle_deg + sweep_angle_deg * 0.5;
    let label_r_ratio = 0.5 * (inner_radius + outer_radius);
    Some(build_resolved_sector(
        node_rect,
        max_r_px,
        mid_angle_deg,
        sweep_angle_deg,
        inner_radius,
        outer_radius,
        label_r_ratio,
    ))
}

#[inline]
fn build_resolved_sector(
    bounds_rect: UiRectPx,
    max_r_px: f32,
    mid_angle_deg: f32,
    sweep_angle_deg: f32,
    inner_radius: f32,
    outer_radius: f32,
    label_r_ratio: f32,
) -> ResolvedArcSector {
    let cx = bounds_rect.x + bounds_rect.w * 0.5;
    let cy = bounds_rect.y + bounds_rect.h * 0.5;
    let label_r_px = label_r_ratio * max_r_px;
    let mid_rad = mid_angle_deg.to_radians();
    let lx = cx + label_r_px * mid_rad.cos();
    let ly = cy - label_r_px * mid_rad.sin();

    let ring_thickness = (outer_radius - inner_radius) * max_r_px;
    let half_chord_angle = (sweep_angle_deg.min(180.0) * 0.5).to_radians();
    let chord = 2.0 * label_r_px * half_chord_angle.sin();
    let label_w = chord
        .max(ring_thickness)
        .clamp(24.0, bounds_rect.w.max(24.0));
    let label_h = ring_thickness.clamp(18.0, bounds_rect.h.max(18.0));
    let label_rect = UiRectPx {
        x: lx - label_w * 0.5,
        y: ly - label_h * 0.5,
        w: label_w,
        h: label_h,
    };

    ResolvedArcSector {
        bounds_rect,
        center: [cx, cy],
        max_r_px,
        mid_angle_deg,
        sweep_angle_deg,
        inner_radius,
        outer_radius,
        label_center: [lx, ly],
        label_rect,
    }
}

/// Lay out direct children of an `ArcLayout` container, assigning deterministic polar sectors to
/// participating children and regular anchored rects to `IgnoreLayout` children.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_arc_children<F>(
    store: &SceneStore,
    parent_rect: UiRectPx,
    child_clip: UiRectPx,
    depth: usize,
    enclosing_scroll_cid: Option<ComponentId>,
    scroll_offsets: &BTreeMap<ComponentId, [f32; 2]>,
    arc_spec: ArcLayoutSpec,
    child_base: usize,
    child_end: usize,
    scratch: &mut LayoutScratch,
    out: &mut LaidOutNodes,
    mut visit_child: F,
) where
    F: FnMut(
        &SceneStore,
        u32,
        UiRectPx,
        UiRectPx,
        usize,
        Option<ComponentId>,
        Option<ResolvedArcSector>,
        &BTreeMap<ComponentId, [f32; 2]>,
        &mut LayoutScratch,
        &mut LaidOutNodes,
    ),
{
    let participating_base = scratch.arc_child_pool.len();
    let ignored_base = scratch.ignored_pool.len();
    for idx in child_base..child_end {
        let child_id = scratch.child_pool[idx];
        let elem = read_layout_element_spec(store, child_id);
        if elem.is_some_and(|e| e.ignore_layout) {
            scratch.ignored_pool.push(child_id);
        } else {
            scratch.arc_child_pool.push(child_id);
        }
    }
    let participating_end = scratch.arc_child_pool.len();
    let ignored_end = scratch.ignored_pool.len();
    let count = participating_end - participating_base;

    for i in 0..count {
        if out.len() >= MAX_NODES_PER_CANVAS {
            break;
        }
        let child_id = scratch.arc_child_pool[participating_base + i];
        if !scratch.mark_visited(child_id) {
            continue;
        }
        let sector = compute_arc_sector(parent_rect, arc_spec, i, count);
        let child_rect = sector.map(|s| s.label_rect).unwrap_or_default();
        visit_child(
            store,
            child_id,
            child_rect,
            child_clip,
            depth + 1,
            enclosing_scroll_cid,
            sector,
            scroll_offsets,
            scratch,
            out,
        );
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
            None,
            scroll_offsets,
            scratch,
            out,
        );
    }

    scratch.arc_child_pool.truncate(participating_base);
    scratch.ignored_pool.truncate(ignored_base);
}

/// Read an optional `f32` property: `None` uses `default`; wrong type or non-finite returns `None`.
#[inline]
fn read_strict_f32(
    store: &SceneStore,
    cid: ComponentId,
    field_id: u32,
    default: f32,
) -> Option<f32> {
    match store.component_property(cid, field_id) {
        None => Some(default),
        Some(PropValue::F32(v)) if v.is_finite() => Some(*v),
        Some(_) => None,
    }
}

/// Read and validate [`ComponentKind::ArcLayout`] parameters fail-closed.
///
/// Returns `Some(Ok(spec))` when valid, `Some(Err(()))` when invalid/wrong-typed, and `None`
/// when no enabled `ArcLayout` is attached.
pub(super) fn read_arc_layout_spec(
    store: &SceneStore,
    entity_id: EntityId,
) -> Option<Result<ArcLayoutSpec, ()>> {
    let cid = first_enabled_component(store, entity_id, ComponentKind::ArcLayout)?;
    let read = |fid, def| read_strict_f32(store, cid, fid, def);
    let (Some(start), Some(total), Some(sep), Some(inner), Some(outer), Some(label)) = (
        read(
            edit_field_id::ARC_LAYOUT_START_ANGLE,
            ARC_LAYOUT_DEFAULT_START_ANGLE,
        ),
        read(
            edit_field_id::ARC_LAYOUT_TOTAL_ARC,
            ARC_LAYOUT_DEFAULT_TOTAL_ARC,
        ),
        read(
            edit_field_id::ARC_LAYOUT_SEPARATION,
            ARC_LAYOUT_DEFAULT_SEPARATION,
        ),
        read(
            edit_field_id::ARC_LAYOUT_INNER_RADIUS,
            ARC_LAYOUT_DEFAULT_INNER_RADIUS,
        ),
        read(
            edit_field_id::ARC_LAYOUT_OUTER_RADIUS,
            ARC_LAYOUT_DEFAULT_OUTER_RADIUS,
        ),
        read(
            edit_field_id::ARC_LAYOUT_LABEL_RADIUS,
            ARC_LAYOUT_DEFAULT_LABEL_RADIUS,
        ),
    ) else {
        return Some(Err(()));
    };
    if !validate_arc_layout_geometry(start, total, sep, inner, outer, label) {
        return Some(Err(()));
    }
    let clockwise = match store.component_property(cid, edit_field_id::ARC_LAYOUT_CLOCKWISE) {
        None => true,
        Some(PropValue::Bool(b)) => *b,
        Some(_) => return Some(Err(())),
    };
    Some(Ok(ArcLayoutSpec {
        start_angle_deg: start,
        total_arc_deg: total,
        separation_deg: sep,
        inner_radius: inner,
        outer_radius: outer,
        clockwise,
        label_radius: label,
    }))
}

/// Read and validate standalone [`ComponentKind::OutlinedArc`] geometry fail-closed.
pub(super) fn read_outlined_arc_geometry_by_cid(
    store: &SceneStore,
    cid: ComponentId,
) -> Option<(f32, f32, f32, f32)> {
    let start_deg = read_strict_f32(
        store,
        cid,
        edit_field_id::OUTLINED_ARC_START_ANGLE,
        OUTLINED_ARC_DEFAULT_START_ANGLE,
    )?;
    let sweep_deg = read_strict_f32(
        store,
        cid,
        edit_field_id::OUTLINED_ARC_SWEEP_ANGLE,
        OUTLINED_ARC_DEFAULT_SWEEP_ANGLE,
    )?;
    let inner = read_strict_f32(
        store,
        cid,
        edit_field_id::OUTLINED_ARC_INNER_RADIUS,
        OUTLINED_ARC_DEFAULT_INNER_RADIUS,
    )?;
    let outer = read_strict_f32(
        store,
        cid,
        edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
        OUTLINED_ARC_DEFAULT_OUTER_RADIUS,
    )?;
    if !validate_outlined_arc_geometry(start_deg, sweep_deg, inner, outer) {
        return None;
    }
    Some((start_deg, sweep_deg, inner, outer))
}
