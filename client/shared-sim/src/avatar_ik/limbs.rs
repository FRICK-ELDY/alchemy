//! Arm and leg 2-Bone Analytical IK limb evaluation (s-1151).

use glam::{Quat, Vec3};

use super::locomotion::LocomotionFrame;
use super::math::{safe_normalize, sanitize_quat, solve_two_bone_ik};
use super::profile::HumanoidRigProfile;
use super::types::{
    AvatarIkState, HumanoidPoseSoA, IkBone, IkInput, IkMode, IkPoseTarget, IkScratch,
};

#[inline]
fn is_vec3_safe(v: Vec3, max_abs: f32) -> bool {
    v.is_finite() && v.x.abs() <= max_abs && v.y.abs() <= max_abs && v.z.abs() <= max_abs
}

#[inline]
fn sanitize_opt_vec3(v: Option<Vec3>, max_abs: f32) -> Option<Vec3> {
    let v = v?;
    if is_vec3_safe(v, max_abs) {
        Some(v)
    } else {
        None
    }
}

/// Shared transform context mapping world-space targets into avatar-local coordinates.
pub(crate) struct LimbSolveContext {
    pub avatar_origin: Vec3,
    pub inv_body_rot: Quat,
    pub eff_scale: f32,
    pub arm_scale: f32,
    pub max_abs: f32,
}

impl LimbSolveContext {
    #[inline]
    pub(crate) fn to_local_pos(&self, world_p: Vec3) -> Vec3 {
        (self.inv_body_rot * (world_p - self.avatar_origin)) * self.eff_scale
    }

    #[inline]
    pub(crate) fn to_local_rot(&self, world_q: Quat) -> Quat {
        sanitize_quat(self.inv_body_rot * sanitize_quat(world_q))
    }
}

/// Solve left & right arms (clavicle shrug + 2-Bone Analytical IK + wrist alignment).
#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_arms(
    profile: &HumanoidRigProfile,
    input: &IkInput,
    ctx: &LimbSolveContext,
    scratch: &IkScratch,
    left_hand_t: Option<IkPoseTarget>,
    right_hand_t: Option<IkPoseTarget>,
    loco: &LocomotionFrame,
    state: &mut AvatarIkState,
    out_pose: &mut HumanoidPoseSoA,
) {
    let chest_rot_world = scratch.chest_rot;
    let left_shoulder_pos = scratch.left_shoulder_pos;
    let right_shoulder_pos = scratch.right_shoulder_pos;

    let left_hand_local_pos = match left_hand_t {
        Some(t) if input.mode != IkMode::Desktop => {
            left_shoulder_pos + (ctx.to_local_pos(t.position) - left_shoulder_pos) * ctx.arm_scale
        }
        _ => loco.left_hand_local,
    };
    let right_hand_local_pos = match right_hand_t {
        Some(t) if input.mode != IkMode::Desktop => {
            right_shoulder_pos + (ctx.to_local_pos(t.position) - right_shoulder_pos) * ctx.arm_scale
        }
        _ => loco.right_hand_local,
    };

    let left_elbow_pref = match sanitize_opt_vec3(input.trackers.left_elbow_hint, ctx.max_abs) {
        Some(hint_w) => safe_normalize(
            ctx.to_local_pos(hint_w) - left_shoulder_pos,
            state.prev_left_elbow_pole,
        ),
        None => chest_rot_world * safe_normalize(Vec3::new(-0.35, -0.35, 0.87), Vec3::Z),
    };
    let right_elbow_pref = match sanitize_opt_vec3(input.trackers.right_elbow_hint, ctx.max_abs) {
        Some(hint_w) => safe_normalize(
            ctx.to_local_pos(hint_w) - right_shoulder_pos,
            state.prev_right_elbow_pole,
        ),
        None => chest_rot_world * safe_normalize(Vec3::new(0.35, -0.35, 0.87), Vec3::Z),
    };

    let left_arm = solve_two_bone_ik(
        left_shoulder_pos,
        left_hand_local_pos,
        profile.upper_arm_len,
        profile.lower_arm_len,
        Vec3::NEG_X,
        left_elbow_pref,
        state.prev_left_elbow_pole,
    );
    state.prev_left_elbow_pole = left_arm.stabilized_pole;

    let right_arm = solve_two_bone_ik(
        right_shoulder_pos,
        right_hand_local_pos,
        profile.upper_arm_len,
        profile.lower_arm_len,
        Vec3::X,
        right_elbow_pref,
        state.prev_right_elbow_pole,
    );
    state.prev_right_elbow_pole = right_arm.stabilized_pole;

    // Subtle clavicle follow when arms lift above shoulder height (skipped cleanly when absent).
    let left_clav_world = if profile.bone_present[IkBone::LeftShoulder.index()] {
        let left_shrug = ((left_hand_local_pos.y - left_shoulder_pos.y) * 0.25).clamp(-0.08, 0.25);
        let left_clav_local = sanitize_quat(Quat::from_rotation_z(-left_shrug));
        out_pose.set_rotation(IkBone::LeftShoulder, left_clav_local);
        sanitize_quat(chest_rot_world * left_clav_local)
    } else {
        chest_rot_world
    };
    let right_clav_world = if profile.bone_present[IkBone::RightShoulder.index()] {
        let right_shrug =
            ((right_hand_local_pos.y - right_shoulder_pos.y) * 0.25).clamp(-0.08, 0.25);
        let right_clav_local = sanitize_quat(Quat::from_rotation_z(right_shrug));
        out_pose.set_rotation(IkBone::RightShoulder, right_clav_local);
        sanitize_quat(chest_rot_world * right_clav_local)
    } else {
        chest_rot_world
    };

    out_pose.set_rotation(
        IkBone::LeftUpperArm,
        sanitize_quat(left_clav_world.conjugate() * left_arm.upper_rot),
    );
    out_pose.set_rotation(
        IkBone::LeftLowerArm,
        sanitize_quat(left_arm.upper_rot.conjugate() * left_arm.lower_rot),
    );
    let left_hand_rot = match left_hand_t {
        Some(t) if input.mode != IkMode::Desktop => {
            sanitize_quat(left_arm.lower_rot.conjugate() * ctx.to_local_rot(t.rotation))
        }
        _ => Quat::IDENTITY,
    };
    out_pose.set_rotation(IkBone::LeftHand, left_hand_rot);

    out_pose.set_rotation(
        IkBone::RightUpperArm,
        sanitize_quat(right_clav_world.conjugate() * right_arm.upper_rot),
    );
    out_pose.set_rotation(
        IkBone::RightLowerArm,
        sanitize_quat(right_arm.upper_rot.conjugate() * right_arm.lower_rot),
    );
    let right_hand_rot = match right_hand_t {
        Some(t) if input.mode != IkMode::Desktop => {
            sanitize_quat(right_arm.lower_rot.conjugate() * ctx.to_local_rot(t.rotation))
        }
        _ => Quat::IDENTITY,
    };
    out_pose.set_rotation(IkBone::RightHand, right_hand_rot);
}

/// Solve left & right legs (2-Bone Analytical IK with knee anti-hyperextension & floor contact).
#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_legs(
    profile: &HumanoidRigProfile,
    input: &IkInput,
    ctx: &LimbSolveContext,
    scratch: &IkScratch,
    left_foot_t: Option<IkPoseTarget>,
    right_foot_t: Option<IkPoseTarget>,
    loco: &LocomotionFrame,
    state: &mut AvatarIkState,
    out_pose: &mut HumanoidPoseSoA,
) {
    let hips_rot = scratch.hips_rot;
    let left_hip_pos = scratch.left_hip_pos;
    let right_hip_pos = scratch.right_hip_pos;

    let left_foot_local_pos = match left_foot_t {
        Some(ft) => {
            let mut p = ctx.to_local_pos(ft.position);
            p.y = p.y.max(profile.foot_height);
            p
        }
        None => {
            if input.mode == IkMode::Desktop {
                loco.left_foot_local
            } else {
                // Anchor untracked feet directly beneath rotated hip joints to prevent leg crossing.
                Vec3::new(
                    left_hip_pos.x,
                    loco.left_foot_local.y,
                    left_hip_pos.z + loco.left_foot_local.z,
                )
            }
        }
    };
    let right_foot_local_pos = match right_foot_t {
        Some(ft) => {
            let mut p = ctx.to_local_pos(ft.position);
            p.y = p.y.max(profile.foot_height);
            p
        }
        None => {
            if input.mode == IkMode::Desktop {
                loco.right_foot_local
            } else {
                Vec3::new(
                    right_hip_pos.x,
                    loco.right_foot_local.y,
                    right_hip_pos.z + loco.right_foot_local.z,
                )
            }
        }
    };

    let left_knee_pref = match sanitize_opt_vec3(input.trackers.left_knee_hint, ctx.max_abs) {
        Some(hint_w) => safe_normalize(
            ctx.to_local_pos(hint_w) - left_hip_pos,
            state.prev_left_knee_pole,
        ),
        None => hips_rot * Vec3::NEG_Z,
    };
    let right_knee_pref = match sanitize_opt_vec3(input.trackers.right_knee_hint, ctx.max_abs) {
        Some(hint_w) => safe_normalize(
            ctx.to_local_pos(hint_w) - right_hip_pos,
            state.prev_right_knee_pole,
        ),
        None => hips_rot * Vec3::NEG_Z,
    };

    let left_leg = solve_two_bone_ik(
        left_hip_pos,
        left_foot_local_pos,
        profile.upper_leg_len,
        profile.lower_leg_len,
        Vec3::NEG_Y,
        left_knee_pref,
        state.prev_left_knee_pole,
    );
    state.prev_left_knee_pole = left_leg.stabilized_pole;

    let right_leg = solve_two_bone_ik(
        right_hip_pos,
        right_foot_local_pos,
        profile.upper_leg_len,
        profile.lower_leg_len,
        Vec3::NEG_Y,
        right_knee_pref,
        state.prev_right_knee_pole,
    );
    state.prev_right_knee_pole = right_leg.stabilized_pole;

    out_pose.set_rotation(
        IkBone::LeftUpperLeg,
        sanitize_quat(hips_rot.conjugate() * left_leg.upper_rot),
    );
    out_pose.set_rotation(
        IkBone::LeftLowerLeg,
        sanitize_quat(left_leg.upper_rot.conjugate() * left_leg.lower_rot),
    );
    let left_foot_rot = match left_foot_t {
        Some(ft) => sanitize_quat(left_leg.lower_rot.conjugate() * ctx.to_local_rot(ft.rotation)),
        None => sanitize_quat(left_leg.lower_rot.conjugate()),
    };
    out_pose.set_rotation(IkBone::LeftFoot, left_foot_rot);

    out_pose.set_rotation(
        IkBone::RightUpperLeg,
        sanitize_quat(hips_rot.conjugate() * right_leg.upper_rot),
    );
    out_pose.set_rotation(
        IkBone::RightLowerLeg,
        sanitize_quat(right_leg.upper_rot.conjugate() * right_leg.lower_rot),
    );
    let right_foot_rot = match right_foot_t {
        Some(ft) => sanitize_quat(right_leg.lower_rot.conjugate() * ctx.to_local_rot(ft.rotation)),
        None => sanitize_quat(right_leg.lower_rot.conjugate()),
    };
    out_pose.set_rotation(IkBone::RightFoot, right_foot_rot);
}
