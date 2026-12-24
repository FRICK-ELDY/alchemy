//! Narrow-phase collider geometry and quaternion helpers for Formula contact/gaze triggers (s-1112).
//!
//! Guarantees:
//! - Pure math, zero allocations, fail-closed on non-finite values or degenerate quaternions.
//! - Performs world-coordinate subtraction in `f64` before narrowing to `f32` to preserve accuracy
//!   at large scene coordinates.

use alchemy_shared_sim::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

/// Narrow-phase refinement for LBVH overlap pairs (eliminates AABB corner false positives for
/// Sphere-Sphere and Sphere-OBB pairs such as `user_root` sensor vs rotated door OBB).
pub(super) fn rows_narrow_overlap(sheet: &EpochSheet, row_a: u32, row_b: u32) -> bool {
    let ia = row_a as usize;
    let ib = row_b as usize;
    if ia >= sheet.len() || ib >= sheet.len() {
        return false;
    }
    let ma = sheet.readiness[ia];
    let mb = sheet.readiness[ib];
    if ma.contains(ReadinessMask::TOMBSTONE)
        || mb.contains(ReadinessMask::TOMBSTONE)
        || !ma.is_ready(ReadinessMask::COLLIDER)
        || !mb.is_ready(ReadinessMask::COLLIDER)
    {
        return false;
    }
    let xfa = &sheet.world_transforms[ia];
    let xfb = &sheet.world_transforms[ib];
    if !xfa.is_finite()
        || !xfb.is_finite()
        || normalize_quat_strict(xfa.rotation).is_none()
        || normalize_quat_strict(xfb.rotation).is_none()
    {
        return false;
    }
    let sa = &sheet.colliders[ia];
    let sb = &sheet.colliders[ib];

    match (sa.shape_type, sb.shape_type) {
        (ColliderShape::SPHERE, ColliderShape::SPHERE) => {
            let Some((ca, ra)) = world_sphere(xfa, sa) else {
                return false;
            };
            let Some((cb, rb)) = world_sphere(xfb, sb) else {
                return false;
            };
            let dx = (ca[0] - cb[0]) as f32;
            let dy = (ca[1] - cb[1]) as f32;
            let dz = (ca[2] - cb[2]) as f32;
            let r_sum = ra + rb;
            dx * dx + dy * dy + dz * dz <= r_sum * r_sum
        }
        (ColliderShape::SPHERE, ColliderShape::BOX) => sphere_obb_overlap(xfa, sa, xfb, sb),
        (ColliderShape::BOX, ColliderShape::SPHERE) => sphere_obb_overlap(xfb, sb, xfa, sa),
        // LBVH already verified rotated-OBB world AABB overlap for remaining collider pairs.
        _ => true,
    }
}

fn world_sphere(xf: &WorldTransformf64, shape: &ColliderShape) -> Option<([f64; 3], f32)> {
    let base_r = shape.extents[0];
    if !(base_r.is_finite() && base_r > 0.0) || !shape.offset.iter().all(|v| v.is_finite()) {
        return None;
    }
    let s = sanitized_scale(xf.scale);
    let max_scale = s[0].abs().max(s[1].abs()).max(s[2].abs());
    let r = base_r * max_scale;
    if !(r.is_finite() && r > 0.0) {
        return None;
    }
    let q = normalize_quat_strict(xf.rotation)?;
    let rot_off = quat_rotate(
        q,
        [
            shape.offset[0] * s[0],
            shape.offset[1] * s[1],
            shape.offset[2] * s[2],
        ],
    );
    Some((
        [
            xf.position[0] + f64::from(rot_off[0]),
            xf.position[1] + f64::from(rot_off[1]),
            xf.position[2] + f64::from(rot_off[2]),
        ],
        r,
    ))
}

fn sphere_obb_overlap(
    sphere_xf: &WorldTransformf64,
    sphere_shape: &ColliderShape,
    box_xf: &WorldTransformf64,
    box_shape: &ColliderShape,
) -> bool {
    let Some((sphere_center, r)) = world_sphere(sphere_xf, sphere_shape) else {
        return false;
    };
    if !box_shape.extents.iter().all(|&v| v.is_finite() && v > 0.0)
        || !box_shape.offset.iter().all(|v| v.is_finite())
    {
        return false;
    }
    let Some(q) = normalize_quat_strict(box_xf.rotation) else {
        return false;
    };
    let s = sanitized_scale(box_xf.scale);
    let rot_offset = quat_rotate(
        q,
        [
            box_shape.offset[0] * s[0],
            box_shape.offset[1] * s[1],
            box_shape.offset[2] * s[2],
        ],
    );
    // Subtract in f64 before narrowing to f32 to preserve precision at large world coordinates.
    let rel = [
        (sphere_center[0] - (box_xf.position[0] + f64::from(rot_offset[0]))) as f32,
        (sphere_center[1] - (box_xf.position[1] + f64::from(rot_offset[1]))) as f32,
        (sphere_center[2] - (box_xf.position[2] + f64::from(rot_offset[2]))) as f32,
    ];
    let half = [
        box_shape.extents[0] * s[0].abs(),
        box_shape.extents[1] * s[1].abs(),
        box_shape.extents[2] * s[2].abs(),
    ];
    let q_conj = [-q[0], -q[1], -q[2], q[3]];
    let local_p = quat_rotate(q_conj, rel);
    let dx = local_p[0] - local_p[0].clamp(-half[0], half[0]);
    let dy = local_p[1] - local_p[1].clamp(-half[1], half[1]);
    let dz = local_p[2] - local_p[2].clamp(-half[2], half[2]);
    dx * dx + dy * dy + dz * dz <= r * r
}

#[inline]
pub(super) fn normalize_quat_strict(q_raw: [f32; 4]) -> Option<[f32; 4]> {
    let len_sq =
        q_raw[0] * q_raw[0] + q_raw[1] * q_raw[1] + q_raw[2] * q_raw[2] + q_raw[3] * q_raw[3];
    if !len_sq.is_finite() || len_sq <= 1e-12 {
        return None;
    }
    let inv = len_sq.sqrt().recip();
    Some([
        q_raw[0] * inv,
        q_raw[1] * inv,
        q_raw[2] * inv,
        q_raw[3] * inv,
    ])
}

#[inline]
fn sanitized_scale(raw: [f32; 3]) -> [f32; 3] {
    [
        if raw[0].is_finite() && raw[0].abs() > 1e-6 {
            raw[0]
        } else {
            1.0
        },
        if raw[1].is_finite() && raw[1].abs() > 1e-6 {
            raw[1]
        } else {
            1.0
        },
        if raw[2].is_finite() && raw[2].abs() > 1e-6 {
            raw[2]
        } else {
            1.0
        },
    ]
}

/// Rotate vector `v` by unit quaternion `q = [x, y, z, w]`.
#[inline]
pub(super) fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
    let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
    let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
    [
        v[0] + q[3] * tx + (q[1] * tz - q[2] * ty),
        v[1] + q[3] * ty + (q[2] * tx - q[0] * tz),
        v[2] + q[3] * tz + (q[0] * ty - q[1] * tx),
    ]
}
