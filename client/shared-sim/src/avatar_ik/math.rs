//! Safe quaternion / vector primitives and 2-Bone Analytical IK with anti-flip pole stabilization
//! (s-1151).

use glam::{Quat, Vec3};

use super::profile::MIN_BONE_LENGTH_M;

const EPS_LEN_SQ: f32 = 1e-10;
/// Slight under-stretch ratio (`< 1.0`) prevents full-extension singular flips.
const MAX_STRETCH_RATIO: f32 = 0.998;
/// Minimum bend angle (radians) at near-full extension to keep pole plane well-defined.
const MIN_HINGE_RAD: f32 = 0.015;
/// Maximum natural knee/elbow flexion angle (radians, ~155 deg).
const MAX_HINGE_RAD: f32 = 2.70;

/// Sanitize a quaternion fail-closed to a finite, unit-length quaternion (`Quat::IDENTITY` on bad input).
#[inline]
#[must_use]
pub fn sanitize_quat(q: Quat) -> Quat {
    if !q.is_finite() {
        return Quat::IDENTITY;
    }
    let len_sq = q.length_squared();
    if !len_sq.is_finite() || len_sq <= EPS_LEN_SQ {
        return Quat::IDENTITY;
    }
    let norm = q.normalize();
    if norm.is_finite() && norm.is_normalized() {
        norm
    } else {
        Quat::IDENTITY
    }
}

/// Normalize `v` fail-closed, returning `fallback` when `v` is non-finite or near-zero.
#[inline]
#[must_use]
pub fn safe_normalize(v: Vec3, fallback: Vec3) -> Vec3 {
    if !v.is_finite() {
        return fallback;
    }
    let len_sq = v.length_squared();
    if !len_sq.is_finite() || len_sq <= EPS_LEN_SQ {
        return fallback;
    }
    let n = v / len_sq.sqrt();
    if n.is_finite() {
        n
    } else {
        fallback
    }
}

/// Compute the shortest-arc rotation aligning unit vector `from` to `to`, fail-closed on
/// antiparallel or degenerate inputs.
#[inline]
#[must_use]
pub fn safe_rotation_arc(from: Vec3, to: Vec3, antiparallel_axis: Vec3) -> Quat {
    let f = safe_normalize(from, Vec3::Y);
    let t = safe_normalize(to, Vec3::Y);
    let dot = f.dot(t).clamp(-1.0, 1.0);
    if dot > 1.0 - 1e-6 {
        return Quat::IDENTITY;
    }
    if dot < -1.0 + 1e-6 {
        let axis = safe_normalize(
            antiparallel_axis - f * antiparallel_axis.dot(f),
            any_perpendicular(f),
        );
        return sanitize_quat(Quat::from_axis_angle(axis, core::f32::consts::PI));
    }
    sanitize_quat(Quat::from_rotation_arc(f, t))
}

#[inline]
fn any_perpendicular(n: Vec3) -> Vec3 {
    let cand = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    safe_normalize(n.cross(cand), Vec3::Z)
}

/// Result of [`solve_two_bone_ik`] in the solver's working space (avatar-local).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TwoBoneResult {
    /// Solved upper-bone orientation (world/avatar-local rotation from rest pose).
    pub upper_rot: Quat,
    /// Solved lower-bone orientation (world/avatar-local rotation from rest pose).
    pub lower_rot: Quat,
    /// Solved mid-joint (elbow / knee) position.
    pub mid_pos: Vec3,
    /// Solved end-effector (wrist / ankle) position (clamped to reach).
    pub end_pos: Vec3,
    /// Stabilized pole direction for next-frame continuity.
    pub stabilized_pole: Vec3,
}

/// Solve an analytical 2-bone IK chain (arm or leg) with reach clamping, unilateral hinge
/// flexion (anti-hyperextension), and pole-vector stabilization against sudden flips.
///
/// All positions and directions are in avatar-local space.
/// - `rest_bone_dir`: unit direction along which both limb segments point in rest pose
///   (e.g., `-Y` for legs, `-X` for left arm, `+X` for right arm).
/// - `preferred_pole`: desired bend direction (e.g., `-Z` for knees, rear-outward for elbows).
/// - `prev_pole`: previous frame's stabilized pole direction for hysteresis / anti-flip continuity.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn solve_two_bone_ik(
    root_pos: Vec3,
    target_pos: Vec3,
    upper_len: f32,
    lower_len: f32,
    rest_bone_dir: Vec3,
    preferred_pole: Vec3,
    prev_pole: Vec3,
) -> TwoBoneResult {
    let l1 = if upper_len.is_finite() && upper_len >= MIN_BONE_LENGTH_M {
        upper_len
    } else {
        MIN_BONE_LENGTH_M
    };
    let l2 = if lower_len.is_finite() && lower_len >= MIN_BONE_LENGTH_M {
        lower_len
    } else {
        MIN_BONE_LENGTH_M
    };
    let rest_dir = safe_normalize(rest_bone_dir, Vec3::NEG_Y);
    let safe_root = if root_pos.is_finite() {
        root_pos
    } else {
        Vec3::ZERO
    };
    let safe_target = if target_pos.is_finite() {
        target_pos
    } else {
        safe_root + rest_dir * (l1 + l2)
    };

    let to_target = safe_target - safe_root;
    let raw_dist = to_target.length();
    let target_dir = if raw_dist.is_finite() && raw_dist > 1e-5 {
        to_target / raw_dist
    } else {
        rest_dir
    };

    // Clamp distance to reachable annulus to prevent NaN and singular full-extension flips.
    let min_reach = (l1 - l2).abs() + 0.005 * (l1 + l2);
    let max_reach = (l1 + l2) * MAX_STRETCH_RATIO;
    let d = if raw_dist.is_finite() {
        raw_dist.clamp(min_reach, max_reach)
    } else {
        max_reach
    };

    // Stabilize pole perpendicular to `target_dir`, falling back to `prev_pole` when collinear.
    let pref = safe_normalize(preferred_pole, Vec3::NEG_Z);
    let prev = safe_normalize(prev_pole, pref);

    let proj_pref = pref - target_dir * pref.dot(target_dir);
    let proj_prev = prev - target_dir * prev.dot(target_dir);

    let pole_dir = if proj_pref.length_squared() > 1e-4 {
        let p = proj_pref.normalize();
        // Smoothly resist sudden >120 deg pole inversions against previous frame.
        if proj_prev.length_squared() > 1e-4 {
            let prev_n = proj_prev.normalize();
            if p.dot(prev_n) < -0.5 {
                safe_normalize(prev_n * 0.75 + p * 0.25, prev_n)
            } else {
                p
            }
        } else {
            p
        }
    } else if proj_prev.length_squared() > 1e-4 {
        proj_prev.normalize()
    } else {
        any_perpendicular(target_dir)
    };

    // Law of cosines: angle at root between target_dir and upper segment.
    let cos_root = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
    let root_angle = cos_root.acos();

    // Unilateral hinge angle at mid joint (0 = straight, >0 = bent toward pole_dir).
    let cos_mid = ((l1 * l1 + l2 * l2 - d * d) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
    let interior_mid = cos_mid.acos();
    let bend_angle = (core::f32::consts::PI - interior_mid).clamp(MIN_HINGE_RAD, MAX_HINGE_RAD);

    // Recompute effective root angle if bend_angle was clamped so geometry stays consistent.
    let clamped_cos_interior = (core::f32::consts::PI - bend_angle).cos();
    let eff_d = (l1 * l1 + l2 * l2 - 2.0 * l1 * l2 * clamped_cos_interior)
        .max(1e-8)
        .sqrt();
    let eff_root_angle = if (bend_angle - (core::f32::consts::PI - interior_mid)).abs() > 1e-4 {
        ((l1 * l1 + eff_d * eff_d - l2 * l2) / (2.0 * l1 * eff_d))
            .clamp(-1.0, 1.0)
            .acos()
    } else {
        root_angle
    };

    let upper_dir = safe_normalize(
        target_dir * eff_root_angle.cos() + pole_dir * eff_root_angle.sin(),
        target_dir,
    );
    let mid_pos = safe_root + upper_dir * l1;
    let end_pos = safe_root + target_dir * eff_d;
    let lower_dir = safe_normalize(end_pos - mid_pos, target_dir);

    let hinge_axis = safe_normalize(upper_dir.cross(pole_dir), any_perpendicular(upper_dir));
    let upper_rot = safe_rotation_arc(rest_dir, upper_dir, hinge_axis);
    let lower_rot = safe_rotation_arc(rest_dir, lower_dir, hinge_axis);

    TwoBoneResult {
        upper_rot: sanitize_quat(upper_rot),
        lower_rot: sanitize_quat(lower_rot),
        mid_pos,
        end_pos,
        stabilized_pole: pole_dir,
    }
}

/// Extract yaw angle (radians, convention: forward = `-Z`, `+yaw` turns right toward `+X`)
/// from a world-space horizontal forward vector.
#[inline]
#[must_use]
pub fn yaw_from_forward(forward: Vec3) -> f32 {
    if !forward.is_finite() {
        return 0.0;
    }
    let xz_sq = forward.x * forward.x + forward.z * forward.z;
    if xz_sq <= EPS_LEN_SQ {
        return 0.0;
    }
    let yaw = forward.x.atan2(-forward.z);
    if yaw.is_finite() {
        yaw
    } else {
        0.0
    }
}

/// Shortest signed angular delta `to - from` wrapped into `[-PI, PI]`.
#[inline]
#[must_use]
pub fn wrap_angle_delta(from: f32, to: f32) -> f32 {
    if !(from.is_finite() && to.is_finite()) {
        return 0.0;
    }
    let mut d = (to - from) % core::f32::consts::TAU;
    if d > core::f32::consts::PI {
        d -= core::f32::consts::TAU;
    } else if d < -core::f32::consts::PI {
        d += core::f32::consts::TAU;
    }
    d
}

/// Exponential damping factor `1 - exp(-rate * dt)` safe for `dt == 0`.
#[inline]
#[must_use]
pub fn exp_smooth_alpha(rate: f32, dt: f32) -> f32 {
    if !(rate.is_finite() && dt.is_finite()) || rate <= 0.0 || dt <= 0.0 {
        return 0.0;
    }
    (1.0 - (-rate * dt).exp()).clamp(0.0, 1.0)
}
