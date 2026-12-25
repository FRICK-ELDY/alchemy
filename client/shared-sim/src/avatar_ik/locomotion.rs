//! Desktop / remote-presence procedural locomotion, upper-body sway, and gaze LookAt (s-1151).

use glam::{Quat, Vec3};

use super::math::{exp_smooth_alpha, safe_normalize, sanitize_quat};
use super::profile::HumanoidRigProfile;
use super::types::AvatarIkState;

const WALK_SPEED_THRESHOLD_MPS: f32 = 0.08;
const WALK_REF_SPEED_MPS: f32 = 1.6;
const MAX_STRIDE_LEN_M: f32 = 0.36;
const MAX_STEP_HEIGHT_M: f32 = 0.11;
const MAX_PELVIS_BOB_M: f32 = 0.035;
const MAX_PELVIS_SWAY_M: f32 = 0.025;
const MAX_ARM_SWING_M: f32 = 0.22;

/// Procedural locomotion targets in avatar-local space (facing `-Z`, `+Y` up, `+X` right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LocomotionFrame {
    pub pelvis_offset: Vec3,
    pub pelvis_sway_roll: f32,
    pub left_foot_local: Vec3,
    pub right_foot_local: Vec3,
    pub left_hand_local: Vec3,
    pub right_hand_local: Vec3,
    pub walk_weight: f32,
}

/// Advance procedural locomotion phase and compute foot / hand / pelvis offsets in avatar-local space.
#[must_use]
pub(crate) fn step_desktop_locomotion(
    profile: &HumanoidRigProfile,
    state: &mut AvatarIkState,
    world_delta: Vec3,
    inv_body_rot: Quat,
    dt: f32,
    grounded: bool,
) -> LocomotionFrame {
    let inst_vel = if dt > 1e-5 && world_delta.is_finite() {
        Vec3::new(world_delta.x / dt, 0.0, world_delta.z / dt)
    } else {
        Vec3::ZERO
    };
    let vel_alpha = exp_smooth_alpha(12.0, dt);
    state.smoothed_velocity = state.smoothed_velocity.lerp(inst_vel, vel_alpha);
    if !state.smoothed_velocity.is_finite() {
        state.smoothed_velocity = Vec3::ZERO;
    }

    let horiz_speed = Vec3::new(state.smoothed_velocity.x, 0.0, state.smoothed_velocity.z)
        .length()
        .min(6.0);
    let target_weight = if grounded && horiz_speed > WALK_SPEED_THRESHOLD_MPS {
        ((horiz_speed - WALK_SPEED_THRESHOLD_MPS) / 0.6).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let weight_alpha = exp_smooth_alpha(10.0, dt);
    state.walk_weight = state.walk_weight + (target_weight - state.walk_weight) * weight_alpha;
    if !state.walk_weight.is_finite() {
        state.walk_weight = 0.0;
    }

    let cycle_hz = (horiz_speed / WALK_REF_SPEED_MPS).clamp(0.0, 2.2) * 1.45;
    state.walk_phase =
        (state.walk_phase + cycle_hz * core::f32::consts::TAU * dt) % core::f32::consts::TAU;
    if !state.walk_phase.is_finite() {
        state.walk_phase = 0.0;
    }

    // Local travel direction on XZ plane (normalized, fallback to forward -Z).
    let local_vel = inv_body_rot * state.smoothed_velocity;
    let move_dir = safe_normalize(Vec3::new(local_vel.x, 0.0, local_vel.z), Vec3::NEG_Z);

    let w = state.walk_weight;
    let phase = state.walk_phase;
    let stride = (MAX_STRIDE_LEN_M * (horiz_speed / WALK_REF_SPEED_MPS).clamp(0.3, 1.25)) * w;
    let lift = MAX_STEP_HEIGHT_M * w;

    let l_sin = phase.sin();
    let r_sin = (phase + core::f32::consts::PI).sin();
    let l_lift = phase.cos().max(0.0) * lift;
    let r_lift = (phase + core::f32::consts::PI).cos().max(0.0) * lift;

    let foot_y = profile.foot_height;
    let hip_w = profile.hip_half_width;

    // Slight knee tuck when airborne.
    let air_lift = if grounded { 0.0 } else { 0.14 };

    let left_foot_local =
        Vec3::new(-hip_w, foot_y + l_lift + air_lift, 0.0) + move_dir * (l_sin * stride);
    let right_foot_local =
        Vec3::new(hip_w, foot_y + r_lift + air_lift * 0.7, 0.0) + move_dir * (r_sin * stride);

    // Pelvis vertical double-frequency bob + lateral sway.
    let bob = -(phase * 2.0).cos().abs() * MAX_PELVIS_BOB_M * w;
    let sway_x = phase.sin() * MAX_PELVIS_SWAY_M * w;
    let pelvis_offset = Vec3::new(sway_x, bob, 0.0);
    let pelvis_sway_roll = -phase.sin() * 0.04 * w;

    // Natural hanging arms with contralateral swing relative to legs.
    let sh_y = profile.hips_height + profile.spine_length - 0.04;
    let arm_hang_y =
        (sh_y - (profile.upper_arm_len + profile.lower_arm_len) * 0.86).max(foot_y + 0.1);
    let arm_x = profile.shoulder_half_width + 0.06;
    let arm_swing = MAX_ARM_SWING_M * w;

    let left_hand_local = Vec3::new(-arm_x, arm_hang_y, -0.04 + r_sin * arm_swing);
    let right_hand_local = Vec3::new(arm_x, arm_hang_y, -0.04 + l_sin * arm_swing);

    LocomotionFrame {
        pelvis_offset,
        pelvis_sway_roll,
        left_foot_local,
        right_foot_local,
        left_hand_local,
        right_hand_local,
        walk_weight: w,
    }
}

/// Compute clamped Head & Eye local LookAt rotations from an avatar-local gaze direction.
///
/// Returns `(head_look_rot, eye_look_rot)` as finite unit quaternions.
#[must_use]
pub(crate) fn compute_gaze_look_rotations(local_look_dir: Vec3) -> (Quat, Quat) {
    let dir = safe_normalize(local_look_dir, Vec3::NEG_Z);
    // Forward is -Z, right is +X, up is +Y.
    let yaw = dir.x.atan2(-dir.z).clamp(-1.05, 1.05);
    let horiz = (dir.x * dir.x + dir.z * dir.z).sqrt().max(1e-5);
    let pitch = dir.y.atan2(horiz).clamp(-0.75, 0.75);

    let head_yaw = yaw * 0.75;
    let head_pitch = pitch * 0.75;
    let eye_yaw = (yaw - head_yaw).clamp(-0.35, 0.35);
    let eye_pitch = (pitch - head_pitch).clamp(-0.25, 0.25);

    let head_rot =
        sanitize_quat(Quat::from_rotation_y(-head_yaw) * Quat::from_rotation_x(head_pitch));
    let eye_rot = sanitize_quat(Quat::from_rotation_y(-eye_yaw) * Quat::from_rotation_x(eye_pitch));
    (head_rot, eye_rot)
}
