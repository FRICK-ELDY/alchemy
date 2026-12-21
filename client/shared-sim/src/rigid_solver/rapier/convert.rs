//! Value sanitization and `EpochSheet` ↔ `rapier3d` primitive conversions.

use rapier3d::na::{Quaternion, UnitQuaternion, Vector3};
use rapier3d::prelude::{Isometry, SharedShape};

use crate::tape::ColliderShape;

#[inline]
pub(super) fn collider_is_valid(shape: Option<ColliderShape>) -> bool {
    let Some(s) = shape else {
        return false;
    };
    match s.shape_type {
        ColliderShape::BOX => {
            let [hx, hy, hz] = s.extents;
            let [ox, oy, oz] = s.offset;
            hx.is_finite()
                && hy.is_finite()
                && hz.is_finite()
                && hx > 0.0
                && hy > 0.0
                && hz > 0.0
                && ox.is_finite()
                && oy.is_finite()
                && oz.is_finite()
        }
        ColliderShape::SPHERE => {
            let r = s.extents[0];
            r.is_finite() && r > 0.0
        }
        ColliderShape::CONE => {
            let r = s.extents[0];
            let hh = s.extents[1];
            let [ox, oy, oz] = s.offset;
            r.is_finite()
                && r > 0.0
                && hh.is_finite()
                && hh > 0.0
                && ox.is_finite()
                && oy.is_finite()
                && oz.is_finite()
        }
        _ => false,
    }
}

#[inline]
pub(super) fn sanitize_gravity_scale(v: Option<f32>) -> f32 {
    match v {
        Some(g)
            if g.is_finite()
                && (crate::RIGID_BODY_GRAVITY_SCALE_MIN..=crate::RIGID_BODY_GRAVITY_SCALE_MAX)
                    .contains(&g) =>
        {
            g
        }
        _ => crate::RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    }
}

#[inline]
pub(super) fn sanitize_linear_damping(v: Option<f32>) -> f32 {
    match v {
        Some(d)
            if d.is_finite()
                && (crate::RIGID_BODY_LINEAR_DAMPING_MIN
                    ..=crate::RIGID_BODY_LINEAR_DAMPING_MAX)
                    .contains(&d) =>
        {
            d
        }
        _ => crate::RIGID_BODY_DEFAULT_LINEAR_DAMPING,
    }
}

#[inline]
pub(super) fn shape_from_collider(shape: Option<ColliderShape>) -> Option<SharedShape> {
    let s = shape?;
    match s.shape_type {
        ColliderShape::BOX => {
            let [hx, hy, hz] = s.extents;
            let [ox, oy, oz] = s.offset;
            if hx.is_finite()
                && hy.is_finite()
                && hz.is_finite()
                && hx > 0.0
                && hy > 0.0
                && hz > 0.0
                && ox.is_finite()
                && oy.is_finite()
                && oz.is_finite()
            {
                Some(SharedShape::cuboid(hx, hy, hz))
            } else {
                None
            }
        }
        ColliderShape::SPHERE => {
            let r = s.extents[0];
            if r.is_finite() && r > 0.0 {
                Some(SharedShape::ball(r))
            } else {
                None
            }
        }
        ColliderShape::CONE => {
            let r = s.extents[0];
            let hh = s.extents[1];
            let [ox, oy, oz] = s.offset;
            if r.is_finite()
                && r > 0.0
                && hh.is_finite()
                && hh > 0.0
                && ox.is_finite()
                && oy.is_finite()
                && oz.is_finite()
            {
                Some(SharedShape::cone(hh, r))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[inline]
pub(super) fn collider_local_offset(shape: ColliderShape) -> Isometry<f32> {
    if matches!(shape.shape_type, ColliderShape::BOX | ColliderShape::CONE) {
        let [ox, oy, oz] = shape.offset;
        if ox.is_finite() && oy.is_finite() && oz.is_finite() {
            return Isometry::translation(ox, oy, oz);
        }
    }
    Isometry::identity()
}

#[inline]
pub(super) fn pos_is_finite(p: [f64; 3]) -> bool {
    p[0].is_finite()
        && p[1].is_finite()
        && p[2].is_finite()
        && (p[0] as f32).is_finite()
        && (p[1] as f32).is_finite()
        && (p[2] as f32).is_finite()
}

#[inline]
pub(super) fn vec3_from_f64(p: [f64; 3]) -> Vector3<f32> {
    Vector3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

#[inline]
pub(super) fn quat_from_xyzw(q: [f32; 4]) -> UnitQuaternion<f32> {
    let norm_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if norm_sq.is_finite() && norm_sq > 1e-8 {
        UnitQuaternion::from_quaternion(Quaternion::new(q[3], q[0], q[1], q[2]))
    } else {
        UnitQuaternion::identity()
    }
}

#[inline]
pub(super) fn vel_from_delta(delta: [f32; 3], dt_inv: f32) -> Vector3<f32> {
    let vx = delta[0] * dt_inv;
    let vy = delta[1] * dt_inv;
    let vz = delta[2] * dt_inv;
    if vx.is_finite() && vy.is_finite() && vz.is_finite() {
        Vector3::new(vx, vy, vz)
    } else {
        Vector3::zeros()
    }
}

#[inline]
pub(super) fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[inline]
pub(super) fn quat_diff_exceeds(a: [f32; 4], b: [f32; 4]) -> bool {
    let dot = (f64::from(a[0]) * f64::from(b[0])
        + f64::from(a[1]) * f64::from(b[1])
        + f64::from(a[2]) * f64::from(b[2])
        + f64::from(a[3]) * f64::from(b[3]))
    .abs();
    !dot.is_finite() || (1.0 - dot) > 1e-4
}

#[inline]
pub(super) fn quat_diff_micro(a: [f32; 4], b: [f32; 4]) -> bool {
    if a == b {
        return false;
    }
    let dot = (f64::from(a[0]) * f64::from(b[0])
        + f64::from(a[1]) * f64::from(b[1])
        + f64::from(a[2]) * f64::from(b[2])
        + f64::from(a[3]) * f64::from(b[3]))
    .abs();
    !dot.is_finite() || (1.0 - dot) > 1e-10
}
