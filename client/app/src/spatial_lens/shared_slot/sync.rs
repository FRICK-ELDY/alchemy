//! Shared `SceneInspector` Slot lookup, multi-Slot enumeration, `RootEntity` / `SelectedEntity`
//! sync helpers, world/stage pose resolution, and Grab arbitration (s-886 / s-887).
//!
//! Guarantees:
//! - Deterministic live `SceneInspector` Slot enumeration (`EntityId` ascending, capped at
//!   [`MAX_SHARED_INSPECTOR_SLOTS`]), skipping any Slot currently pending Despawn (`closing`).
//! - Zero-lag pose resolution via [`SharedState::canvas_display_pose`] (live Grab prediction +
//!   `pending_local` + `DisplayFrame`), sanitized fail-closed on non-finite TRS.
//! - Grab × SpatialLens hit arbitration that allows grabbing any live shared inspector's own
//!   driven `BoxCollider` while blocking unintended grabs of world objects behind panels.
//!
//! Non-guarantees:
//! - Concurrent same-field edit arbitration beyond existing SoftLease / CAS contracts.

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{ComponentKind, EntityId, PropValue, SceneStore};
use glam::{Mat4, Quat, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::extract::SpatialLensState;
use crate::sync::epoch_view::DisplayFrame;

/// Safety cap on concurrently rendered shared `SceneInspector` Slots per room (s-887).
pub const MAX_SHARED_INSPECTOR_SLOTS: usize = 8;

const DEFAULT_INSPECTOR_WIDTH_M: f32 = 1.52;
const DEFAULT_INSPECTOR_HEIGHT_M: f32 = 1.04;
const DEFAULT_INSPECTOR_RES_X: f32 = 760.0;
const DEFAULT_INSPECTOR_RES_Y: f32 = 520.0;

/// Resolved panel transform and dimensions for a shared `SceneInspector` Slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedInspectorSlotPose {
    pub world_matrix: Mat4,
    pub width_m: f32,
    pub height_m: f32,
    pub width_px: f32,
    pub height_px: f32,
}

/// True when the client has an active room edit session capable of spawning a shared
/// `SceneInspector` Slot. Offline / pre-login sessions return `false` and keep local Lens.
pub fn can_spawn_shared_inspector(shared: &SharedState) -> bool {
    shared.wire_cap().is_some()
        && shared.live_room_aead().is_some()
        && shared
            .intent_session
            .lock()
            .ok()
            .is_some_and(|g| g.is_some())
}

fn is_live_inspector_slot(scene: &SceneStore, entity_id: EntityId) -> bool {
    if !scene.is_live(entity_id) {
        return false;
    }
    if matches!(
        scene.property(entity_id, fid::NODE_ACTIVE),
        Some(PropValue::Bool(false))
    ) {
        return false;
    }
    scene
        .entity_components(entity_id)
        .any(|c| c.attached && c.enabled && c.kind == ComponentKind::SceneInspector)
}

/// Find a live, active, enabled `SceneInspector` Slot in `scene`.
///
/// Prefers `preferred` if still live and not equal to `closing`; otherwise picks the smallest
/// live `EntityId` with an enabled `SceneInspector` component (skipping `closing`).
#[cfg(test)]
pub fn find_live_scene_inspector_slot(
    scene: &SceneStore,
    preferred: Option<EntityId>,
    closing: Option<EntityId>,
) -> Option<EntityId> {
    if let Some(eid) = preferred {
        if closing != Some(eid) && is_live_inspector_slot(scene, eid) {
            return Some(eid);
        }
    }
    let mut best: Option<EntityId> = None;
    for &cid in scene.component_ids_of_kind(ComponentKind::SceneInspector) {
        let Some(comp) = scene.component(cid) else {
            continue;
        };
        if !comp.attached || !comp.enabled || closing == Some(comp.owner) {
            continue;
        }
        if !is_live_inspector_slot(scene, comp.owner) {
            continue;
        }
        best = Some(match best {
            Some(prev) => prev.min(comp.owner),
            None => comp.owner,
        });
    }
    best
}

/// Enumerate all live, active, enabled `SceneInspector` Slots in deterministic ascending
/// `EntityId` order, skipping any Slot listed in `closing` and capping at `max_slots` (s-887).
pub fn list_live_scene_inspector_slots(
    scene: &SceneStore,
    closing: &[EntityId],
    max_slots: usize,
) -> Vec<EntityId> {
    if max_slots == 0 {
        return Vec::new();
    }
    let mut ids: Vec<EntityId> = Vec::new();
    for &cid in scene.component_ids_of_kind(ComponentKind::SceneInspector) {
        let Some(comp) = scene.component(cid) else {
            continue;
        };
        if !comp.attached || !comp.enabled || closing.contains(&comp.owner) {
            continue;
        }
        if !is_live_inspector_slot(scene, comp.owner) {
            continue;
        }
        ids.push(comp.owner);
    }
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(max_slots);
    ids
}

/// Resolve the primary (smallest `ComponentId`) attached & enabled `SceneInspector` component
/// on `entity_id` (s-887).
pub fn resolve_scene_inspector_cid(scene: &SceneStore, entity_id: EntityId) -> Option<u64> {
    scene
        .entity_components(entity_id)
        .filter(|c| c.attached && c.enabled && c.kind == ComponentKind::SceneInspector)
        .map(|c| c.id)
        .min()
}

fn read_live_entity_ref_prop(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    entity_id: EntityId,
    cid: u64,
    field_id: u32,
) -> Option<EntityId> {
    let val = pending
        .component_field(entity_id, cid, field_id)
        .or_else(|| scene.component_property(cid, field_id));
    match val {
        Some(PropValue::EntityRef(eid)) if *eid != 0 && scene.is_live(*eid) => Some(*eid),
        _ => None,
    }
}

/// Read `(root_entity_id, selected_entity_id)` for a `SceneInspector` component (`pending`
/// overrides `scene`; non-live / `0` refs resolve to `None` · s-887).
pub fn read_scene_inspector_refs(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    entity_id: EntityId,
    cid: u64,
) -> (Option<EntityId>, Option<EntityId>) {
    (
        read_live_entity_ref_prop(
            scene,
            pending,
            entity_id,
            cid,
            fid::SCENE_INSPECTOR_ROOT_ENTITY,
        ),
        read_live_entity_ref_prop(
            scene,
            pending,
            entity_id,
            cid,
            fid::SCENE_INSPECTOR_SELECTED_ENTITY,
        ),
    )
}

fn resolve_primary_canvas_cid(scene: &SceneStore, entity_id: EntityId) -> Option<u64> {
    scene
        .entity_components(entity_id)
        .filter(|c| c.attached && c.enabled && c.kind == ComponentKind::Canvas)
        .map(|c| c.id)
        .min()
}

fn read_canvas_f32(
    scene: &SceneStore,
    canvas_cid: Option<u64>,
    field_id: u32,
    min: f32,
    max: f32,
    default: f32,
) -> f32 {
    let Some(cid) = canvas_cid else {
        return default;
    };
    match scene.component_property(cid, field_id) {
        Some(PropValue::F32(v)) if v.is_finite() => v.clamp(min, max),
        _ => default,
    }
}

/// Resolve the panel transform and physical/virtual dimensions for `entity_id` in the caller's
/// rendering/picking space (`Mat4::IDENTITY` on Desktop world space; `floor_model` on XR stage).
///
/// Any uniform/non-uniform scale from `space_transform` (such as XR `user_scale`) is folded into
/// `width_m` / `height_m` while keeping `world_matrix` rigid (unit scale) so GPU rendering and
/// CPU OBB/UV picking (`panel_obb` / `ray_panel_uv`) stay 1:1 aligned.
///
/// Returns `None` fail-closed when `entity_id` has no valid finite pose.
pub fn resolve_scene_inspector_slot_pose(
    scene: &SceneStore,
    shared: &SharedState,
    display: Option<&DisplayFrame>,
    entity_id: EntityId,
    space_transform: Mat4,
) -> Option<ResolvedInspectorSlotPose> {
    let pose = shared.canvas_display_pose(entity_id, display)?;
    let pos = Vec3::new(pose.x, pose.y, pose.z);
    if !pos.is_finite() {
        return None;
    }
    let rot = Quat::from_xyzw(pose.qx, pose.qy, pose.qz, pose.qw);
    let rot = if rot.is_finite() && rot.length_squared() > 1e-8 {
        rot.normalize()
    } else {
        Quat::IDENTITY
    };
    let sx = if pose.sx.is_finite() {
        pose.sx.abs().clamp(1e-3, 100.0)
    } else {
        1.0
    };
    let sy = if pose.sy.is_finite() {
        pose.sy.abs().clamp(1e-3, 100.0)
    } else {
        1.0
    };

    let canvas_cid = resolve_primary_canvas_cid(scene, entity_id);
    let base_w = read_canvas_f32(
        scene,
        canvas_cid,
        fid::UI_CANVAS_WIDTH_M,
        0.05,
        20.0,
        DEFAULT_INSPECTOR_WIDTH_M,
    );
    let base_h = read_canvas_f32(
        scene,
        canvas_cid,
        fid::UI_CANVAS_HEIGHT_M,
        0.05,
        20.0,
        DEFAULT_INSPECTOR_HEIGHT_M,
    );
    let width_px = read_canvas_f32(
        scene,
        canvas_cid,
        fid::UI_CANVAS_RES_X,
        64.0,
        4096.0,
        DEFAULT_INSPECTOR_RES_X,
    );
    let height_px = read_canvas_f32(
        scene,
        canvas_cid,
        fid::UI_CANVAS_RES_Y,
        64.0,
        4096.0,
        DEFAULT_INSPECTOR_RES_Y,
    );

    let world_mat = Mat4::from_rotation_translation(rot, pos);
    let composed = space_transform * world_mat;
    if !composed.is_finite() {
        return None;
    }
    let (space_scale, panel_rot, panel_pos) = composed.to_scale_rotation_translation();
    let space_sx = space_scale.x.abs();
    let space_sy = space_scale.y.abs();
    if !panel_pos.is_finite()
        || !panel_rot.is_finite()
        || panel_rot.length_squared() <= 1e-8
        || !space_sx.is_finite()
        || !space_sy.is_finite()
        || space_sx <= 1e-6
        || space_sy <= 1e-6
    {
        return None;
    }
    let panel_matrix = Mat4::from_rotation_translation(panel_rot.normalize(), panel_pos);
    let width_m = base_w * sx * space_sx;
    let height_m = base_h * sy * space_sy;
    if !width_m.is_finite() || !height_m.is_finite() || width_m <= 1e-6 || height_m <= 1e-6 {
        return None;
    }
    Some(ResolvedInspectorSlotPose {
        world_matrix: panel_matrix,
        width_m,
        height_m,
        width_px,
        height_px,
    })
}

/// True when active Spatial Lens scrubbing should suppress starting a new world Grab.
#[inline]
pub fn inspector_suppresses_grab(state: &SpatialLensState) -> bool {
    state.visible && (state.scrub.is_some() || state.scalar_scrub.is_some())
}

/// True when a candidate grabbable world hit `(hit_entity_id, hit_t)` is allowed to start a Grab
/// given the Spatial Lens panel hit distance `lens_hit_t` and bound `shared_slot_entity_id`.
///
/// - When the ray is not hitting the Lens panel (`lens_hit_t == None`), any world Grab is allowed.
/// - When the ray hits the Lens panel, grabbing the shared inspector's own Slot is allowed, and
///   grabbing an object strictly in front of the panel (`hit_t < lens_t`) is allowed; grabbing
///   world objects behind the panel (or any object through a local offline panel) is blocked.
#[inline]
#[cfg(test)]
pub fn inspector_allows_grab_hit(
    shared_slot_entity_id: Option<EntityId>,
    lens_hit_t: Option<f32>,
    hit_entity_id: EntityId,
    hit_t: f32,
) -> bool {
    match shared_slot_entity_id {
        Some(eid) => inspector_allows_grab_hit_multi(&[eid], lens_hit_t, hit_entity_id, hit_t),
        None => inspector_allows_grab_hit_multi(&[], lens_hit_t, hit_entity_id, hit_t),
    }
}

/// Multi-Slot variant of [`inspector_allows_grab_hit`] allowing Grab on any live shared
/// `SceneInspector` Slot while still blocking grabs of world objects behind panels (s-887).
#[inline]
pub fn inspector_allows_grab_hit_multi(
    slot_entity_ids: &[EntityId],
    lens_hit_t: Option<f32>,
    hit_entity_id: EntityId,
    hit_t: f32,
) -> bool {
    let Some(lens_t) = lens_hit_t else {
        return true;
    };
    if slot_entity_ids.contains(&hit_entity_id) {
        return true;
    }
    !slot_entity_ids.is_empty() && hit_t.is_finite() && lens_t.is_finite() && hit_t < lens_t
}
