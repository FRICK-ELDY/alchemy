//! Humanoid skeleton proportion profile and user height / arm-span calibration (s-1151).

use glam::{Quat, Vec3};

use super::math::sanitize_quat;
use super::types::{IkBone, HUMANOID_BONE_COUNT};

/// Minimum bone length (meters) enforced fail-closed against degenerate / zero-length skeletons.
pub const MIN_BONE_LENGTH_M: f32 = 0.02;

/// Minimum allowed uniform avatar scale ratio.
pub const MIN_AVATAR_SCALE: f32 = 0.25;

/// Maximum allowed uniform avatar scale ratio.
pub const MAX_AVATAR_SCALE: f32 = 4.0;

const MAX_BONE_LENGTH_M: f32 = 4.0;
const DEFAULT_EYE_HEIGHT_M: f32 = 1.60;
const DEFAULT_HIPS_HEIGHT_M: f32 = 0.94;
const DEFAULT_SPINE_LEN_M: f32 = 0.46;
const DEFAULT_NECK_TO_HEAD_M: f32 = 0.14;
const DEFAULT_SHOULDER_HALF_W_M: f32 = 0.17;
const DEFAULT_UPPER_ARM_LEN_M: f32 = 0.28;
const DEFAULT_LOWER_ARM_LEN_M: f32 = 0.26;
const DEFAULT_HIP_HALF_W_M: f32 = 0.095;
const DEFAULT_UPPER_LEG_LEN_M: f32 = 0.42;
const DEFAULT_LOWER_LEG_LEN_M: f32 = 0.42;
const DEFAULT_FOOT_HEIGHT_M: f32 = 0.10;

/// Sanitized Humanoid skeleton proportions and rest transforms for IK solving.
#[derive(Clone, Debug, PartialEq)]
pub struct HumanoidRigProfile {
    pub rest_local_positions: [Vec3; HUMANOID_BONE_COUNT],
    pub rest_local_rotations: [Quat; HUMANOID_BONE_COUNT],
    pub bone_present: [bool; HUMANOID_BONE_COUNT],
    /// Eye height above floor in rest pose (meters).
    pub eye_height: f32,
    /// Hips height above floor in rest pose (meters).
    pub hips_height: f32,
    /// Distance from Hips to Neck base along torso (meters).
    pub spine_length: f32,
    /// Distance from Neck to Head (meters).
    pub neck_to_head_length: f32,
    /// Horizontal offset from spine centerline to shoulder joint (meters).
    pub shoulder_half_width: f32,
    pub upper_arm_len: f32,
    pub lower_arm_len: f32,
    /// Horizontal offset from hips centerline to upper leg joint (meters).
    pub hip_half_width: f32,
    pub upper_leg_len: f32,
    pub lower_leg_len: f32,
    pub foot_height: f32,
    /// Full fingertip-to-fingertip / wrist-to-wrist span in T-pose (meters).
    pub arm_span: f32,
}

impl Default for HumanoidRigProfile {
    fn default() -> Self {
        Self::default_humanoid()
    }
}

impl HumanoidRigProfile {
    /// Standard 1.7m tall Humanoid rest profile (VRM 1.0 normalized T-pose conventions).
    #[must_use]
    pub fn default_humanoid() -> Self {
        let mut rest_pos = [Vec3::ZERO; HUMANOID_BONE_COUNT];
        let rest_rot = [Quat::IDENTITY; HUMANOID_BONE_COUNT];
        let mut present = [false; HUMANOID_BONE_COUNT];

        // Core torso
        rest_pos[IkBone::Hips.index()] = Vec3::new(0.0, DEFAULT_HIPS_HEIGHT_M, 0.0);
        rest_pos[IkBone::Spine.index()] = Vec3::new(0.0, 0.14, 0.0);
        rest_pos[IkBone::Chest.index()] = Vec3::new(0.0, 0.16, 0.0);
        rest_pos[IkBone::UpperChest.index()] = Vec3::new(0.0, 0.16, 0.0);
        rest_pos[IkBone::Neck.index()] = Vec3::new(0.0, 0.08, 0.0);
        rest_pos[IkBone::Head.index()] = Vec3::new(0.0, 0.06, 0.0);

        // Left leg (-X, -Y)
        rest_pos[IkBone::LeftUpperLeg.index()] = Vec3::new(-DEFAULT_HIP_HALF_W_M, 0.0, 0.0);
        rest_pos[IkBone::LeftLowerLeg.index()] = Vec3::new(0.0, -DEFAULT_UPPER_LEG_LEN_M, 0.0);
        rest_pos[IkBone::LeftFoot.index()] = Vec3::new(0.0, -DEFAULT_LOWER_LEG_LEN_M, 0.0);
        rest_pos[IkBone::LeftToes.index()] = Vec3::new(0.0, -DEFAULT_FOOT_HEIGHT_M, -0.14);

        // Right leg (+X, -Y)
        rest_pos[IkBone::RightUpperLeg.index()] = Vec3::new(DEFAULT_HIP_HALF_W_M, 0.0, 0.0);
        rest_pos[IkBone::RightLowerLeg.index()] = Vec3::new(0.0, -DEFAULT_UPPER_LEG_LEN_M, 0.0);
        rest_pos[IkBone::RightFoot.index()] = Vec3::new(0.0, -DEFAULT_LOWER_LEG_LEN_M, 0.0);
        rest_pos[IkBone::RightToes.index()] = Vec3::new(0.0, -DEFAULT_FOOT_HEIGHT_M, -0.14);

        // Left arm (-X in T-pose)
        rest_pos[IkBone::LeftShoulder.index()] = Vec3::new(-0.06, 0.10, 0.0);
        rest_pos[IkBone::LeftUpperArm.index()] =
            Vec3::new(-(DEFAULT_SHOULDER_HALF_W_M - 0.06), 0.0, 0.0);
        rest_pos[IkBone::LeftLowerArm.index()] = Vec3::new(-DEFAULT_UPPER_ARM_LEN_M, 0.0, 0.0);
        rest_pos[IkBone::LeftHand.index()] = Vec3::new(-DEFAULT_LOWER_ARM_LEN_M, 0.0, 0.0);

        // Right arm (+X in T-pose)
        rest_pos[IkBone::RightShoulder.index()] = Vec3::new(0.06, 0.10, 0.0);
        rest_pos[IkBone::RightUpperArm.index()] =
            Vec3::new(DEFAULT_SHOULDER_HALF_W_M - 0.06, 0.0, 0.0);
        rest_pos[IkBone::RightLowerArm.index()] = Vec3::new(DEFAULT_UPPER_ARM_LEN_M, 0.0, 0.0);
        rest_pos[IkBone::RightHand.index()] = Vec3::new(DEFAULT_LOWER_ARM_LEN_M, 0.0, 0.0);

        for bone in [
            IkBone::Hips,
            IkBone::Spine,
            IkBone::Chest,
            IkBone::UpperChest,
            IkBone::Neck,
            IkBone::Head,
            IkBone::LeftEye,
            IkBone::RightEye,
            IkBone::LeftUpperLeg,
            IkBone::LeftLowerLeg,
            IkBone::LeftFoot,
            IkBone::LeftToes,
            IkBone::RightUpperLeg,
            IkBone::RightLowerLeg,
            IkBone::RightFoot,
            IkBone::RightToes,
            IkBone::LeftShoulder,
            IkBone::LeftUpperArm,
            IkBone::LeftLowerArm,
            IkBone::LeftHand,
            IkBone::RightShoulder,
            IkBone::RightUpperArm,
            IkBone::RightLowerArm,
            IkBone::RightHand,
        ] {
            present[bone.index()] = true;
        }

        let arm_span =
            2.0 * (DEFAULT_SHOULDER_HALF_W_M + DEFAULT_UPPER_ARM_LEN_M + DEFAULT_LOWER_ARM_LEN_M);

        Self {
            rest_local_positions: rest_pos,
            rest_local_rotations: rest_rot,
            bone_present: present,
            eye_height: DEFAULT_EYE_HEIGHT_M,
            hips_height: DEFAULT_HIPS_HEIGHT_M,
            spine_length: DEFAULT_SPINE_LEN_M,
            neck_to_head_length: DEFAULT_NECK_TO_HEAD_M,
            shoulder_half_width: DEFAULT_SHOULDER_HALF_W_M,
            upper_arm_len: DEFAULT_UPPER_ARM_LEN_M,
            lower_arm_len: DEFAULT_LOWER_ARM_LEN_M,
            hip_half_width: DEFAULT_HIP_HALF_W_M,
            upper_leg_len: DEFAULT_UPPER_LEG_LEN_M,
            lower_leg_len: DEFAULT_LOWER_LEG_LEN_M,
            foot_height: DEFAULT_FOOT_HEIGHT_M,
            arm_span,
        }
    }

    /// Build a sanitized profile from per-bone avatar-local rest world positions and local TRS.
    ///
    /// Degenerate, zero-length, or non-finite bone segments are clamped fail-closed to safe
    /// positive lengths (`>= MIN_BONE_LENGTH_M`).
    #[must_use]
    pub fn from_rest_world_positions(
        rest_world_positions: &[Option<Vec3>; HUMANOID_BONE_COUNT],
        rest_local_positions: &[Vec3; HUMANOID_BONE_COUNT],
        rest_local_rotations: &[Quat; HUMANOID_BONE_COUNT],
    ) -> Self {
        let mut profile = Self::default_humanoid();

        for i in 0..HUMANOID_BONE_COUNT {
            profile.bone_present[i] = rest_world_positions[i].is_some();
            if rest_local_positions[i].is_finite() {
                profile.rest_local_positions[i] = rest_local_positions[i];
            }
            profile.rest_local_rotations[i] = sanitize_quat(rest_local_rotations[i]);
        }

        let pos = |b: IkBone| -> Option<Vec3> {
            rest_world_positions[b.index()].filter(|v| v.is_finite())
        };

        let floor_y = [
            pos(IkBone::LeftToes).map(|v| v.y),
            pos(IkBone::RightToes).map(|v| v.y),
            pos(IkBone::LeftFoot).map(|v| v.y),
            pos(IkBone::RightFoot).map(|v| v.y),
        ]
        .into_iter()
        .flatten()
        .fold(f32::INFINITY, f32::min);
        let base_y = if floor_y.is_finite() { floor_y } else { 0.0 };

        if let Some(hips) = pos(IkBone::Hips) {
            profile.hips_height = sanitize_len(
                hips.y - base_y,
                DEFAULT_HIPS_HEIGHT_M,
                0.15,
                MAX_BONE_LENGTH_M,
            );
        }
        if let Some(head) = pos(IkBone::Head) {
            let head_h = head.y - base_y + 0.06;
            profile.eye_height =
                sanitize_len(head_h, DEFAULT_EYE_HEIGHT_M, 0.25, MAX_BONE_LENGTH_M);
        }

        let neck_or_head = pos(IkBone::Neck).or_else(|| pos(IkBone::Head));
        if let (Some(hips), Some(top)) = (pos(IkBone::Hips), neck_or_head) {
            profile.spine_length = sanitize_len(
                hips.distance(top),
                DEFAULT_SPINE_LEN_M,
                MIN_BONE_LENGTH_M,
                MAX_BONE_LENGTH_M,
            );
        }
        if let (Some(neck), Some(head)) = (pos(IkBone::Neck), pos(IkBone::Head)) {
            profile.neck_to_head_length = sanitize_len(
                neck.distance(head),
                DEFAULT_NECK_TO_HEAD_M,
                MIN_BONE_LENGTH_M,
                MAX_BONE_LENGTH_M,
            );
        }

        // Arms (average left & right when both present for symmetry)
        let l_ua = segment_len(pos(IkBone::LeftUpperArm), pos(IkBone::LeftLowerArm));
        let r_ua = segment_len(pos(IkBone::RightUpperArm), pos(IkBone::RightLowerArm));
        profile.upper_arm_len = avg_opt_len(l_ua, r_ua, DEFAULT_UPPER_ARM_LEN_M);

        let l_la = segment_len(pos(IkBone::LeftLowerArm), pos(IkBone::LeftHand));
        let r_la = segment_len(pos(IkBone::RightLowerArm), pos(IkBone::RightHand));
        profile.lower_arm_len = avg_opt_len(l_la, r_la, DEFAULT_LOWER_ARM_LEN_M);

        if let (Some(l_sh), Some(r_sh)) = (pos(IkBone::LeftUpperArm), pos(IkBone::RightUpperArm)) {
            profile.shoulder_half_width = sanitize_len(
                l_sh.distance(r_sh) * 0.5,
                DEFAULT_SHOULDER_HALF_W_M,
                MIN_BONE_LENGTH_M,
                MAX_BONE_LENGTH_M,
            );
        }

        // Legs
        let l_ul = segment_len(pos(IkBone::LeftUpperLeg), pos(IkBone::LeftLowerLeg));
        let r_ul = segment_len(pos(IkBone::RightUpperLeg), pos(IkBone::RightLowerLeg));
        profile.upper_leg_len = avg_opt_len(l_ul, r_ul, DEFAULT_UPPER_LEG_LEN_M);

        let l_ll = segment_len(pos(IkBone::LeftLowerLeg), pos(IkBone::LeftFoot));
        let r_ll = segment_len(pos(IkBone::RightLowerLeg), pos(IkBone::RightFoot));
        profile.lower_leg_len = avg_opt_len(l_ll, r_ll, DEFAULT_LOWER_LEG_LEN_M);

        if let (Some(l_hip), Some(r_hip)) = (pos(IkBone::LeftUpperLeg), pos(IkBone::RightUpperLeg))
        {
            profile.hip_half_width = sanitize_len(
                l_hip.distance(r_hip) * 0.5,
                DEFAULT_HIP_HALF_W_M,
                MIN_BONE_LENGTH_M,
                MAX_BONE_LENGTH_M,
            );
        }

        let foot_y = pos(IkBone::LeftFoot)
            .or_else(|| pos(IkBone::RightFoot))
            .map(|f| (f.y - base_y).max(0.0));
        if let Some(fh) = foot_y {
            profile.foot_height = sanitize_len(fh, DEFAULT_FOOT_HEIGHT_M, 0.0, 0.5);
        }

        profile.arm_span =
            2.0 * (profile.shoulder_half_width + profile.upper_arm_len + profile.lower_arm_len);
        profile
    }
}

/// Height and arm-span calibration mapping real-world user measurements to an avatar profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IkCalibration {
    pub user_eye_height: f32,
    pub scale_uniform: f32,
    pub arm_scale: f32,
}

impl Default for IkCalibration {
    fn default() -> Self {
        Self {
            user_eye_height: DEFAULT_EYE_HEIGHT_M,
            scale_uniform: 1.0,
            arm_scale: 1.0,
        }
    }
}

impl IkCalibration {
    /// Compute safe height and arm-span scaling factors between a user and an avatar profile.
    #[must_use]
    pub fn calibrate(
        profile: &HumanoidRigProfile,
        user_eye_height: f32,
        user_arm_span: Option<f32>,
    ) -> Self {
        let safe_user_eye = if user_eye_height.is_finite() && user_eye_height > 0.2 {
            user_eye_height.clamp(0.4, 3.0)
        } else {
            DEFAULT_EYE_HEIGHT_M
        };
        let avatar_eye = sanitize_len(
            profile.eye_height,
            DEFAULT_EYE_HEIGHT_M,
            0.25,
            MAX_BONE_LENGTH_M,
        );
        let scale_uniform = (avatar_eye / safe_user_eye).clamp(MIN_AVATAR_SCALE, MAX_AVATAR_SCALE);

        let arm_scale = match user_arm_span {
            Some(span) if span.is_finite() && span > 0.3 => {
                let avatar_span = sanitize_len(profile.arm_span, 1.4, 0.2, MAX_BONE_LENGTH_M * 2.0);
                let raw = avatar_span / (span.clamp(0.4, 3.5) * scale_uniform);
                raw.clamp(0.6, 1.6)
            }
            _ => 1.0,
        };

        Self {
            user_eye_height: safe_user_eye,
            scale_uniform,
            arm_scale,
        }
    }
}

#[inline]
fn sanitize_len(val: f32, fallback: f32, min_v: f32, max_v: f32) -> f32 {
    if val.is_finite() && val >= min_v {
        val.clamp(min_v, max_v)
    } else if val.is_finite() && val > 0.0 {
        min_v
    } else {
        fallback.clamp(min_v, max_v)
    }
}

#[inline]
fn segment_len(a: Option<Vec3>, b: Option<Vec3>) -> Option<f32> {
    let (a, b) = (a?, b?);
    let d = a.distance(b);
    if d.is_finite() && d >= MIN_BONE_LENGTH_M {
        Some(d.clamp(MIN_BONE_LENGTH_M, MAX_BONE_LENGTH_M))
    } else {
        None
    }
}

#[inline]
fn avg_opt_len(a: Option<f32>, b: Option<f32>, fallback: f32) -> f32 {
    match (a, b) {
        (Some(x), Some(y)) => ((x + y) * 0.5).clamp(MIN_BONE_LENGTH_M, MAX_BONE_LENGTH_M),
        (Some(x), None) | (None, Some(x)) => x.clamp(MIN_BONE_LENGTH_M, MAX_BONE_LENGTH_M),
        (None, None) => fallback,
    }
}
