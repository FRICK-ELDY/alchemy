//! Desktop locomotion intent helpers (s-694).
//!
//! Guarantees: W/S follow look forward (yaw+pitch); A/D are horizontal strafe;
//! Shift multiplies speed by [`DESKTOP_MOVE_SPRINT_MUL`]; half-speed mode then
//! multiplies by [`DESKTOP_MOVE_HALF_MUL`] (sprint then half). WASD direction is
//! normalized before Space/C (vertical stays additive, pre-s-694 fly feel) and
//! before speed mods.
//! Non-guarantees: XR stick curves; Settings persistence; host speed field.

#![forbid(unsafe_code)]

use glam::Vec3;

use crate::scene::CameraLook;
use crate::world_hit::desktop_look_forward;

/// Shift held: Intent magnitude multiplier after direction normalize (s-694).
pub(super) const DESKTOP_MOVE_SPRINT_MUL: f32 = 2.0;

/// Half-speed toggle ON: applied after sprint (`sprint * 0.5`, s-694).
pub(super) const DESKTOP_MOVE_HALF_MUL: f32 = 0.5;

/// Host `MAX_MOVE_MAGNITUDE` ceiling for user-scale-scaled Intent (s-698 / s-699).
/// Keep equal to XR `MAX_MOVE_FROM_HANDS` / host-server `MAX_MOVE_MAGNITUDE`.
pub(super) const DESKTOP_USER_SCALE_MOVE_CAP: f32 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct DesktopMoveKeys {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
}

/// World-space move vector for Desktop Intent (`move_x/y/z`).
///
/// Speed rule:
/// 1. normalize WASD (look-relative),
/// 2. add Space/C on +Y (additive; not in the WASD unit ball),
/// 3. multiply by `(sprint? 2 : 1) * (half? 0.5 : 1)`,
/// 4. clamp length to that same speed factor so non-sprint W+Space stays ≤1
///    (matches pre-s-694 host unit clamp) while Shift can still reach 2.
pub(super) fn desktop_move_vector(
    look: CameraLook,
    keys: DesktopMoveKeys,
    sprint: bool,
    half_speed: bool,
    user_scale: f32,
) -> Vec3 {
    let forward = desktop_look_forward(look);
    let right = Vec3::new(look.yaw.cos(), 0.0, look.yaw.sin());

    let mut dir = Vec3::ZERO;
    if keys.forward {
        dir += forward;
    }
    if keys.back {
        dir -= forward;
    }
    if keys.right {
        dir += right;
    }
    if keys.left {
        dir -= right;
    }
    if dir.length_squared() > 1e-12 {
        dir = dir.normalize_or_zero();
    }
    // Space/C stay axis-independent (pre-s-694): not folded into the WASD unit ball.
    if keys.up {
        dir.y += 1.0;
    }
    if keys.down {
        dir.y -= 1.0;
    }
    if dir.length_squared() < 1e-12 {
        return Vec3::ZERO;
    }

    let mut speed = 1.0_f32;
    if sprint {
        speed *= DESKTOP_MOVE_SPRINT_MUL;
    }
    if half_speed {
        speed *= DESKTOP_MOVE_HALF_MUL;
    }
    let scale = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    };
    // s-698 / s-699: larger user → larger world Intent deltas (Desktop feet-pivot eye;
    // XR floor compression). Cap matches host `MAX_MOVE_MAGNITUDE`; visual ratio may exceed.
    speed = (speed * scale).min(DESKTOP_USER_SCALE_MOVE_CAP);
    dir *= speed;
    let len = dir.length();
    if len > speed && speed > 0.0 {
        dir *= speed / len;
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(yaw: f32, pitch: f32) -> CameraLook {
        CameraLook { yaw, pitch }
    }

    fn wasd(forward: bool, back: bool, left: bool, right: bool) -> DesktopMoveKeys {
        DesktopMoveKeys {
            forward,
            back,
            left,
            right,
            ..DesktopMoveKeys::default()
        }
    }

    #[test]
    fn w_includes_pitch_up_component() {
        let v = desktop_move_vector(
            look(0.0, std::f32::consts::FRAC_PI_4),
            wasd(true, false, false, false),
            false,
            false,
            1.0,
        );
        assert!(v.y > 0.4, "W with pitch-up must move up, got {v:?}");
        assert!(
            (v.length() - 1.0).abs() < 1e-4,
            "base speed must be unit, got {}",
            v.length()
        );
    }

    #[test]
    fn s_retreats_along_look() {
        let pitch = std::f32::consts::FRAC_PI_6;
        let fwd = desktop_look_forward(look(0.0, pitch));
        let v = desktop_move_vector(
            look(0.0, pitch),
            wasd(false, true, false, false),
            false,
            false,
            1.0,
        );
        assert!(v.dot(fwd) < -0.9, "S must oppose look forward, got {v:?}");
    }

    #[test]
    fn a_d_strafe_is_horizontal() {
        let pitch = 0.7_f32;
        let right = desktop_move_vector(
            look(0.3, pitch),
            wasd(false, false, false, true),
            false,
            false,
            1.0,
        );
        assert!(
            right.y.abs() < 1e-5,
            "D strafe must stay horizontal, got {right:?}"
        );
        let left = desktop_move_vector(
            look(0.3, pitch),
            wasd(false, false, true, false),
            false,
            false,
            1.0,
        );
        assert!(left.y.abs() < 1e-5);
        assert!(right.dot(left) < -0.9);
    }

    #[test]
    fn sprint_then_half_speed_rule() {
        let keys = wasd(true, false, false, false);
        let base = desktop_move_vector(look(0.0, 0.0), keys, false, false, 1.0);
        let sprint = desktop_move_vector(look(0.0, 0.0), keys, true, false, 1.0);
        let half = desktop_move_vector(look(0.0, 0.0), keys, false, true, 1.0);
        let both = desktop_move_vector(look(0.0, 0.0), keys, true, true, 1.0);

        assert!((base.length() - 1.0).abs() < 1e-4);
        assert!((sprint.length() - DESKTOP_MOVE_SPRINT_MUL).abs() < 1e-4);
        assert!((half.length() - DESKTOP_MOVE_HALF_MUL).abs() < 1e-4);
        assert!(
            (both.length() - DESKTOP_MOVE_SPRINT_MUL * DESKTOP_MOVE_HALF_MUL).abs() < 1e-4,
            "half applies after sprint; got {}",
            both.length()
        );
    }

    #[test]
    fn diagonal_normalized_before_sprint() {
        let v = desktop_move_vector(
            look(0.0, 0.0),
            wasd(true, false, false, true),
            true,
            false,
            1.0,
        );
        assert!(
            (v.length() - DESKTOP_MOVE_SPRINT_MUL).abs() < 1e-4,
            "diagonal+sprint must be sprint mul after normalize, got {}",
            v.length()
        );
    }

    #[test]
    fn space_additive_then_clamped_to_speed_cap() {
        let keys = DesktopMoveKeys {
            forward: true,
            up: true,
            ..DesktopMoveKeys::default()
        };
        let base = desktop_move_vector(look(0.0, 0.0), keys, false, false, 1.0);
        assert!(
            (base.length() - 1.0).abs() < 1e-4,
            "non-sprint W+Space must stay ≤1 (pre-s-694 host unit clamp), got {}",
            base.length()
        );
        assert!(base.y > 0.5, "vertical component must remain, got {base:?}");

        let sprint = desktop_move_vector(look(0.0, 0.0), keys, true, false, 1.0);
        assert!(
            (sprint.length() - DESKTOP_MOVE_SPRINT_MUL).abs() < 1e-4,
            "sprint W+Space must cap at sprint mul, got {}",
            sprint.length()
        );
    }

    #[test]
    fn user_scale_scales_move_intent() {
        let keys = wasd(true, false, false, false);
        let base = desktop_move_vector(look(0.0, 0.0), keys, false, false, 1.0);
        let scaled = desktop_move_vector(look(0.0, 0.0), keys, false, false, 2.0);
        let capped = desktop_move_vector(look(0.0, 0.0), keys, false, false, 10.0);
        assert!((base.length() - 1.0).abs() < 1e-4);
        assert!((scaled.length() - 2.0).abs() < 1e-4);
        assert!((capped.length() - DESKTOP_USER_SCALE_MOVE_CAP).abs() < 1e-4);
    }
}
