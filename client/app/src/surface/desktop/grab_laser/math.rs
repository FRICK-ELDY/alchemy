//! Pure transform math for Desktop Grab distance, uniform/self scale, and mouse rotation.
//!
//! Guarantees: finite, range-clamped transform calculations for held objects and user scale.
//! Non-guarantees: Scene Store edit publication or prediction state updates.

use crate::scene::{CameraLook, EntityPose};
use crate::world_hit::{desktop_look_orient, MAX_HIT_DISTANCE};

use crate::surface::desktop::{
    DESKTOP_GRAB_ROT_SENS, DESKTOP_GRAB_SCALE_SCROLL_LOG_STEP, DESKTOP_GRAB_SCROLL_LOG_STEP,
    DESKTOP_MIN_GRAB_DISTANCE, DESKTOP_USER_SCALE_SCROLL_LOG_STEP,
};

/// Camera-local offset of `display` from `eye` under current Desktop look (#307).
pub(in crate::surface::desktop) fn desktop_grab_local_offset(
    eye: EntityPose,
    look: CameraLook,
    display: EntityPose,
) -> [f32; 3] {
    let world = glam::Vec3::new(display.x - eye.x, display.y - eye.y, display.z - eye.z);
    let local = desktop_look_orient(look).inverse() * world;
    [local.x, local.y, local.z]
}

/// World-space Grab aim from eye + camera-local attach (#307). Host hold = aim + offset.
pub(in crate::surface::desktop) fn desktop_grab_world_aim(
    eye: EntityPose,
    look: CameraLook,
    local: [f32; 3],
) -> [f32; 3] {
    let world = desktop_look_orient(look) * glam::Vec3::from_array(local);
    [eye.x + world.x, eye.y + world.y, eye.z + world.z]
}

/// Scales camera-local Grab offset exponentially on mouse wheel scroll (#562).
/// Negative scroll (`< 0`) pulls closer; positive scroll (`> 0`) pushes farther.
pub(in crate::surface::desktop) fn adjust_desktop_grab_local_distance(
    local: [f32; 3],
    scroll_steps: f32,
) -> [f32; 3] {
    if !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return local;
    }
    let v = glam::Vec3::from_array(local);
    let len = v.length();
    let dir = if len.is_finite() && len > 1e-4 {
        v / len
    } else {
        glam::Vec3::NEG_Z
    };
    let base = if len.is_finite() {
        len.clamp(DESKTOP_MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE)
    } else {
        DESKTOP_MIN_GRAB_DISTANCE
    };
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let next_len = (base * (steps_clamped * DESKTOP_GRAB_SCROLL_LOG_STEP).exp())
        .clamp(DESKTOP_MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE);
    let out = dir * next_len;
    if out.is_finite() {
        out.to_array()
    } else {
        local
    }
}

/// Build `SCALE_{X,Y,Z}` `(field_id, before, after)` entries for Grab-release Commit (s-696).
pub(in crate::surface::desktop) fn grab_release_scale_commit_entries(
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

/// Client-local UserRoot uniform on Ctrl+wheel (s-699).
///
/// Positive scroll grows; negative shrinks. Clamped to [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]
/// .. [`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`] (same floor as XR empty-hand self Scale · s-698).
pub(in crate::surface::desktop) fn adjust_desktop_user_scale_uniform(
    uniform: f32,
    scroll_steps: f32,
) -> f32 {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !uniform.is_finite() || uniform <= 0.0 || !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return uniform.clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX);
    }
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let mul = (steps_clamped * DESKTOP_USER_SCALE_SCROLL_LOG_STEP).exp();
    (uniform * mul).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX)
}

/// Uniform Scale adjust on Shift+wheel while Grabbing (s-696).
///
/// Positive scroll grows; negative shrinks. Clamped to [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]
/// .. [`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`] (same as 3D Gizmo / host edit).
pub(in crate::surface::desktop) fn adjust_desktop_grab_uniform_scale(
    scale: [f32; 3],
    scroll_steps: f32,
) -> [f32; 3] {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return scale;
    }
    if !scale.iter().all(|v| v.is_finite() && *v > 0.0) {
        return scale;
    }
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let mut mul = (steps_clamped * DESKTOP_GRAB_SCALE_SCROLL_LOG_STEP).exp();
    // Keep axis ratios via a shared multiplier clamped so every axis stays in range.
    let max_mul = scale
        .iter()
        .map(|v| GIZMO_SCALE_MAX / v)
        .fold(f32::INFINITY, f32::min);
    let min_mul = scale
        .iter()
        .map(|v| GIZMO_SCALE_MIN / v)
        .fold(f32::NEG_INFINITY, f32::max);
    if min_mul > max_mul {
        return scale;
    }
    mul = mul.clamp(min_mul, max_mul);
    let out = [scale[0] * mul, scale[1] * mul, scale[2] * mul];
    if out.iter().all(|v| v.is_finite() && *v > 0.0) {
        out
    } else {
        scale
    }
}

/// Sanitizes a Desktop Grab world quaternion (finite & unit-normalized; identity fallback).
pub(in crate::surface::desktop) fn sanitize_desktop_grab_rot(rot: [f32; 4]) -> [f32; 4] {
    let q = glam::Quat::from_array(rot);
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize().to_array()
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Rotates a Desktop-held object quaternion from mouse delta while holding `E` (#562).
///
/// - Horizontal delta (`dx > 0`, mouse right): rotate front face right (`+Y` world yaw).
/// - Vertical delta (`dy > 0`, mouse down): rotate front face down around camera right axis.
pub(in crate::surface::desktop) fn apply_desktop_grab_mouse_rotate(
    world_rot: [f32; 4],
    look: CameraLook,
    dx: f64,
    dy: f64,
) -> [f32; 4] {
    if !dx.is_finite() || !dy.is_finite() {
        return world_rot;
    }
    let current = {
        let q = glam::Quat::from_array(world_rot);
        if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            glam::Quat::IDENTITY
        }
    };
    let yaw = glam::Quat::from_rotation_y((dx as f32) * DESKTOP_GRAB_ROT_SENS);
    let cam_right = (desktop_look_orient(look) * glam::Vec3::X).normalize_or_zero();
    let pitch = if cam_right.length_squared() > 1e-6 {
        glam::Quat::from_axis_angle(cam_right, (dy as f32) * DESKTOP_GRAB_ROT_SENS)
    } else {
        glam::Quat::IDENTITY
    };
    let next = (yaw * pitch * current).normalize();
    if next.is_finite() {
        next.to_array()
    } else {
        current.to_array()
    }
}
