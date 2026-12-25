//! Input derivation helpers converting client-local Desktop, XR, and Remote poses into [`IkInput`].

use crate::scene::pose_uniforms::{CameraLook, EntityPose};
use alchemy_shared_sim::avatar_ik::{
    sanitize_quat, FullBodyTrackers, IkInput, IkMode, IkPoseTarget,
};
use glam::{Quat, Vec3};

use super::anchors::{is_anchor_pos_safe, LocalXrAvatarAnchors};

pub(super) const DEFAULT_EYE_TO_FLOOR_M: f32 = 1.60;

/// Derive a Desktop [`IkInput`] from display eye pose, camera look, and uniform user scale.
#[must_use]
pub fn derive_local_desktop_ik_input(
    eye_pose: EntityPose,
    look: CameraLook,
    user_scale: f32,
) -> Option<IkInput> {
    if !eye_pose.is_draw_safe() || !look.yaw.is_finite() || !look.pitch.is_finite() {
        return None;
    }
    let head_pos = eye_pose.position();
    if !is_anchor_pos_safe(head_pos.to_array()) {
        return None;
    }
    let s = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let pitch = look.pitch.clamp(-1.54, 1.54);
    let yaw_rot = sanitize_quat(Quat::from_rotation_y(-look.yaw));
    let head_rot = sanitize_quat(yaw_rot * Quat::from_rotation_x(pitch));
    let look_dir = Vec3::new(
        look.yaw.sin() * pitch.cos(),
        pitch.sin(),
        -look.yaw.cos() * pitch.cos(),
    );
    let floor_y = head_pos.y - DEFAULT_EYE_TO_FLOOR_M * s;
    let root_pos = Vec3::new(head_pos.x, floor_y, head_pos.z);

    // Match `avatar_world` rotation (`user_root_pose.rotation()`) so camera yaw turns the torso.
    Some(IkInput {
        mode: IkMode::Desktop,
        root_pos,
        root_rot: sanitize_quat(eye_pose.rotation()),
        head: IkPoseTarget::new(head_pos, head_rot),
        left_hand: None,
        right_hand: None,
        trackers: FullBodyTrackers::default(),
        floor_y,
        grounded: true,
        look_dir: Some(look_dir),
        user_scale: s,
    })
}

/// Derive a VR 3-Point [`IkInput`] from XR-tracked world-space [`LocalXrAvatarAnchors`].
///
/// `avatar_root_rot` must match the renderer's `avatar_world` rotation (typically
/// `user_root_pose.rotation()`, without HMD pitch/roll) so head pitch/roll never tilts the body.
#[must_use]
pub fn derive_local_xr_ik_input(xr: &LocalXrAvatarAnchors, avatar_root_rot: Quat) -> IkInput {
    let head_pos = Vec3::from_array(xr.input.head);
    let root_pos = Vec3::new(head_pos.x, xr.floor_y, head_pos.z);
    let left_hand = xr
        .left_hand_rot
        .map(|rot| IkPoseTarget::new(Vec3::from_array(xr.input.left_hand), sanitize_quat(rot)));
    let right_hand = xr
        .right_hand_rot
        .map(|rot| IkPoseTarget::new(Vec3::from_array(xr.input.right_hand), sanitize_quat(rot)));

    IkInput {
        mode: IkMode::VrThreePoint,
        root_pos,
        root_rot: sanitize_quat(avatar_root_rot),
        head: IkPoseTarget::new(head_pos, sanitize_quat(xr.head_rot)),
        left_hand,
        right_hand,
        trackers: FullBodyTrackers::default(),
        floor_y: xr.floor_y,
        grounded: true,
        look_dir: None,
        user_scale: xr.user_scale,
    }
}

/// Derive a Desktop/Presence [`IkInput`] for a remote avatar from its synced `user_root` pose.
#[must_use]
pub fn derive_remote_ik_input(pose: EntityPose) -> Option<IkInput> {
    if !pose.is_draw_safe() {
        return None;
    }
    let head_pos = pose.position();
    if !is_anchor_pos_safe(head_pos.to_array()) {
        return None;
    }
    let s = if pose.scale().y.is_finite() && pose.scale().y > 0.0 {
        pose.scale().y.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let head_rot = sanitize_quat(pose.rotation());
    let floor_y = head_pos.y - DEFAULT_EYE_TO_FLOOR_M * s;
    let root_pos = Vec3::new(head_pos.x, floor_y, head_pos.z);
    let look_dir = head_rot * Vec3::NEG_Z;

    Some(IkInput {
        mode: IkMode::Desktop,
        root_pos,
        root_rot: head_rot,
        head: IkPoseTarget::new(head_pos, head_rot),
        left_hand: None,
        right_hand: None,
        trackers: FullBodyTrackers::default(),
        floor_y,
        grounded: true,
        look_dir: Some(look_dir),
        user_scale: s,
    })
}
