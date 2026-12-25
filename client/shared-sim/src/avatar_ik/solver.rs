//! Main Humanoid IK solver: Desktop, VR 3-Point, and VR Full-Body (6..11-point) (s-1151).

use glam::{Quat, Vec3};

use super::limbs::{solve_arms, solve_legs, LimbSolveContext};
use super::locomotion::{compute_gaze_look_rotations, step_desktop_locomotion};
use super::math::{
    exp_smooth_alpha, safe_normalize, safe_rotation_arc, sanitize_quat, wrap_angle_delta,
    yaw_from_forward,
};
use super::profile::{HumanoidRigProfile, IkCalibration, MAX_AVATAR_SCALE, MIN_AVATAR_SCALE};
use super::types::{
    AvatarIkState, HumanoidPoseSoA, IkBone, IkInput, IkMode, IkPoseTarget, IkSafetyConfig,
    IkScratch, IkSolveOutcome, HUMANOID_BONE_COUNT,
};

#[inline]
fn is_vec3_safe(v: Vec3, max_abs: f32) -> bool {
    v.is_finite() && v.x.abs() <= max_abs && v.y.abs() <= max_abs && v.z.abs() <= max_abs
}

#[inline]
fn sanitize_opt_target(t: Option<IkPoseTarget>, max_abs: f32) -> Option<IkPoseTarget> {
    let t = t?;
    if !is_vec3_safe(t.position, max_abs) {
        return None;
    }
    Some(IkPoseTarget {
        position: t.position,
        rotation: sanitize_quat(t.rotation),
    })
}

/// Evaluate a 55-bone Humanoid IK pose into caller-owned `out_pose` using reusable `scratch`
/// with zero heap allocations.
///
/// Guarantees:
/// - Every quaternion in `out_pose.local_rotations` is finite and normalized.
/// - `out_pose.hips_local_pos` is finite.
/// - Iteration count never exceeds `config.effective_max_iterations()`.
/// - Invalid / non-finite / out-of-range inputs return [`IkSolveOutcome::QuarantinedFallback`]
///   and preserve the last valid pose fail-closed.
#[allow(clippy::too_many_arguments)]
pub fn solve_humanoid_ik(
    profile: &HumanoidRigProfile,
    calibration: &IkCalibration,
    input: &IkInput,
    config: &IkSafetyConfig,
    dt: f32,
    state: &mut AvatarIkState,
    scratch: &mut IkScratch,
    out_pose: &mut HumanoidPoseSoA,
) -> IkSolveOutcome {
    let max_abs = config.effective_max_abs_coord();
    let max_iters = config.effective_max_iterations();

    // 1. Fail-closed input quarantine.
    if !is_vec3_safe(input.root_pos, max_abs)
        || !is_vec3_safe(input.head.position, max_abs)
        || !input.floor_y.is_finite()
        || input.floor_y.abs() > max_abs
    {
        *out_pose = state.last_valid_pose;
        sanitize_pose_in_place(out_pose, profile);
        return IkSolveOutcome::QuarantinedFallback;
    }

    let safe_dt = config.clamp_dt(dt);
    let root_rot = sanitize_quat(input.root_rot);
    let head_rot = sanitize_quat(input.head.rotation);
    let head_fwd = head_rot * Vec3::NEG_Z;
    let desired_yaw = yaw_from_forward(head_fwd);

    // 2. Teleport detection & first-frame snap.
    let thresh_sq = config.teleport_threshold_sq();
    let teleported = !state.initialized
        || state.last_root_pos.distance_squared(input.root_pos) > thresh_sq
        || state.last_head_pos.distance_squared(input.head.position) > thresh_sq;

    let world_delta = if teleported {
        state.reset_temporal_history(input.root_pos, input.head.position, desired_yaw);
        Vec3::ZERO
    } else {
        input.root_pos - state.last_root_pos
    };
    state.last_root_pos = input.root_pos;
    state.last_head_pos = input.head.position;

    // 3. Smooth body yaw (follows head yaw smoothly, immediately turns if twist > ~55 deg).
    let yaw_delta = wrap_angle_delta(state.body_yaw, desired_yaw);
    if teleported || input.mode == IkMode::Desktop {
        let alpha = if teleported {
            1.0
        } else {
            exp_smooth_alpha(14.0, safe_dt)
        };
        state.body_yaw += yaw_delta * alpha;
    } else if yaw_delta.abs() > 0.95 {
        let excess = yaw_delta - yaw_delta.signum() * 0.95;
        state.body_yaw += excess;
    } else {
        state.body_yaw += yaw_delta * exp_smooth_alpha(5.0, safe_dt);
    }
    state.body_yaw = wrap_angle_delta(0.0, state.body_yaw);

    // 4. World -> avatar-local transform (origin at floor under root_pos, facing -Z).
    let body_rot = sanitize_quat(Quat::from_rotation_y(-state.body_yaw));
    let inv_body_rot = body_rot.conjugate();
    let avatar_origin = Vec3::new(input.root_pos.x, input.floor_y, input.root_pos.z);

    let eff_scale = {
        let u = if input.user_scale.is_finite() && input.user_scale > 0.0 {
            input.user_scale.clamp(MIN_AVATAR_SCALE, MAX_AVATAR_SCALE)
        } else {
            1.0
        };
        let cal = if calibration.scale_uniform.is_finite() && calibration.scale_uniform > 0.0 {
            calibration.scale_uniform
        } else {
            1.0
        };
        (cal / u).clamp(MIN_AVATAR_SCALE, MAX_AVATAR_SCALE)
    };
    let arm_scale = if calibration.arm_scale.is_finite() && calibration.arm_scale > 0.0 {
        calibration.arm_scale.clamp(0.6, 1.6)
    } else {
        1.0
    };

    let ctx = LimbSolveContext {
        avatar_origin,
        inv_body_rot,
        eff_scale,
        arm_scale,
        max_abs,
    };

    let head_local_pos = ctx.to_local_pos(input.head.position);
    let head_local_rot = ctx.to_local_rot(head_rot);
    let left_hand_t = sanitize_opt_target(input.left_hand, max_abs);
    let right_hand_t = sanitize_opt_target(input.right_hand, max_abs);
    let pelvis_t = sanitize_opt_target(input.trackers.pelvis, max_abs);
    let chest_t = sanitize_opt_target(input.trackers.chest, max_abs);
    let left_foot_t = sanitize_opt_target(input.trackers.left_foot, max_abs);
    let right_foot_t = sanitize_opt_target(input.trackers.right_foot, max_abs);

    // Reset output to rest pose.
    *out_pose = HumanoidPoseSoA::identity();
    for i in 0..HUMANOID_BONE_COUNT {
        out_pose.local_rotations[i] = sanitize_quat(profile.rest_local_rotations[i]);
        out_pose.bone_valid[i] = profile.bone_present[i];
    }

    // 5. Procedural locomotion (Desktop mode or VR horizontal movement).
    let loco = step_desktop_locomotion(
        profile,
        state,
        world_delta,
        inv_body_rot,
        safe_dt,
        input.grounded,
    );

    // 6. Pelvis & Spine / Neck / Head solver (bounded iterative refinement up to max_iters).
    let rest_hips_y = profile.hips_height;
    let spine_total = profile.spine_length + profile.neck_to_head_length;

    let (mut hips_pos, hips_rot) = if let Some(pt) = pelvis_t {
        (ctx.to_local_pos(pt.position), ctx.to_local_rot(pt.rotation))
    } else if input.mode == IkMode::Desktop {
        let pos = Vec3::new(
            loco.pelvis_offset.x,
            (rest_hips_y + loco.pelvis_offset.y).max(profile.foot_height + 0.15),
            loco.pelvis_offset.z,
        );
        let rot = sanitize_quat(Quat::from_rotation_z(loco.pelvis_sway_roll));
        (pos, rot)
    } else {
        let crouch_ratio = (head_local_pos.y / profile.eye_height.max(0.25)).clamp(0.35, 1.15);
        let pelvis_y =
            (head_local_pos.y - spine_total).clamp(profile.foot_height + 0.15, rest_hips_y * 1.05);
        let crouch_back = (1.0 - crouch_ratio).max(0.0) * 0.18;
        let pos = Vec3::new(head_local_pos.x, pelvis_y, head_local_pos.z + crouch_back);
        (pos, Quat::IDENTITY)
    };

    let mut spine_rot_world = hips_rot;
    let mut chest_rot_world = hips_rot;
    let mut iterations_used: u8 = 0;

    for iter in 0..max_iters {
        iterations_used = iter + 1;

        let target_neck = if input.mode == IkMode::Desktop {
            hips_pos + Vec3::Y * profile.spine_length
        } else {
            let head_down = head_local_rot * Vec3::NEG_Y;
            head_local_pos + head_down * profile.neck_to_head_length
        };

        let spine_vec = target_neck - hips_pos;
        let desired_spine_dir = safe_normalize(spine_vec, Vec3::Y);
        let hips_up = safe_normalize(hips_rot * Vec3::Y, Vec3::Y);
        let tilt = safe_rotation_arc(hips_up, desired_spine_dir, Vec3::X);
        let tilted_hips = sanitize_quat(tilt * hips_rot);

        let chest_target_rot = match chest_t {
            Some(ct) => sanitize_quat(tilted_hips.slerp(ctx.to_local_rot(ct.rotation), 0.7)),
            None => tilted_hips,
        };

        spine_rot_world = sanitize_quat(hips_rot.slerp(chest_target_rot, 0.5));
        chest_rot_world = chest_target_rot;
        let neck_pos = hips_pos + (chest_rot_world * Vec3::Y) * profile.spine_length;

        if pelvis_t.is_none() && input.mode != IkMode::Desktop {
            let err = target_neck - neck_pos;
            if err.length_squared() < 1e-5 {
                break;
            }
            hips_pos += err * 0.45;
            hips_pos.y = hips_pos
                .y
                .clamp(profile.foot_height + 0.15, rest_hips_y * 1.08);
        } else {
            break;
        }
    }

    // Express Hips in `input.root_rot` reference frame so yaw / full-body rotation is preserved
    // relative to the renderer's avatar_world transform.
    let body_in_root = sanitize_quat(root_rot.conjugate() * body_rot);
    out_pose.hips_local_pos = body_in_root * hips_pos;
    out_pose.set_rotation(IkBone::Hips, sanitize_quat(body_in_root * hips_rot));

    // Fold torso rotations cleanly when optional `Chest` is absent.
    if profile.bone_present[IkBone::Chest.index()] {
        let spine_local = sanitize_quat(hips_rot.conjugate() * spine_rot_world);
        let chest_local = sanitize_quat(spine_rot_world.conjugate() * chest_rot_world);
        out_pose.set_rotation(IkBone::Spine, spine_local);
        out_pose.set_rotation(IkBone::Chest, chest_local);
    } else {
        let spine_local = sanitize_quat(hips_rot.conjugate() * chest_rot_world);
        out_pose.set_rotation(IkBone::Spine, spine_local);
    }
    if profile.bone_present[IkBone::UpperChest.index()] {
        out_pose.set_rotation(IkBone::UpperChest, Quat::IDENTITY);
    }

    // Fold neck/head rotations cleanly when optional `Neck` is absent.
    let has_neck = profile.bone_present[IkBone::Neck.index()];
    let (neck_local, head_local, eye_local) = if input.mode == IkMode::Desktop {
        let gaze_local = match input
            .look_dir
            .filter(|d| d.is_finite() && d.length_squared() > 1e-8)
        {
            Some(world_dir) => inv_body_rot * world_dir,
            None => head_local_rot * Vec3::NEG_Z,
        };
        let (gaze_head, gaze_eye) = compute_gaze_look_rotations(gaze_local);
        if has_neck {
            let neck_r = sanitize_quat(Quat::IDENTITY.slerp(gaze_head, 0.35));
            let head_r = sanitize_quat(neck_r.conjugate() * gaze_head);
            (Some(neck_r), head_r, gaze_eye)
        } else {
            (None, gaze_head, gaze_eye)
        }
    } else {
        let rel_head = sanitize_quat(chest_rot_world.conjugate() * head_local_rot);
        if has_neck {
            let neck_r = sanitize_quat(Quat::IDENTITY.slerp(rel_head, 0.4));
            let head_r = sanitize_quat(neck_r.conjugate() * rel_head);
            (Some(neck_r), head_r, Quat::IDENTITY)
        } else {
            (None, rel_head, Quat::IDENTITY)
        }
    };
    if let Some(neck_r) = neck_local {
        out_pose.set_rotation(IkBone::Neck, neck_r);
    }
    out_pose.set_rotation(IkBone::Head, head_local);
    if profile.bone_present[IkBone::LeftEye.index()] {
        out_pose.set_rotation(IkBone::LeftEye, eye_local);
    }
    if profile.bone_present[IkBone::RightEye.index()] {
        out_pose.set_rotation(IkBone::RightEye, eye_local);
    }

    let shoulder_y = (profile.spine_length - 0.04).max(profile.spine_length * 0.75);
    scratch.hips_pos = hips_pos;
    scratch.hips_rot = hips_rot;
    scratch.chest_rot = chest_rot_world;
    scratch.left_shoulder_pos =
        hips_pos + chest_rot_world * Vec3::new(-profile.shoulder_half_width, shoulder_y, 0.0);
    scratch.right_shoulder_pos =
        hips_pos + chest_rot_world * Vec3::new(profile.shoulder_half_width, shoulder_y, 0.0);
    scratch.left_hip_pos = hips_pos + hips_rot * Vec3::new(-profile.hip_half_width, 0.0, 0.0);
    scratch.right_hip_pos = hips_pos + hips_rot * Vec3::new(profile.hip_half_width, 0.0, 0.0);

    // 7 & 8. Arms and legs (2-Bone Analytical IK).
    solve_arms(
        profile,
        input,
        &ctx,
        scratch,
        left_hand_t,
        right_hand_t,
        &loco,
        state,
        out_pose,
    );
    solve_legs(
        profile,
        input,
        &ctx,
        scratch,
        left_foot_t,
        right_foot_t,
        &loco,
        state,
        out_pose,
    );

    // 9. Final strict sanitization of all 55 bones.
    sanitize_pose_in_place(out_pose, profile);
    state.last_valid_pose = *out_pose;

    if teleported {
        IkSolveOutcome::SnappedTeleport { iterations_used }
    } else {
        IkSolveOutcome::Solved { iterations_used }
    }
}

fn sanitize_pose_in_place(pose: &mut HumanoidPoseSoA, profile: &HumanoidRigProfile) {
    if !pose.hips_local_pos.is_finite() {
        pose.hips_local_pos = Vec3::new(0.0, profile.hips_height, 0.0);
    }
    for q in &mut pose.local_rotations {
        *q = sanitize_quat(*q);
    }
}
