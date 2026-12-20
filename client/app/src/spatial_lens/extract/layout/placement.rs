//! Panel placement, live entity row lookup, selection scrub, and shared layout helpers.
//!
//! Guarantees: horizon-locked panel placement in front of eye/ray, live dense row lookup from
//! Curr snapshot, and allocation-free entity label emission.
//! Non-guarantees: 2-pane view assembly (see `view`).

use std::sync::Arc;

use glam::{Mat4, Vec3};

use super::super::super::frame_view::FrameViewPair;
use super::super::super::msdf::MSDF_ADVANCE_SCALE;
use super::super::state::SpatialLensState;
use crate::scene::{CameraLook, EntityPose};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::{Color as LayoutColor, Rect as LayoutRect};

pub(in super::super) const ROW_H: f32 = 26.0;
pub(super) const SEARCH_H: f32 = 26.0;
pub(super) const TITLE_H: f32 = 30.0;
pub(super) const BAR_H: f32 = 26.0;
pub(super) const TOOL_H: f32 = 28.0;
pub(super) const FOOTER_H: f32 = 30.0;
/// Preferred content margin from board edge (px).
pub(super) const PAD_MIN: f32 = 8.0;

/// Content pad ≥ shell inset so chrome/rows cannot sit outside shell fill if glow SCALE grows.
#[inline]
pub(in super::super) fn content_pad() -> f32 {
    PAD_MIN.max(super::super::super::glass::shell_board_inset_pad())
}

/// Resolve live dense row index for `entity_id` from Curr snapshot (S7).
pub fn row_id_for_entity(epoch: &EpochViewState, entity_id: u32) -> Option<u32> {
    let curr = epoch.snapshots.load_curr();
    curr.owner_scope
        .iter()
        .enumerate()
        .find(|&(idx, &eid)| {
            eid == entity_id
                && curr.readiness.get(idx).is_some_and(|m| {
                    !m.contains(alchemy_shared_sim::tape::ReadinessMask::TOMBSTONE)
                })
        })
        .map(|(idx, _)| idx as u32)
}

/// Clear Lens selection when the selected entity is no longer live in `frame.scene` (S7).
///
/// Returns `entity_id` of a dropped Inspector scrub so the caller can clear
/// [`crate::sync::pending_local_ops::PendingLocalGate`].
pub fn scrub_selected_entity(state: &mut SpatialLensState, frame: &FrameViewPair) -> Option<u32> {
    if let Some(eid) = state.selected_entity_id {
        if !frame.scene.is_live(eid) {
            state.selected_entity_id = None;
            state.reset_transient_ui();
        }
    }
    let drop_scrub = state.scrub.as_ref().is_some_and(|s| {
        state.selected_entity_id != Some(s.entity_id) || !frame.scene.is_live(s.entity_id)
    });
    if drop_scrub {
        state.scrub.take().map(|s| s.entity_id)
    } else {
        None
    }
}

/// Place the Spatial Lens board `distance_m` in front of an arbitrary `(origin, forward)` ray,
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] (S10).
///
/// Device-agnostic entry point shared by Desktop (`desktop_look_ray`) and OpenXR (`head_pos`, `head_forward`).
pub fn place_in_front_of_ray(
    state: &mut SpatialLensState,
    origin: Vec3,
    forward: Vec3,
    distance_m: f32,
) {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    let yaw = fwd.x.atan2(-fwd.z);
    let pos = origin + fwd * distance_m.max(0.4);
    // Local −Z = look forward; local +Z faces the user (matches Dash `head_orient`).
    let rot = crate::world_hit::horizon_locked_orient(fwd, yaw);
    state.world_matrix = Mat4::from_rotation_translation(rot, pos);
    // Snap places the board at working distance — reset hysteresis (x0104).
    state.lod_level = 0;
}

/// Place the Spatial Lens board `distance_m` in front of `(eye, look)`,
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] —
/// same contract as Desktop Dash plates.
#[allow(dead_code)] // P2-2: テスト専用 — prod uses place_in_front_of_ray
pub fn place_in_front_of_eye(
    state: &mut SpatialLensState,
    eye: EntityPose,
    look: CameraLook,
    distance_m: f32,
) {
    let yaw = look.yaw;
    let pitch = look.pitch.clamp(-1.54, 1.54);
    let mut forward = Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    )
    .normalize_or_zero();
    if forward.length_squared() < 1e-8 {
        forward = Vec3::NEG_Z;
    }
    let eye_pos = Vec3::new(eye.x, eye.y, eye.z);
    let pos = eye_pos + forward * distance_m.max(0.4);
    // Local −Z = look forward; local +Z faces the user (matches Dash `head_orient`).
    let rot = crate::world_hit::horizon_locked_orient(forward, yaw);
    state.world_matrix = Mat4::from_rotation_translation(rot, pos);
    // Snap places the board at working distance — reset hysteresis (x0104).
    state.lod_level = 0;
}

#[inline]
pub(in super::super) fn layout_color(c: super::super::super::glass::GlassColor) -> LayoutColor {
    LayoutColor::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
pub(in super::super) fn label_scale(size_px: f32) -> f32 {
    (size_px / 12.0).max(1.0)
}

/// Entity title: custom Name (shared `Arc` → no per-frame string alloc) or `Entity` + id.
///
/// `id_binding` is the hit binding for the fallback id number (e.g. the hierarchy row binding);
/// the name label itself is always decorative (`binding_id = 0`).
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn push_entity_label(
    view: &mut AdaptedViewBuilder<'_>,
    id_binding: u32,
    rect: [f32; 4],
    name: Option<&str>,
    entity_id: u32,
    color: LayoutColor,
    scale: f32,
) {
    let [x, y, w, h] = rect;
    match name.filter(|n| !n.is_empty()) {
        Some(n) => view.push_label_bound(
            0,
            LayoutRect::new(x, y, w, h),
            LabelText::Shared(Arc::from(n)),
            color,
            scale,
            Some(MSDF_ADVANCE_SCALE),
        ),
        None => {
            view.push_label_bound(
                0,
                LayoutRect::new(x, y, 44.0, h),
                LabelText::Static("Entity"),
                color,
                scale,
                Some(MSDF_ADVANCE_SCALE),
            );
            view.push_direct_number(
                id_binding,
                LayoutRect::new(x + 48.0, y, (w - 48.0).max(8.0), h),
                color,
                f64::from(entity_id),
                0,
            );
        }
    }
}
