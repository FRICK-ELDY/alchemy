//! Projection-level `Canvas` → `BoxCollider` Drive resolution (s-884).
//!
//! Guarantees:
//! - When an enabled, live `Canvas` references a live, enabled `BoxCollider` via
//!   `UI_CANVAS_COLLIDER` within the same entity or the same enclosing `ObjectRoot` scope,
//!   projection resolves effective `Offset = [0.0, 0.0, 0.0]` and
//!   `Size = [width_m * 0.5, height_m * 0.5, UI_CANVAS_DRIVEN_COLLIDER_HALF_Z]` without
//!   mutating CRDT fields.
//! - Fails closed (`None` / undriven) on unset (`0`), missing, detached, disabled, non-live,
//!   non-`BoxCollider` targets (e.g. `SphereCollider`), cross-`ObjectRoot` targets, or
//!   out-of-range `Canvas` dimensions.
//! - Deterministic tie-breaking: when multiple valid `Canvas` components reference the same
//!   `BoxCollider`, the smallest `ComponentId` wins (via `components_of_kind` ascending order).
//!
//! Non-guarantees:
//! - General-purpose arbitrary field drive / value-copy links.

use alchemy_protocol::edit_field_id;

use super::super::registry::{
    ComponentKind, UI_CANVAS_DEFAULT_HEIGHT_M, UI_CANVAS_DEFAULT_WIDTH_M,
};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId, PropValue};
use super::body_scope::entity_enclosing_object_root;

/// Thin Z half-extent (meters) applied to a `BoxCollider` driven by a `Canvas` (s-884).
pub const UI_CANVAS_DRIVEN_COLLIDER_HALF_Z: f32 = 0.01;

/// Effective `BoxCollider` projection overrides computed from a driving `Canvas` (s-884).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrivenBoxCollider {
    /// Driving `Canvas` component ID.
    pub driver_canvas_id: ComponentId,
    /// Effective local half-extents `[width_m * 0.5, height_m * 0.5, UI_CANVAS_DRIVEN_COLLIDER_HALF_Z]`.
    pub half_extents: [f32; 3],
    /// Effective local center offset (always `[0.0, 0.0, 0.0]`).
    pub offset: [f32; 3],
}

fn canvas_dimension_or_default(value: Option<&PropValue>, default: f32) -> Option<f32> {
    match value {
        Some(PropValue::F32(m)) if m.is_finite() && (0.05..=20.0).contains(m) => Some(*m),
        None => (default.is_finite() && (0.05..=20.0).contains(&default)).then_some(default),
        Some(_) => None,
    }
}

fn canvas_width_height_m(store: &SceneStore, canvas_id: ComponentId) -> Option<(f32, f32)> {
    let w = canvas_dimension_or_default(
        store.component_property(canvas_id, edit_field_id::UI_CANVAS_WIDTH_M),
        UI_CANVAS_DEFAULT_WIDTH_M,
    )?;
    let h = canvas_dimension_or_default(
        store.component_property(canvas_id, edit_field_id::UI_CANVAS_HEIGHT_M),
        UI_CANVAS_DEFAULT_HEIGHT_M,
    )?;
    Some((w, h))
}

fn same_canvas_drive_scope(
    store: &SceneStore,
    canvas_owner: EntityId,
    collider_owner: EntityId,
) -> bool {
    if canvas_owner == collider_owner {
        return true;
    }
    match (
        entity_enclosing_object_root(store, canvas_owner),
        entity_enclosing_object_root(store, collider_owner),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Resolve the `BoxCollider` component currently driven by `canvas_id`, if any (fail-closed · s-884).
///
/// Consistent with [`resolve_canvas_driven_box_collider`]: when multiple valid `Canvas` components
/// reference the same `BoxCollider`, only the winning driver (smallest `ComponentId`) returns
/// `Some(target_cid)`.
pub fn canvas_driven_target_collider_id(
    store: &SceneStore,
    canvas_id: ComponentId,
) -> Option<ComponentId> {
    if canvas_id == 0 {
        return None;
    }
    let canvas_rec = store.component(canvas_id)?;
    if !(canvas_rec.attached
        && canvas_rec.enabled
        && store.is_live(canvas_rec.owner)
        && canvas_rec.kind == ComponentKind::Canvas)
    {
        return None;
    }
    let Some(PropValue::ComponentRef(target_cid)) =
        store.component_property(canvas_id, edit_field_id::UI_CANVAS_COLLIDER)
    else {
        return None;
    };
    if *target_cid == 0 {
        return None;
    }
    let driven = resolve_canvas_driven_box_collider(store, *target_cid)?;
    (driven.driver_canvas_id == canvas_id).then_some(*target_cid)
}

/// Resolve `Canvas`-driven `Offset` / `Size` overrides for `collider_id` (fail-closed · s-884).
///
/// Returns `Some(DrivenBoxCollider)` iff `collider_id` is a live, enabled `BoxCollider` referenced
/// by at least one live, enabled `Canvas` within the same entity or enclosing `ObjectRoot` scope.
pub fn resolve_canvas_driven_box_collider(
    store: &SceneStore,
    collider_id: ComponentId,
) -> Option<DrivenBoxCollider> {
    if collider_id == 0 {
        return None;
    }
    let target_rec = store.component(collider_id)?;
    if !(target_rec.attached
        && target_rec.enabled
        && store.is_live(target_rec.owner)
        && target_rec.kind == ComponentKind::BoxCollider)
    {
        return None;
    }
    for canvas_rec in store.components_of_kind(ComponentKind::Canvas) {
        if !(canvas_rec.attached && canvas_rec.enabled && store.is_live(canvas_rec.owner)) {
            continue;
        }
        let Some(PropValue::ComponentRef(ref_cid)) =
            store.component_property(canvas_rec.id, edit_field_id::UI_CANVAS_COLLIDER)
        else {
            continue;
        };
        if *ref_cid != collider_id {
            continue;
        }
        if !same_canvas_drive_scope(store, canvas_rec.owner, target_rec.owner) {
            continue;
        }
        let Some((width_m, height_m)) = canvas_width_height_m(store, canvas_rec.id) else {
            continue;
        };
        return Some(DrivenBoxCollider {
            driver_canvas_id: canvas_rec.id,
            half_extents: [
                width_m * 0.5,
                height_m * 0.5,
                UI_CANVAS_DRIVEN_COLLIDER_HALF_Z,
            ],
            offset: [0.0, 0.0, 0.0],
        });
    }
    None
}

/// True iff `(component_id, field_id)` is a `BoxCollider` `Size` or `Offset` field currently
/// driven by an active `Canvas` (SSoT shared by host edit rejection and Inspector lock UI · s-884).
#[inline]
pub fn is_box_collider_field_driven(
    store: &SceneStore,
    component_id: ComponentId,
    field_id: u32,
) -> bool {
    matches!(
        field_id,
        edit_field_id::BOX_COLLIDER_SIZE | edit_field_id::BOX_COLLIDER_OFFSET
    ) && resolve_canvas_driven_box_collider(store, component_id).is_some()
}
