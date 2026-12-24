//! 3D ray → `Canvas` OBB → 2D UIX widget hit resolution and signed `EditSetField` commit publishing.
//!
//! Guarantees:
//! - Uses the same `ray_dash_canvas_uv` OBB math as Dash / Spatial Lens so visual boards and
//!   interactive regions match exactly.
//! - Respects `Canvas.interactable`, `Mask` `clip` bounds, and `InteractionBlock` ray-blocking
//!   in DFS draw order (top-most widget wins on overlap; nearest canvas wins along the ray).
//! - Publishes signed `EditSetField` commits with CAS `expected_hash` for `Button`, `Checkbox`,
//!   and `Slider` release commits via [`publish_world_ui_commit`].
//!
//! Non-guarantees:
//! - Occlusion by opaque world geometry (callers compare `hit.t` against world hit distance).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentId, EntityId, PropValue};
use anyhow::Result;

use crate::scene::SharedState;
use crate::spatial_lens::inspector_edit::publish_set_component_field;
use crate::spatial_lens::{ray_dash_canvas_uv, LaserCursorKind};
use crate::world_hit::Ray;

use super::bake::{BakedCanvas, WorldUiWidgetKind};
use super::interaction::WorldUiCommit;
use super::layout::UiRectPx;

/// Result of hitting a world-space UIX widget with a 3D laser / pointer ray (s-868).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldUiHit {
    pub canvas_entity_id: EntityId,
    pub entity_id: EntityId,
    pub component_id: ComponentId,
    pub rect: UiRectPx,
    pub kind: WorldUiWidgetKind,
    /// Nearest enclosing `ScrollRect` component ID (including self) for wheel routing.
    pub scroll_parent: Option<ComponentId>,
    pub t: f32,
    pub canvas_uv: [f32; 2],
}

impl WorldUiHit {
    /// Context-sensitive 3D laser tip cursor affordance for this hit.
    #[inline]
    pub const fn cursor_kind(&self) -> LaserCursorKind {
        self.kind.cursor_kind()
    }

    /// Non-zero stable binding ID for XR laser Stickiness / Press-Lock (`0` for non-sticky sinks).
    #[inline]
    pub fn sticky_binding(&self) -> u32 {
        match self.kind {
            WorldUiWidgetKind::Button { .. }
            | WorldUiWidgetKind::Checkbox { .. }
            | WorldUiWidgetKind::TextField { .. } => {
                let folded = (self.component_id as u32) ^ ((self.component_id >> 32) as u32);
                if folded == 0 {
                    1
                } else {
                    folded
                }
            }
            WorldUiWidgetKind::Slider { .. }
            | WorldUiWidgetKind::ScrollRect { .. }
            | WorldUiWidgetKind::InteractionBlock { .. }
            | WorldUiWidgetKind::ModalBackdrop { .. } => 0,
        }
    }

    /// Hit rectangle in `[x, y, w, h]` layout compatible with `HandLaserState` stickiness.
    #[inline]
    pub const fn rect_array(&self) -> [f32; 4] {
        [self.rect.x, self.rect.y, self.rect.w, self.rect.h]
    }
}

/// True when `local_sub` is allowed to interact with `canvas_entity_id` (s-888).
///
/// Regular World UI canvases (`effective_context_radial_owner == Ok(None)`) are interactable
/// by any user. Shared Context Radial canvases (`ContextRadialRoot`) are strictly owner-only:
/// non-owners (including `Privileged` users with a different `sub`) and missing/corrupt owner
/// scopes fail closed (`false`).
pub fn can_interact_with_canvas(
    scene: &alchemy_shared_sim::SceneStore,
    canvas_entity_id: EntityId,
    local_sub: Option<&str>,
) -> bool {
    match scene.effective_context_radial_owner(canvas_entity_id) {
        Ok(None) => true,
        Ok(Some(owner)) => local_sub.is_some_and(|sub| !sub.is_empty() && sub == owner),
        Err(_) => false,
    }
}

/// Find the nearest interactable UIX widget hit by `ray` across `canvases`.
///
/// Respects `Mask` clip rectangles (`clip.contains(u, v)`) and `InteractionBlock` ray-blocking
/// (top-most widget in DFS draw order wins, blocking widgets underneath).
#[cfg(test)]
pub fn pick_world_ui_widget(ray: Ray, canvases: &[BakedCanvas]) -> Option<WorldUiHit> {
    pick_world_ui_widget_filtered(ray, canvases, |_| true)
}

/// Find the nearest interactable UIX widget hit by `ray` across `canvases`, skipping foreign
/// `ContextRadialRoot` canvases via [`can_interact_with_canvas`] (s-888).
pub fn pick_world_ui_widget_for_user(
    ray: Ray,
    canvases: &[BakedCanvas],
    scene: &alchemy_shared_sim::SceneStore,
    local_sub: Option<&str>,
) -> Option<WorldUiHit> {
    pick_world_ui_widget_filtered(ray, canvases, |eid| {
        can_interact_with_canvas(scene, eid, local_sub)
    })
}

fn pick_world_ui_widget_filtered(
    ray: Ray,
    canvases: &[BakedCanvas],
    allow_canvas: impl Fn(EntityId) -> bool,
) -> Option<WorldUiHit> {
    let mut best: Option<WorldUiHit> = None;

    for canvas in canvases {
        if !canvas.has_valid_pose
            || !canvas.interactable
            || canvas.widgets.is_empty()
            || !allow_canvas(canvas.entity_id)
        {
            continue;
        }
        let Some((t, u, v)) = ray_dash_canvas_uv(ray, &canvas.header) else {
            continue;
        };
        if let Some(prev) = &best {
            if t >= prev.t {
                continue;
            }
        }
        if let Some(hit) = pick_widget_in_canvas(canvas, u, v, t) {
            best = Some(hit);
        }
    }

    best
}

/// Re-resolve a widget hit at a stickiness-adjusted canvas UV on a specific canvas.
pub fn pick_world_ui_widget_at_uv(
    canvases: &[BakedCanvas],
    canvas_entity_id: EntityId,
    uv: [f32; 2],
    t: f32,
) -> Option<WorldUiHit> {
    let canvas = canvases
        .iter()
        .find(|c| c.entity_id == canvas_entity_id && c.has_valid_pose && c.interactable)?;
    pick_widget_in_canvas(canvas, uv[0], uv[1], t)
}

/// Owner-aware variant that skips foreign `ContextRadialRoot` canvases via
/// [`can_interact_with_canvas`] (s-888), returning `(canvas_entity_id, t, [u, v])` even when
/// the ray lands on empty canvas margin (used by XR Stickiness / Press-Lock).
pub fn pick_nearest_world_ui_canvas_for_user(
    ray: Ray,
    canvases: &[BakedCanvas],
    scene: &alchemy_shared_sim::SceneStore,
    local_sub: Option<&str>,
) -> Option<(EntityId, f32, [f32; 2])> {
    pick_nearest_world_ui_canvas_filtered(ray, canvases, |eid| {
        can_interact_with_canvas(scene, eid, local_sub)
    })
}

fn pick_nearest_world_ui_canvas_filtered(
    ray: Ray,
    canvases: &[BakedCanvas],
    allow_canvas: impl Fn(EntityId) -> bool,
) -> Option<(EntityId, f32, [f32; 2])> {
    let mut best: Option<(EntityId, f32, [f32; 2])> = None;
    for canvas in canvases {
        if !canvas.has_valid_pose
            || !canvas.interactable
            || canvas.widgets.is_empty()
            || !allow_canvas(canvas.entity_id)
        {
            continue;
        }
        let Some((t, u, v)) = ray_dash_canvas_uv(ray, &canvas.header) else {
            continue;
        };
        if best.is_some_and(|(_, prev_t, _)| t >= prev_t) {
            continue;
        }
        best = Some((canvas.entity_id, t, [u, v]));
    }
    best
}

/// Owner-aware check for whether `canvas_entity_id` is present, pose-valid, interactable, and
/// allowed for `local_sub` (s-888).
#[inline]
pub fn has_interactable_canvas_for_user(
    canvases: &[BakedCanvas],
    canvas_entity_id: EntityId,
    scene: &alchemy_shared_sim::SceneStore,
    local_sub: Option<&str>,
) -> bool {
    canvases
        .iter()
        .any(|c| c.entity_id == canvas_entity_id && c.has_valid_pose && c.interactable)
        && can_interact_with_canvas(scene, canvas_entity_id, local_sub)
}

/// Intersect `ray` with a specific `Canvas` entity (for continuous drag UV tracking).
pub fn pick_world_ui_canvas_uv(
    ray: Ray,
    canvases: &[BakedCanvas],
    canvas_entity_id: EntityId,
) -> Option<(f32, [f32; 2])> {
    let canvas = canvases
        .iter()
        .find(|c| c.entity_id == canvas_entity_id && c.has_valid_pose && c.interactable)?;
    let (t, u, v) = ray_dash_canvas_uv(ray, &canvas.header)?;
    Some((t, [u, v]))
}

/// Look up `ScrollRect` geometry and config on `canvas_entity_id` for wheel scroll routing.
pub fn find_scroll_rect_on_canvas(
    canvases: &[BakedCanvas],
    canvas_entity_id: EntityId,
    scroll_cid: ComponentId,
) -> Option<(UiRectPx, bool, bool, f32, f32, f32)> {
    let canvas = canvases.iter().find(|c| c.entity_id == canvas_entity_id)?;
    canvas.widgets.iter().find_map(|w| {
        if w.component_id == scroll_cid {
            if let WorldUiWidgetKind::ScrollRect {
                horizontal,
                vertical,
                content_w,
                content_h,
                sensitivity,
            } = w.kind
            {
                return Some((
                    w.rect,
                    horizontal,
                    vertical,
                    content_w,
                    content_h,
                    sensitivity,
                ));
            }
        }
        None
    })
}

fn pick_widget_in_canvas(canvas: &BakedCanvas, u: f32, v: f32, t: f32) -> Option<WorldUiHit> {
    // Active ModalOverlay backdrop blocks all pointer/ray penetration to widgets beneath it (s-1119).
    let modal_floor = canvas
        .widgets
        .iter()
        .rposition(|w| matches!(w.kind, WorldUiWidgetKind::ModalBackdrop { .. }))
        .unwrap_or(0);
    // Top-most widget in DFS draw order (last wins).
    let mut matched = None;
    for w in &canvas.widgets[modal_floor..] {
        if !w.clip.contains(u, v) {
            continue;
        }
        let inside = match w.polar_arc {
            Some(arc) => arc.contains(u, v),
            None => w.rect.contains(u, v),
        };
        if inside {
            matched = Some(*w);
        }
    }
    matched.map(|w| WorldUiHit {
        canvas_entity_id: canvas.entity_id,
        entity_id: w.entity_id,
        component_id: w.component_id,
        rect: w.rect,
        kind: w.kind,
        scroll_parent: w.scroll_parent,
        t,
        canvas_uv: [u, v],
    })
}

/// Publish a signed `EditSetField` for a single discrete [`WorldUiCommit`] (`Button` / `Checkbox`
/// / `Slider` release).
pub fn publish_world_ui_commit(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    commit: &WorldUiCommit,
) -> Result<u64> {
    match commit {
        WorldUiCommit::ButtonPulse {
            entity_id,
            component_id,
            next_pulse,
            expected_hash,
        } => publish_set_component_field(
            shared,
            zenoh,
            *entity_id,
            *component_id,
            edit_field_id::UI_BUTTON_PULSE,
            PropValue::U32(*next_pulse),
            expected_hash.clone(),
        ),
        WorldUiCommit::CheckboxToggle {
            entity_id,
            component_id,
            next_checked,
            expected_hash,
        } => publish_set_component_field(
            shared,
            zenoh,
            *entity_id,
            *component_id,
            edit_field_id::CHECKBOX_CHECKED,
            PropValue::Bool(*next_checked),
            expected_hash.clone(),
        ),
        WorldUiCommit::SliderValue {
            entity_id,
            component_id,
            value,
            expected_hash,
        } => publish_set_component_field(
            shared,
            zenoh,
            *entity_id,
            *component_id,
            edit_field_id::SLIDER_VALUE,
            PropValue::F32(*value),
            expected_hash.clone(),
        ),
        WorldUiCommit::TextFieldValue {
            entity_id,
            component_id,
            text,
            expected_hash,
        } => publish_set_component_field(
            shared,
            zenoh,
            *entity_id,
            *component_id,
            edit_field_id::TEXT_FIELD_TEXT,
            PropValue::Bytes(text.as_bytes().to_vec()),
            expected_hash.clone(),
        ),
    }
}
