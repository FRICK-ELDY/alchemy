//! Bimanual world-grab item scale, empty-hand user self-scale, and scale release commits
//! (s-697 / s-698).
//!
//! Guarantees: deterministic uniform scale clamping within Gizmo min/max bounds and finite
//! fallbacks for degenerate hand distances.
//! Non-guarantees: per-frame ray picking or grip hysteresis (see [`super::hold`]).

use glam::{Mat4, Quat, Vec3};

use crate::context_radial::HandSide;
use crate::spatial_lens::SpatialLensCommand;

use super::hold::HeldGrabState;

/// Minimum hand separation to start XR world-grab bimanual Scale (same floor as Gizmo · s-697).
pub(in crate::surface::xr::core) const XR_BIMANUAL_MIN_HAND_DIST: f32 = 0.03;

pub(in crate::surface::xr::core) fn opposite_hand(hand: HandSide) -> HandSide {
    match hand {
        HandSide::Left => HandSide::Right,
        HandSide::Right => HandSide::Left,
    }
}

/// True when both grips are held and the opposite hand hits the same grabbable (s-697).
pub fn xr_bimanual_grab_scale_active(
    held_entity: u32,
    both_grips: bool,
    opposite_hit_entity: Option<u32>,
) -> bool {
    both_grips && opposite_hit_entity == Some(held_entity) && held_entity != 0
}

/// Update bimanual Scale latch: arm on same-entity opposite hit; hold while both grips
/// (tolerate brief ray misses); clear start distance when unlatched (s-697).
pub fn xr_bimanual_latch_update(
    latched: bool,
    both_grips: bool,
    held_entity: u32,
    opposite_hit: Option<u32>,
) -> (bool, bool) {
    let keep = both_grips && (latched || opposite_hit == Some(held_entity));
    if keep {
        let next = latched || opposite_hit == Some(held_entity);
        (next, false)
    } else {
        (false, true)
    }
}

/// Uniform Scale from hand-distance ratio while both hands grab the same entity (s-697).
///
/// `current_dist / start_dist` grows/shrinks `base_scale`, clamped to
/// [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]..[`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`] with shared mul
/// so axis ratios stay uniform.
pub fn xr_bimanual_uniform_scale_from_hand_dist(
    base_scale: [f32; 3],
    start_dist: f32,
    current_dist: f32,
) -> [f32; 3] {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !start_dist.is_finite()
        || !current_dist.is_finite()
        || start_dist < XR_BIMANUAL_MIN_HAND_DIST
        || current_dist <= 0.0
        || !base_scale.iter().all(|v| v.is_finite() && *v > 0.0)
    {
        return base_scale;
    }
    let mut mul = (current_dist / start_dist).clamp(0.05, 20.0);
    let max_mul = base_scale
        .iter()
        .map(|v| GIZMO_SCALE_MAX / v)
        .fold(f32::INFINITY, f32::min);
    let min_mul = base_scale
        .iter()
        .map(|v| GIZMO_SCALE_MIN / v)
        .fold(f32::NEG_INFINITY, f32::max);
    if min_mul > max_mul {
        return base_scale;
    }
    mul = mul.clamp(min_mul, max_mul);
    let out = [
        base_scale[0] * mul,
        base_scale[1] * mul,
        base_scale[2] * mul,
    ];
    if out.iter().all(|v| v.is_finite() && *v > 0.0) {
        out
    } else {
        base_scale
    }
}

/// True when Context Scale mode may drive empty-hand UserRoot self scale (s-698).
/// Object Grab (`held_grab`) wins: s-697 bimanual object Scale takes priority.
#[inline]
pub fn xr_user_scale_gate(scale_mode: bool, held_grab_active: bool, both_grips: bool) -> bool {
    scale_mode && !held_grab_active && both_grips
}

/// Client-local UserRoot uniform from hand-distance ratio (s-698 · Resonite-style).
///
/// Same distance floor / mul clamp family as [`xr_bimanual_uniform_scale_from_hand_dist`],
/// but a single scalar clamped to [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]..[`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`].
pub fn xr_user_scale_uniform_from_hand_dist(
    base_uniform: f32,
    start_dist: f32,
    current_dist: f32,
) -> f32 {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !base_uniform.is_finite()
        || base_uniform <= 0.0
        || !start_dist.is_finite()
        || !current_dist.is_finite()
        || start_dist < XR_BIMANUAL_MIN_HAND_DIST
        || current_dist <= 0.0
    {
        return base_uniform.clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX);
    }
    let mul = (current_dist / start_dist).clamp(0.05, 20.0);
    (base_uniform * mul).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX)
}

/// World→stage floor model with client-local user scale (s-698).
///
/// `user_scale > 1` (user larger) compresses world into stage so the environment
/// appears smaller; physical hand motion maps to larger world deltas via inverse.
pub fn xr_floor_model_from_user_root(user_root_xyz: Vec3, view_yaw: f32, user_scale: f32) -> Mat4 {
    let yaw_q = Quat::from_rotation_y(view_yaw);
    let s = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    };
    let inv_s = 1.0 / s;
    Mat4::from_scale_rotation_translation(
        Vec3::splat(inv_s),
        yaw_q,
        yaw_q * (-user_root_xyz) * inv_s,
    )
}

/// Build `SCALE_*` commit entries for XR Grab release (mirrors Desktop s-696).
pub(in crate::surface::xr::core) fn xr_grab_release_scale_commit_entries(
    start_scale: [f64; 3],
    current_scale: [f32; 3],
) -> Vec<(u32, f64, f64)> {
    use alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS;
    [
        alchemy_protocol::edit_field_id::SCALE_X,
        alchemy_protocol::edit_field_id::SCALE_Y,
        alchemy_protocol::edit_field_id::SCALE_Z,
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(axis, field_id)| {
        let before = start_scale[axis];
        let after = f64::from(current_scale[axis]);
        if !before.is_finite()
            || !after.is_finite()
            || before <= 0.0
            || after <= 0.0
            || (after - before).abs() <= f64::from(GIZMO_SCALE_COMMIT_EPS)
        {
            None
        } else {
            Some((field_id, before, after))
        }
    })
    .collect()
}

/// Scale-only [`SpatialLensCommand::CommitGizmoEntries`] for XR Grab release (s-697).
pub(in crate::surface::xr::core) fn xr_grab_release_scale_command(
    held: &HeldGrabState,
) -> Option<SpatialLensCommand> {
    let entries = xr_grab_release_scale_commit_entries(held.start_scale, held.current_scale);
    if entries.is_empty() {
        return None;
    }
    let before_scale = [
        held.start_scale[0] as f32,
        held.start_scale[1] as f32,
        held.start_scale[2] as f32,
    ];
    let rot = [
        held.world_rot.x,
        held.world_rot.y,
        held.world_rot.z,
        held.world_rot.w,
    ];
    let pos = [held.start_xyz[0], held.start_xyz[1], held.start_xyz[2]];
    Some(SpatialLensCommand::CommitGizmoEntries(vec![
        alchemy_client_core::gizmo::GizmoCommitEntry {
            entity_id: held.entity_id,
            before: alchemy_client_core::gizmo::GizmoTargetPose {
                entity_id: held.entity_id,
                pos,
                rot,
                scale: before_scale,
            },
            after: alchemy_client_core::gizmo::GizmoTargetPose {
                entity_id: held.entity_id,
                pos,
                rot,
                scale: held.current_scale,
            },
            pos_dirty: false,
            rot_dirty: false,
            scale_dirty: true,
        },
    ]))
}
