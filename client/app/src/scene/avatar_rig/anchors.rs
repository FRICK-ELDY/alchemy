//! Anchor derivation and default secondary-bone rig construction for local/remote avatars (s-1111).

use alchemy_shared_sim::avatar_rig::{
    snap_to_anchors, AvatarAnchorKind, AvatarAnchorWorld, AvatarRigBuffer,
};
use glam::{Mat4, Quat, Vec3};

use crate::scene::pose_uniforms::{CameraLook, EntityPose, DRAW_SAFE_MAX_ABS_POS};

/// Total bones built by [`build_default_avatar_rig`]:
/// 4 pinned anchors (Head, Root, LeftHand, RightHand) + 26 secondary sway bones
/// (3 hair strands × 4, 2 cape trails × 4, 2 sleeve/ribbon chains × 3).
pub const DEFAULT_AVATAR_RIG_BONE_COUNT: usize = 30;

const MIN_AVATAR_SCALE: f32 = 0.25;
const MAX_AVATAR_SCALE: f32 = 4.0;
const TORSO_DROP_FROM_HEAD_M: f32 = 0.45;
const HAND_SIDE_OFFSET_M: f32 = 0.28;
const HAND_DROP_OFFSET_M: f32 = -0.45;
const HAND_FORWARD_OFFSET_M: f32 = -0.22;

/// World-space primary anchor positions for one avatar frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvatarAnchorInput {
    pub root: [f32; 3],
    pub head: [f32; 3],
    pub left_hand: [f32; 3],
    pub right_hand: [f32; 3],
}

/// World-space local avatar anchors published by XR `XrFrameCore::step` (s-1111 / s-1151).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalXrAvatarAnchors {
    pub input: AvatarAnchorInput,
    /// Head orientation in world space.
    pub head_rot: Quat,
    /// Optional left hand orientation in world space (`None` when controller untracked).
    pub left_hand_rot: Option<Quat>,
    /// Optional right hand orientation in world space (`None` when controller untracked).
    pub right_hand_rot: Option<Quat>,
    /// Stage floor height in world Y (meters).
    pub floor_y: f32,
    /// Active uniform user scale.
    pub user_scale: f32,
}

impl LocalXrAvatarAnchors {
    /// Construct anchors from positions alone with identity orientations (for tests / fallback).
    #[cfg(test)]
    #[must_use]
    pub fn from_input(input: AvatarAnchorInput) -> Self {
        Self {
            input,
            head_rot: Quat::IDENTITY,
            left_hand_rot: None,
            right_hand_rot: None,
            floor_y: (input.head[1] - 1.6).max(0.0),
            user_scale: 1.0,
        }
    }
}

/// True when `pos` is finite and within client draw-safety bounds.
#[inline]
#[must_use]
pub fn is_anchor_pos_safe(pos: [f32; 3]) -> bool {
    pos.iter()
        .all(|v| v.is_finite() && v.abs() <= DRAW_SAFE_MAX_ABS_POS)
}

#[inline]
fn clamp_avatar_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(MIN_AVATAR_SCALE, MAX_AVATAR_SCALE)
    } else {
        1.0
    }
}

/// Derive world-space anchors for a remote Presence avatar from its synced `user_root` pose.
///
/// Returns `None` if `pose` fails draw-safety checks (fail-closed).
#[must_use]
pub fn derive_remote_avatar_anchors(pose: EntityPose) -> Option<AvatarAnchorInput> {
    if !pose.is_draw_safe() {
        return None;
    }
    let head = pose.position();
    let s = clamp_avatar_scale(pose.scale().y);
    let rot = pose.rotation();
    let root = head - Vec3::Y * (TORSO_DROP_FROM_HEAD_M * s);
    let left_hand = head
        + rot
            * Vec3::new(
                -HAND_SIDE_OFFSET_M * s,
                HAND_DROP_OFFSET_M * s,
                HAND_FORWARD_OFFSET_M * s,
            );
    let right_hand = head
        + rot
            * Vec3::new(
                HAND_SIDE_OFFSET_M * s,
                HAND_DROP_OFFSET_M * s,
                HAND_FORWARD_OFFSET_M * s,
            );
    let input = AvatarAnchorInput {
        root: root.to_array(),
        head: head.to_array(),
        left_hand: left_hand.to_array(),
        right_hand: right_hand.to_array(),
    };
    if is_anchor_pos_safe(input.root)
        && is_anchor_pos_safe(input.head)
        && is_anchor_pos_safe(input.left_hand)
        && is_anchor_pos_safe(input.right_hand)
    {
        Some(input)
    } else {
        None
    }
}

/// Derive world-space anchors for the local Desktop avatar from display eye pose and camera yaw.
///
/// Returns `None` if `eye_pose` fails draw-safety checks or `look.yaw` is non-finite.
#[must_use]
pub fn derive_local_desktop_avatar_anchors(
    eye_pose: EntityPose,
    look: CameraLook,
    user_scale: f32,
) -> Option<AvatarAnchorInput> {
    if !eye_pose.is_draw_safe() || !look.yaw.is_finite() {
        return None;
    }
    let head = eye_pose.position();
    let s = clamp_avatar_scale(user_scale);
    // Convention in pose.rs: positive yaw turns right toward +X when facing -Z.
    let yaw_rot = Quat::from_rotation_y(-look.yaw);
    let root = head - Vec3::Y * (TORSO_DROP_FROM_HEAD_M * s);
    let left_hand = head
        + yaw_rot
            * Vec3::new(
                -HAND_SIDE_OFFSET_M * s,
                HAND_DROP_OFFSET_M * s,
                HAND_FORWARD_OFFSET_M * s,
            );
    let right_hand = head
        + yaw_rot
            * Vec3::new(
                HAND_SIDE_OFFSET_M * s,
                HAND_DROP_OFFSET_M * s,
                HAND_FORWARD_OFFSET_M * s,
            );
    let input = AvatarAnchorInput {
        root: root.to_array(),
        head: head.to_array(),
        left_hand: left_hand.to_array(),
        right_hand: right_hand.to_array(),
    };
    if is_anchor_pos_safe(input.root)
        && is_anchor_pos_safe(input.head)
        && is_anchor_pos_safe(input.left_hand)
        && is_anchor_pos_safe(input.right_hand)
    {
        Some(input)
    } else {
        None
    }
}

/// Derive world-space anchors for the local XR avatar from stage-space head / hand poses
/// and the active `floor_model` (world → stage transform).
///
/// Returns `None` when `floor_model` is non-invertible or any derived world coordinate is unsafe.
#[must_use]
pub fn derive_local_xr_avatar_anchors(
    head_stage: (Vec3, Quat),
    aim_left_stage: Option<(Vec3, Quat)>,
    aim_right_stage: Option<(Vec3, Quat)>,
    floor_model: Mat4,
    user_scale: f32,
) -> Option<LocalXrAvatarAnchors> {
    let det = floor_model.determinant();
    if !det.is_finite() || det.abs() <= 1e-12 {
        return None;
    }
    let stage_to_world = floor_model.inverse();
    if !stage_to_world.is_finite() {
        return None;
    }
    let head = stage_to_world.transform_point3(head_stage.0);
    let s = clamp_avatar_scale(user_scale);
    let root = head - Vec3::Y * (TORSO_DROP_FROM_HEAD_M * s);

    let stage_rot = {
        let (_, rot, _) = stage_to_world.to_scale_rotation_translation();
        if rot.is_finite() && rot.length_squared() >= 1e-12 {
            rot.normalize()
        } else {
            Quat::IDENTITY
        }
    };
    let head_rot_world = {
        let q = stage_rot * head_stage.1;
        if q.length_squared() < 1e-12 || !q.is_finite() {
            Quat::IDENTITY
        } else {
            q.normalize()
        }
    };
    let floor_origin_world = stage_to_world.transform_point3(Vec3::ZERO);
    let floor_y = if floor_origin_world.y.is_finite()
        && floor_origin_world.y.abs() <= DRAW_SAFE_MAX_ABS_POS
    {
        floor_origin_world.y
    } else {
        (head.y - 1.6 * s).max(-DRAW_SAFE_MAX_ABS_POS)
    };

    let (left_hand, left_hand_rot) = match aim_left_stage {
        Some((pos, rot)) => {
            let q = stage_rot * rot;
            let q_safe = if q.is_finite() && q.length_squared() >= 1e-12 {
                q.normalize()
            } else {
                Quat::IDENTITY
            };
            (stage_to_world.transform_point3(pos), Some(q_safe))
        }
        None => (
            head + head_rot_world
                * Vec3::new(
                    -HAND_SIDE_OFFSET_M * s,
                    HAND_DROP_OFFSET_M * s,
                    HAND_FORWARD_OFFSET_M * s,
                ),
            None,
        ),
    };
    let (right_hand, right_hand_rot) = match aim_right_stage {
        Some((pos, rot)) => {
            let q = stage_rot * rot;
            let q_safe = if q.is_finite() && q.length_squared() >= 1e-12 {
                q.normalize()
            } else {
                Quat::IDENTITY
            };
            (stage_to_world.transform_point3(pos), Some(q_safe))
        }
        None => (
            head + head_rot_world
                * Vec3::new(
                    HAND_SIDE_OFFSET_M * s,
                    HAND_DROP_OFFSET_M * s,
                    HAND_FORWARD_OFFSET_M * s,
                ),
            None,
        ),
    };

    let input = AvatarAnchorInput {
        root: root.to_array(),
        head: head.to_array(),
        left_hand: left_hand.to_array(),
        right_hand: right_hand.to_array(),
    };
    if is_anchor_pos_safe(input.root)
        && is_anchor_pos_safe(input.head)
        && is_anchor_pos_safe(input.left_hand)
        && is_anchor_pos_safe(input.right_hand)
    {
        Some(LocalXrAvatarAnchors {
            input,
            head_rot: head_rot_world,
            left_hand_rot,
            right_hand_rot,
            floor_y,
            user_scale: s,
        })
    } else {
        None
    }
}

/// Build the default secondary-bone sway rig (hair strands, cape trails, sleeve ribbons)
/// snapped cleanly to `anchors` with zero initial velocity.
#[must_use]
pub fn build_default_avatar_rig(anchors: &AvatarAnchorWorld) -> AvatarRigBuffer {
    let mut rig = AvatarRigBuffer::with_capacity(DEFAULT_AVATAR_RIG_BONE_COUNT);

    let head = anchors.get(AvatarAnchorKind::Head).unwrap_or([0.0; 3]);
    let root = anchors.get(AvatarAnchorKind::Root).unwrap_or([0.0; 3]);
    let left_hand = anchors.get(AvatarAnchorKind::LeftHand).unwrap_or([0.0; 3]);
    let right_hand = anchors.get(AvatarAnchorKind::RightHand).unwrap_or([0.0; 3]);

    // 1. Hair strands hanging from Head (3 chains × 4 segments = 12 secondary + 1 pin).
    if let Some(head_pin) = rig.push_pinned(AvatarAnchorKind::Head, head) {
        let hair_offsets: [[f32; 3]; 3] = [
            [0.0, -0.10, 0.14],   // back hair
            [-0.14, -0.10, 0.06], // left side strand
            [0.14, -0.10, 0.06],  // right side strand
        ];
        for off in hair_offsets {
            let mut parent = head_pin;
            let first_rest = Vec3::from_array(off).length();
            let mut pos = [head[0] + off[0], head[1] + off[1], head[2] + off[2]];
            for seg in 0..4usize {
                let rest = if seg == 0 { first_rest } else { 0.11 };
                let compliance = 2.0e-4 + (seg as f32) * 3.0e-4;
                if let Some(idx) = rig.push_secondary(parent, rest, compliance, pos) {
                    parent = idx;
                    pos[1] -= 0.11;
                }
            }
        }
    }

    // 2. Cape trails hanging from Root (2 chains × 4 segments = 8 secondary + 1 pin).
    if let Some(root_pin) = rig.push_pinned(AvatarAnchorKind::Root, root) {
        let cape_offsets: [[f32; 3]; 2] = [[-0.16, -0.08, 0.18], [0.16, -0.08, 0.18]];
        for off in cape_offsets {
            let mut parent = root_pin;
            let first_rest = Vec3::from_array(off).length();
            let mut pos = [root[0] + off[0], root[1] + off[1], root[2] + off[2]];
            for seg in 0..4usize {
                let rest = if seg == 0 { first_rest } else { 0.16 };
                let compliance = 4.0e-4 + (seg as f32) * 4.0e-4;
                if let Some(idx) = rig.push_secondary(parent, rest, compliance, pos) {
                    parent = idx;
                    pos[1] -= 0.16;
                }
            }
        }
    }

    // 3. Sleeve / ribbon chains hanging from LeftHand & RightHand (2 × (3 secondary + 1 pin)).
    for (kind, anchor_pos) in [
        (AvatarAnchorKind::LeftHand, left_hand),
        (AvatarAnchorKind::RightHand, right_hand),
    ] {
        if let Some(hand_pin) = rig.push_pinned(kind, anchor_pos) {
            let mut parent = hand_pin;
            let mut pos = [anchor_pos[0], anchor_pos[1] - 0.09, anchor_pos[2]];
            for seg in 0..3usize {
                let rest = 0.09;
                let compliance = 3.0e-4 + (seg as f32) * 3.0e-4;
                if let Some(idx) = rig.push_secondary(parent, rest, compliance, pos) {
                    parent = idx;
                    pos[1] -= rest;
                }
            }
        }
    }

    snap_to_anchors(&mut rig, anchors);
    rig
}
