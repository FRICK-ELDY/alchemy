//! Unified World UI × Grab input arbitration and self-occlusion rules shared across
//! Desktop and OpenXR surfaces (s-885).
//!
//! Guarantees:
//! - While a world Grab is active (`held_grab_active == true`), World UI interaction
//!   (hover, click, drag, scroll) is suppressed so accidental widget activation cannot
//!   occur while moving or rotating a `Canvas` + `BoxCollider` + `Grabbable` panel.
//! - While a World UI continuous drag (`Slider` / `ScrollRect`) is active, new world
//!   Grab initiation is suppressed so dragging a widget does not unexpectedly steal
//!   pointer control into a Grab.
//! - A `BoxCollider` actively driven by an enabled `Canvas` on `canvas_entity_id`
//!   (verified via `canvas_driven_target_collider_id`) never self-occludes that `Canvas`
//!   even when its thin Z half-extent (or Desktop pick pad / Z scale) sits in front of
//!   the `Canvas` OBB.
//! - Any other opaque world hit closer than `ui_hit_t` — including an undriven
//!   `BoxCollider` on the same entity or enclosing `ObjectRoot` — occludes the `Canvas`
//!   fail-closed.
//!
//! Non-guarantees:
//! - Multi-user simultaneous Grab arbitration (handled by existing host SoftLease / Grab).

use alchemy_shared_sim::{
    canvas_driven_target_collider_id, entity_enclosing_body_or_object_root, ComponentKind,
    EntityId, SceneStore,
};

/// Surface-agnostic gate inputs deciding whether World UI pointer interaction is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldUiGateInput {
    /// True when the surface currently owns user input (Desktop `owns_input` / XR active).
    pub owns_input: bool,
    /// True when the system Dash menu is open.
    pub dash_open: bool,
    /// True when the Context Radial menu is open.
    pub context_radial_open: bool,
    /// True when the surface pointer can aim at world space (Desktop `look_captured` / XR `true`).
    pub pointer_available: bool,
    /// True when a higher-priority personal UI surface (Dash target / Spatial Lens / Keyboard /
    /// Gizmo / Spatial Lens `[Pick]` reference-bind mode) currently owns the ray or pointer.
    pub higher_priority_ui_active: bool,
    /// True while a world Grab is held on this surface (or releasing this frame before world hits
    /// are refreshed).
    pub held_grab_active: bool,
}

/// True when World UI hover / click / drag interaction is allowed this frame (s-885).
///
/// Enforces mutual exclusion with active world Grab: holding a Grab always suppresses
/// World UI interaction so moving or rotating a panel never triggers buttons or sliders.
#[inline]
pub const fn world_ui_allows_interaction(input: WorldUiGateInput) -> bool {
    input.owns_input
        && !input.dash_open
        && !input.context_radial_open
        && input.pointer_available
        && !input.higher_priority_ui_active
        && !input.held_grab_active
}

/// True when new world Grab initiation must be suppressed because a World UI continuous
/// drag (`Slider` or `ScrollRect`) currently owns pointer input (s-885).
#[inline]
pub const fn grab_suppressed_by_world_ui(world_ui_dragging: bool) -> bool {
    world_ui_dragging
}

/// True when `world_hit_entity` is the grab target whose `BoxCollider` is actively driven
/// by an enabled `Canvas` on `canvas_entity_id` (s-885, fail-closed).
///
/// Undriven colliders (even on the same entity or enclosing `ObjectRoot`) return `false` so
/// opaque shells / walls / sibling parts in front of a `Canvas` still occlude it.
pub fn world_hit_is_same_canvas_panel(
    scene: &SceneStore,
    canvas_entity_id: EntityId,
    world_hit_entity: EntityId,
) -> bool {
    if world_hit_entity == 0 || canvas_entity_id == 0 {
        return false;
    }
    let Some(canvas_cid) = scene
        .entity_component_ids(canvas_entity_id)
        .iter()
        .copied()
        .find(|&cid| {
            scene
                .component(cid)
                .is_some_and(|c| c.attached && c.enabled && c.kind == ComponentKind::Canvas)
        })
    else {
        return false;
    };
    let Some(driven_collider_cid) = canvas_driven_target_collider_id(scene, canvas_cid) else {
        return false;
    };
    let Some(collider_owner) = scene.component(driven_collider_cid).map(|c| c.owner) else {
        return false;
    };
    let grab_target =
        entity_enclosing_body_or_object_root(scene, collider_owner).unwrap_or(collider_owner);
    grab_target == world_hit_entity
}

/// True when a 3D world hit occludes a World UI `Canvas` hit at distance `ui_hit_t` (s-885).
///
/// - No world hit or `ui_hit_t <= world_hit_t` → not occluded (`false`).
/// - World hit is the panel's own `Canvas`-driven grab collider (verified via
///   [`world_hit_is_same_canvas_panel`]) → self-occlusion ignored (`false`) so UI widgets on a
///   `Canvas` + driven `BoxCollider` + `Grabbable` panel remain clickable.
/// - Any other world hit closer than `ui_hit_t` → occluded (`true`).
pub fn world_ui_occluded_by_world_hit(
    scene: &SceneStore,
    canvas_entity_id: EntityId,
    ui_hit_t: f32,
    world_hit_entity: Option<EntityId>,
    world_hit_t: Option<f32>,
) -> bool {
    let Some(wt) = world_hit_t else {
        return false;
    };
    if !ui_hit_t.is_finite() || !wt.is_finite() {
        return true;
    }
    if ui_hit_t <= wt {
        return false;
    }
    if let Some(hit_eid) = world_hit_entity {
        if world_hit_is_same_canvas_panel(scene, canvas_entity_id, hit_eid) {
            return false;
        }
    }
    true
}
