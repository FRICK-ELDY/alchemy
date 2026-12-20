//! Pure-Rust 1-pass 2D layout solver for `Canvas` subtrees (Canvas space: top-left origin, Y-down).
//!
//! Guarantees:
//! - Deterministic DFS traversal sorted by `EntityId` with cycle protection and hard ceilings
//!   ([`MAX_NODES_PER_CANVAS`], [`MAX_UI_TREE_DEPTH`]).
//! - Respects `NODE_ACTIVE = false` by skipping inactive subtrees.
//! - Resolves `RectTransform` normalized anchors + pixel offsets and 1-pass `VerticalLayout` /
//!   `HorizontalLayout` stack containers without external layout crates.
//!
//! Non-guarantees:
//! - Multi-pass intrinsic text sizing, `LayoutElement` / `Mask` solver (s-867), or Flexbox wrapping.

use std::collections::HashSet;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    UI_LAYOUT_DEFAULT_PADDING, UI_LAYOUT_DEFAULT_SPACING, UI_RECT_DEFAULT_ANCHORS,
    UI_RECT_DEFAULT_OFFSETS,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

/// Maximum concurrent `Canvas` panels baked per world frame (DoS ceiling).
pub const MAX_WORLD_UI_CANVASES: usize = 32;
/// Maximum descendant nodes visited per `Canvas` (DoS ceiling).
pub const MAX_NODES_PER_CANVAS: usize = 256;
/// Maximum UI hierarchy depth below a `Canvas` root (DoS ceiling).
pub const MAX_UI_TREE_DEPTH: usize = 16;

/// 2D rectangle in canvas virtual pixels (top-left origin, Y-down).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiRectPx {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl UiRectPx {
    /// True when point `(px, py)` lies inside this rectangle (inclusive bounds).
    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && px >= self.x
            && px <= self.x + self.w
            && py >= self.y
            && py <= self.y + self.h
    }
}

/// Stack axis for [`ComponentKind::VerticalLayout`] / [`ComponentKind::HorizontalLayout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutDirection {
    Vertical,
    Horizontal,
}

/// Cross-axis alignment for [`ComponentKind::VerticalLayout`] / [`ComponentKind::HorizontalLayout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutAlign {
    Start,
    Center,
    End,
    Stretch,
}

/// Layout-resolved UI node ready for primitive baking and hit registration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaidOutNode {
    pub entity_id: EntityId,
    pub rect: UiRectPx,
    pub clip: UiRectPx,
    pub image_cid: Option<ComponentId>,
    pub text_cid: Option<ComponentId>,
    pub button_cid: Option<ComponentId>,
}

#[derive(Clone, Copy, Debug)]
struct LayoutContainerSpec {
    direction: LayoutDirection,
    spacing: f32,
    padding: [f32; 4], // [top, right, bottom, left]
    align: LayoutAlign,
}

#[derive(Clone, Copy, Debug)]
struct RectSpec {
    anchors: [f32; 4], // [min_x, min_y, max_x, max_y]
    offsets: [f32; 4], // [min_x, min_y, max_x, max_y]
}

impl Default for RectSpec {
    fn default() -> Self {
        Self {
            anchors: UI_RECT_DEFAULT_ANCHORS,
            offsets: UI_RECT_DEFAULT_OFFSETS,
        }
    }
}

/// True when `entity_id` is live and does not have `NODE_ACTIVE == false`.
#[inline]
pub(super) fn is_node_active(store: &SceneStore, entity_id: EntityId) -> bool {
    if !store.is_live(entity_id) {
        return false;
    }
    !matches!(
        store.property(entity_id, edit_field_id::NODE_ACTIVE),
        Some(PropValue::Bool(false))
    )
}

/// First enabled attached component of `kind` owned by `entity_id` (deterministic min `ComponentId`).
#[inline]
pub(super) fn first_enabled_component(
    store: &SceneStore,
    entity_id: EntityId,
    kind: ComponentKind,
) -> Option<ComponentId> {
    store
        .entity_components(entity_id)
        .filter(|c| c.attached && c.enabled && c.kind == kind)
        .map(|c| c.id)
        .min()
}

fn read_rect_spec(store: &SceneStore, entity_id: EntityId) -> RectSpec {
    let Some(cid) = first_enabled_component(store, entity_id, ComponentKind::RectTransform) else {
        return RectSpec::default();
    };
    let anchors = match store.component_property(cid, edit_field_id::UI_RECT_ANCHORS) {
        Some(PropValue::F32x4(a))
            if a.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                && a[0] <= a[2]
                && a[1] <= a[3] =>
        {
            *a
        }
        _ => UI_RECT_DEFAULT_ANCHORS,
    };
    let offsets = match store.component_property(cid, edit_field_id::UI_RECT_OFFSETS) {
        Some(PropValue::F32x4(o)) if o.iter().all(|v| v.is_finite()) => *o,
        _ => UI_RECT_DEFAULT_OFFSETS,
    };
    RectSpec { anchors, offsets }
}

fn read_stack_layout_spec(
    store: &SceneStore,
    cid: ComponentId,
    direction: LayoutDirection,
    spacing_field: u32,
    padding_field: u32,
    align_field: u32,
) -> LayoutContainerSpec {
    let spacing = match store.component_property(cid, spacing_field) {
        Some(PropValue::F32(s)) if s.is_finite() && (0.0..=512.0).contains(s) => *s,
        _ => UI_LAYOUT_DEFAULT_SPACING,
    };
    let padding = match store.component_property(cid, padding_field) {
        Some(PropValue::F32x4(p))
            if p.iter().all(|v| v.is_finite() && (0.0..=512.0).contains(v)) =>
        {
            *p
        }
        _ => UI_LAYOUT_DEFAULT_PADDING,
    };
    let align = match store.component_property(cid, align_field) {
        Some(PropValue::U32(0)) => LayoutAlign::Start,
        Some(PropValue::U32(1)) => LayoutAlign::Center,
        Some(PropValue::U32(2)) => LayoutAlign::End,
        _ => LayoutAlign::Stretch,
    };
    LayoutContainerSpec {
        direction,
        spacing,
        padding,
        align,
    }
}

fn read_layout_spec(store: &SceneStore, entity_id: EntityId) -> Option<LayoutContainerSpec> {
    if let Some(cid) = first_enabled_component(store, entity_id, ComponentKind::VerticalLayout) {
        return Some(read_stack_layout_spec(
            store,
            cid,
            LayoutDirection::Vertical,
            edit_field_id::VERTICAL_LAYOUT_SPACING,
            edit_field_id::VERTICAL_LAYOUT_PADDING,
            edit_field_id::VERTICAL_LAYOUT_ALIGN,
        ));
    }
    if let Some(cid) = first_enabled_component(store, entity_id, ComponentKind::HorizontalLayout) {
        return Some(read_stack_layout_spec(
            store,
            cid,
            LayoutDirection::Horizontal,
            edit_field_id::HORIZONTAL_LAYOUT_SPACING,
            edit_field_id::HORIZONTAL_LAYOUT_PADDING,
            edit_field_id::HORIZONTAL_LAYOUT_ALIGN,
        ));
    }
    None
}

/// Resolve an anchored child rectangle inside `parent`.
#[inline]
fn resolve_anchored_rect(parent: UiRectPx, spec: RectSpec) -> UiRectPx {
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

/// Intersect two rectangles for clipping.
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

/// Compute laid-out 2D rectangles for all active UI nodes under `canvas_entity`.
///
/// Nested descendant `Canvas` subtrees are skipped here so they bake as independent canvases.
pub fn compute_canvas_layout(
    store: &SceneStore,
    canvas_entity: EntityId,
    res_x: f32,
    res_y: f32,
    out: &mut Vec<LaidOutNode>,
) {
    out.clear();
    if !is_node_active(store, canvas_entity) || !res_x.is_finite() || !res_y.is_finite() {
        return;
    }
    let root_rect = UiRectPx {
        x: 0.0,
        y: 0.0,
        w: res_x.max(1.0),
        h: res_y.max(1.0),
    };
    let mut visited = HashSet::new();
    visited.insert(canvas_entity);
    visit_node(
        store,
        canvas_entity,
        root_rect,
        root_rect,
        0,
        true,
        &mut visited,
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
    visited: &mut HashSet<EntityId>,
    out: &mut Vec<LaidOutNode>,
) {
    if out.len() >= MAX_NODES_PER_CANVAS {
        return;
    }

    let image_cid = first_enabled_component(store, entity_id, ComponentKind::Image);
    let text_cid = first_enabled_component(store, entity_id, ComponentKind::Text);
    let button_cid = first_enabled_component(store, entity_id, ComponentKind::Button);

    if !is_canvas_root || image_cid.is_some() || text_cid.is_some() || button_cid.is_some() {
        out.push(LaidOutNode {
            entity_id,
            rect,
            clip,
            image_cid,
            text_cid,
            button_cid,
        });
    }

    if depth >= MAX_UI_TREE_DEPTH || out.len() >= MAX_NODES_PER_CANVAS {
        return;
    }

    // Collect active direct children (skipping nested independent Canvas roots).
    let children: Vec<EntityId> = store
        .children_of(Some(entity_id))
        .iter()
        .copied()
        .filter(|&cid| {
            !visited.contains(&cid)
                && is_node_active(store, cid)
                && first_enabled_component(store, cid, ComponentKind::Canvas).is_none()
        })
        .collect();

    if children.is_empty() {
        return;
    }

    let child_clip = intersect_rect(clip, rect);
    if let Some(layout) = read_layout_spec(store, entity_id) {
        let pad_top = layout.padding[0];
        let pad_right = layout.padding[1];
        let pad_bottom = layout.padding[2];
        let pad_left = layout.padding[3];
        let inner = UiRectPx {
            x: rect.x + pad_left,
            y: rect.y + pad_top,
            w: (rect.w - pad_left - pad_right).max(0.0),
            h: (rect.h - pad_top - pad_bottom).max(0.0),
        };
        let count = children.len();
        let total_gap = layout.spacing * (count.saturating_sub(1) as f32);

        match layout.direction {
            LayoutDirection::Vertical => {
                let cell_h = ((inner.h - total_gap).max(0.0)) / (count as f32);
                for (idx, child_id) in children.into_iter().enumerate() {
                    if out.len() >= MAX_NODES_PER_CANVAS {
                        break;
                    }
                    if !visited.insert(child_id) {
                        continue;
                    }
                    let y = inner.y + (idx as f32) * (cell_h + layout.spacing);
                    let cell = UiRectPx {
                        x: inner.x,
                        y,
                        w: inner.w,
                        h: cell_h,
                    };
                    let child_rect = align_in_cell(cell, read_rect_spec(store, child_id), layout);
                    visit_node(
                        store,
                        child_id,
                        child_rect,
                        child_clip,
                        depth + 1,
                        false,
                        visited,
                        out,
                    );
                }
            }
            LayoutDirection::Horizontal => {
                let cell_w = ((inner.w - total_gap).max(0.0)) / (count as f32);
                for (idx, child_id) in children.into_iter().enumerate() {
                    if out.len() >= MAX_NODES_PER_CANVAS {
                        break;
                    }
                    if !visited.insert(child_id) {
                        continue;
                    }
                    let x = inner.x + (idx as f32) * (cell_w + layout.spacing);
                    let cell = UiRectPx {
                        x,
                        y: inner.y,
                        w: cell_w,
                        h: inner.h,
                    };
                    let child_rect = align_in_cell(cell, read_rect_spec(store, child_id), layout);
                    visit_node(
                        store,
                        child_id,
                        child_rect,
                        child_clip,
                        depth + 1,
                        false,
                        visited,
                        out,
                    );
                }
            }
        }
    } else {
        for child_id in children {
            if out.len() >= MAX_NODES_PER_CANVAS {
                break;
            }
            if !visited.insert(child_id) {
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
                visited,
                out,
            );
        }
    }
}

/// Apply cross-axis alignment inside a stack layout cell.
fn align_in_cell(cell: UiRectPx, rect_spec: RectSpec, layout: LayoutContainerSpec) -> UiRectPx {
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
