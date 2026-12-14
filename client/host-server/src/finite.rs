//! Input sanitization (Slice D / x0011 / x0021 / x0030 / x0041 / x00af).
//!
//! Guarantees: non-finite move_* / aim_* / release_* never reach physics; move magnitude
//! capped to [`MAX_MOVE_MAGNITUDE`] (Desktop Shift sprint · s-694 and XR dual-stick
//! stack may send up to 2.0; values above are projected onto the sphere);
//! Grab start requires player↔entity within [`MAX_GRAB_START_DISTANCE`];
//! hold aim / hold offset use **the same** radius (not a separate budget);
//! release velocities are clamped (`sanitize_release_velocity`) before overlay store.
//! Non-guarantees: Intent Hz (see `intent_rate` / x0040); Steal; automatic controller
//! wrist-roll follow (explicit `grab_rot_*` IS sanitized and applied while held; #562);
//! throw impulse apply from stored release (x00af stores on overlay only);
//! final entity pose reprojected to ≤MAX (P1-6 allows up to ~2·MAX = aim球+offset).

use alchemy_protocol::{
    clamp_release_velocity, InputEvent, RELEASE_ANGULAR_SPEED_MAX, RELEASE_LINEAR_SPEED_MAX,
};

/// Protocol contract: move_* are typically ~-1..1; Desktop Shift sprint may reach 2.0 (s-694).
/// Host clamps to this sphere (values above are projected onto it).
pub const MAX_MOVE_MAGNITUDE: f32 = 2.0;

/// Grab start gate, hold aim, and hold offset share this one SSoT (x0030 / x0041).
/// Name keeps x0021 call sites; value is always [`alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE`].
pub use alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE as MAX_GRAB_START_DISTANCE;

/// Returns true when all spatial fields are finite (not NaN / Inf).
pub fn input_event_is_finite(event: &InputEvent) -> bool {
    event.move_x.is_finite()
        && event.move_y.is_finite()
        && event.move_z.is_finite()
        && event.aim_x.is_finite()
        && event.aim_y.is_finite()
        && event.aim_z.is_finite()
        && event.release_vx.is_finite()
        && event.release_vy.is_finite()
        && event.release_vz.is_finite()
        && event.release_wx.is_finite()
        && event.release_wy.is_finite()
        && event.release_wz.is_finite()
        && event.grab_rot_x.is_finite()
        && event.grab_rot_y.is_finite()
        && event.grab_rot_z.is_finite()
        && event.grab_rot_w.is_finite()
}

/// Validates and normalizes an optional wire Grab rotation quaternion (xyzw; #562).
///
/// Returns `None` when unset (proto3 all-zero / near-zero norm) or non-finite so callers
/// leave the entity's existing rotation untouched.
pub fn sanitize_grab_rotation(rot: [f32; 4]) -> Option<[f32; 4]> {
    if !rot.iter().all(|v| v.is_finite()) {
        return None;
    }
    let len_sq = f64::from(rot[0]).powi(2)
        + f64::from(rot[1]).powi(2)
        + f64::from(rot[2]).powi(2)
        + f64::from(rot[3]).powi(2);
    if !len_sq.is_finite() || len_sq <= 1e-12 {
        return None;
    }
    let inv = 1.0 / len_sq.sqrt();
    let out = [
        (f64::from(rot[0]) * inv) as f32,
        (f64::from(rot[1]) * inv) as f32,
        (f64::from(rot[2]) * inv) as f32,
        (f64::from(rot[3]) * inv) as f32,
    ];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// Clamp Intent release velocities in place (x00af). Non-finite → zero.
pub fn sanitize_release_velocity(event: &mut InputEvent) {
    let (lin, ang) = clamp_release_velocity(
        [event.release_vx, event.release_vy, event.release_vz],
        [event.release_wx, event.release_wy, event.release_wz],
        RELEASE_LINEAR_SPEED_MAX,
        RELEASE_ANGULAR_SPEED_MAX,
    );
    event.release_vx = lin[0];
    event.release_vy = lin[1];
    event.release_vz = lin[2];
    event.release_wx = ang[0];
    event.release_wy = ang[1];
    event.release_wz = ang[2];
}

/// Project `(x,y,z)` onto a ball of radius `max` about the origin (f64 length).
fn clamp_vec_length(x: f32, y: f32, z: f32, max: f32) -> (f32, f32, f32) {
    if !(x.is_finite() && y.is_finite() && z.is_finite() && max.is_finite() && max >= 0.0) {
        return (0.0, 0.0, 0.0);
    }
    let max64 = max as f64;
    let len = ((x as f64).powi(2) + (y as f64).powi(2) + (z as f64).powi(2)).sqrt();
    if len > max64 && len > 0.0 {
        let s = max64 / len;
        (
            (x as f64 * s) as f32,
            (y as f64 * s) as f32,
            (z as f64 * s) as f32,
        )
    } else {
        (x, y, z)
    }
}

/// Project move onto the [`MAX_MOVE_MAGNITUDE`] ball (identity when already inside).
///
/// Length is computed in `f64` so values like `1e30` do not overflow `f32` squares to Inf.
pub fn clamp_move_vector(mx: f32, my: f32, mz: f32) -> (f32, f32, f32) {
    clamp_vec_length(mx, my, mz, MAX_MOVE_MAGNITUDE)
}

/// True when player (user_root) and entity are within Grab start distance.
/// Computed in `f64` so long-range distances do not overflow `f32` squares (#562).
pub fn within_grab_start_distance(player: (f32, f32, f32), entity: (f32, f32, f32)) -> bool {
    let dx = f64::from(player.0) - f64::from(entity.0);
    let dy = f64::from(player.1) - f64::from(entity.1);
    let dz = f64::from(player.2) - f64::from(entity.2);
    let dist_sq = dx * dx + dy * dy + dz * dz;
    let max = f64::from(MAX_GRAB_START_DISTANCE);
    dist_sq.is_finite() && dist_sq <= max * max
}

/// Clamp hold aim so `|aim - user_root| ≤ [`MAX_GRAB_START_DISTANCE`]` (x0041).
pub fn clamp_hold_aim(user_root: (f32, f32, f32), aim: (f32, f32, f32)) -> (f32, f32, f32) {
    let (dx, dy, dz) = clamp_vec_length(
        aim.0 - user_root.0,
        aim.1 - user_root.1,
        aim.2 - user_root.2,
        MAX_GRAB_START_DISTANCE,
    );
    (user_root.0 + dx, user_root.1 + dy, user_root.2 + dz)
}

/// Cap Grab hold offset length to [`MAX_GRAB_START_DISTANCE`] (x0041; same meter as start).
pub fn clamp_hold_offset(ox: f32, oy: f32, oz: f32) -> (f32, f32, f32) {
    clamp_vec_length(ox, oy, oz, MAX_GRAB_START_DISTANCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(x: f32, y: f32, z: f32) -> InputEvent {
        InputEvent {
            room_token: "t".into(),
            client_time_ms: 0,
            move_x: x,
            move_y: y,
            move_z: z,
            buttons: 0,
            grab_entity_id: 0,
            aim_x: 0.0,
            aim_y: 0.0,
            aim_z: 0.0,
            leave: false,
            session_pub: vec![],
            intent_seq: 0,
            intent_sig: vec![],
            ..Default::default()
        }
    }

    #[test]
    fn accepts_finite() {
        assert!(input_event_is_finite(&sample(1.0, -0.5, 0.0)));
    }

    #[test]
    fn rejects_nan() {
        assert!(!input_event_is_finite(&sample(f32::NAN, 0.0, 0.0)));
    }

    #[test]
    fn rejects_inf() {
        assert!(!input_event_is_finite(&sample(0.0, f32::INFINITY, 0.0)));
        assert!(!input_event_is_finite(&sample(0.0, 0.0, f32::NEG_INFINITY)));
    }

    #[test]
    fn rejects_non_finite_aim() {
        let mut e = sample(0.0, 0.0, 0.0);
        e.aim_y = f32::NAN;
        assert!(!input_event_is_finite(&e));
    }

    #[test]
    fn rejects_non_finite_release() {
        let mut e = sample(0.0, 0.0, 0.0);
        e.release_vx = f32::INFINITY;
        assert!(!input_event_is_finite(&e));
    }

    #[test]
    fn sanitize_release_clamps_oversize() {
        let mut e = sample(0.0, 0.0, 0.0);
        e.release_vx = 100.0;
        e.release_wy = 80.0;
        sanitize_release_velocity(&mut e);
        assert!((e.release_vx - RELEASE_LINEAR_SPEED_MAX).abs() < 1e-5);
        assert!((e.release_wy - RELEASE_ANGULAR_SPEED_MAX).abs() < 1e-5);
    }

    #[test]
    fn clamp_move_leaves_unit_vector() {
        let (x, y, z) = clamp_move_vector(1.0, 0.0, 0.0);
        assert!((x - 1.0).abs() < 1e-6 && y == 0.0 && z == 0.0);
    }

    #[test]
    fn clamp_move_leaves_desktop_sprint_magnitude() {
        // s-694: Shift sprint Intent may be magnitude 2.0 and must not be normalized away.
        let (x, y, z) = clamp_move_vector(MAX_MOVE_MAGNITUDE, 0.0, 0.0);
        assert!((x - MAX_MOVE_MAGNITUDE).abs() < 1e-6 && y == 0.0 && z == 0.0);
    }

    #[test]
    fn clamp_move_normalizes_huge_magnitude() {
        let (x, y, z) = clamp_move_vector(1e30, 0.0, 0.0);
        let len = (x * x + y * y + z * z).sqrt();
        assert!(
            (len - MAX_MOVE_MAGNITUDE).abs() < 1e-5,
            "len={len} ({x},{y},{z})"
        );
        assert!(x.is_finite() && y.is_finite() && z.is_finite());
    }

    #[test]
    fn grab_distance_gate() {
        let max = MAX_GRAB_START_DISTANCE;
        assert!(within_grab_start_distance(
            (0.0, 0.0, 0.0),
            (max * 0.5, 0.0, 0.0)
        ));
        assert!(within_grab_start_distance((0.0, 0.0, 0.0), (max, 0.0, 0.0)));
        assert!(!within_grab_start_distance(
            (0.0, 0.0, 0.0),
            (max * 1.1, 0.0, 0.0)
        ));
    }

    #[test]
    fn clamp_hold_aim_projects_onto_sphere() {
        let root = (0.0, 0.0, 0.0);
        let max = MAX_GRAB_START_DISTANCE;
        let inside = clamp_hold_aim(root, (3.0, 0.0, 0.0));
        assert!((inside.0 - 3.0).abs() < 1e-5);

        let far = clamp_hold_aim(root, (max * 20.0, 0.0, 0.0));
        let len = (far.0 * far.0 + far.1 * far.1 + far.2 * far.2).sqrt();
        assert!((len - max).abs() < 1e-2, "len={len} far={far:?}");
        assert!(far.0 > 0.0 && far.1.abs() < 1e-5 && far.2.abs() < 1e-5);
    }

    #[test]
    fn clamp_hold_aim_huge_does_not_overflow() {
        let root = (1.0, 2.0, 3.0);
        let far = clamp_hold_aim(root, (1e30, 2.0, 3.0));
        assert!(far.0.is_finite() && far.1.is_finite() && far.2.is_finite());
        let dx = far.0 - root.0;
        let dy = far.1 - root.1;
        let dz = far.2 - root.2;
        let len = ((dx as f64).powi(2) + (dy as f64).powi(2) + (dz as f64).powi(2)).sqrt();
        assert!((len - MAX_GRAB_START_DISTANCE as f64).abs() < 1e-2);
    }

    #[test]
    fn clamp_hold_offset_caps_length() {
        let max = MAX_GRAB_START_DISTANCE;
        let (ox, oy, oz) = clamp_hold_offset(max * 2.5, 0.0, 0.0);
        let len = (ox * ox + oy * oy + oz * oz).sqrt();
        assert!((len - max).abs() < 1e-2);
        let short = clamp_hold_offset(1.0, 0.0, 0.0);
        assert!((short.0 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_non_finite_grab_rot_and_sanitizes_quat() {
        let mut e = sample(0.0, 0.0, 0.0);
        e.grab_rot_w = f32::NAN;
        assert!(!input_event_is_finite(&e));
        assert_eq!(sanitize_grab_rotation([0.0, 0.0, 0.0, 0.0]), None);
        assert_eq!(sanitize_grab_rotation([f32::NAN, 0.0, 0.0, 1.0]), None);
        let q = sanitize_grab_rotation([0.0, 2.0, 0.0, 2.0]).expect("normalizes");
        let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        assert!((len - 1.0).abs() < 1e-5);
        assert!((q[1] - q[3]).abs() < 1e-5);
    }
}
