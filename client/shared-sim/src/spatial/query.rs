//! Narrow-phase raycast against colliders and 64B sibling-pair BVH2.

use glam::Vec3;

use super::aabb::{sanitize_quat, sanitize_scale, Aabb};
use super::bvh2_node::Bvh2Node;
use super::lbvh::FlatLbvh;
use super::watertight::{ray_aabb_watertight, WatertightRay};
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

/// Fixed stack capacity for iterative BVH2 ray traversal (balanced tree depth <= 32 for 2^32 leaves).
const RAYCAST_STACK_CAP: usize = 64;

/// Watertight ray vs AABB (Ize 2013). Returns entry `t >= 0.0` if hit, or `None` on miss / invalid input.
pub fn ray_aabb(origin: [f32; 3], dir: [f32; 3], aabb: &Aabb) -> Option<f32> {
    ray_aabb_watertight(origin, dir, aabb, f32::MAX)
}

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub row_id: u32,
    pub t: f32,
    pub point: [f32; 3],
}

/// Narrow-phase ray vs collider (Sphere / Capsule / Box / Cone). Returns hit t.
pub fn ray_collider(
    origin: [f32; 3],
    dir: [f32; 3],
    xf: &WorldTransformf64,
    shape: &ColliderShape,
) -> Option<f32> {
    let c = [
        xf.position[0] as f32,
        xf.position[1] as f32,
        xf.position[2] as f32,
    ];
    match shape.shape_type {
        ColliderShape::SPHERE => ray_sphere(origin, dir, c, shape.extents[0]),
        ColliderShape::CAPSULE => {
            let hh = shape.extents[1];
            let r = shape.extents[0];
            let a = [c[0], c[1] - hh, c[2]];
            let b = [c[0], c[1] + hh, c[2]];
            ray_capsule(origin, dir, a, b, r)
        }
        ColliderShape::BOX => {
            if !c.iter().all(|v| v.is_finite())
                || !origin.iter().all(|v| v.is_finite())
                || !dir.iter().all(|v| v.is_finite())
                || !shape.extents.iter().all(|&v| v.is_finite() && v > 0.0)
                || !shape.offset.iter().all(|v| v.is_finite())
            {
                return None;
            }
            let q = sanitize_quat(xf.rotation);
            let s = sanitize_scale(xf.scale);
            let local_off = Vec3::from_array(shape.offset) * s;
            let world_c = Vec3::from_array(c) + q * local_off;
            let half = Vec3::from_array(shape.extents) * s.abs();
            let inv_q = q.conjugate();
            let local_origin = inv_q * (Vec3::from_array(origin) - world_c);
            let local_dir = inv_q * Vec3::from_array(dir);
            let aabb = Aabb::from_center_half([0.0, 0.0, 0.0], half.to_array());
            ray_aabb(local_origin.to_array(), local_dir.to_array(), &aabb)
        }
        ColliderShape::CONE => {
            let r = shape.extents[0];
            let hh = shape.extents[1];
            if !c.iter().all(|v| v.is_finite())
                || !origin.iter().all(|v| v.is_finite())
                || !dir.iter().all(|v| v.is_finite())
                || !(r.is_finite() && r > 0.0 && hh.is_finite() && hh > 0.0)
                || !shape.offset.iter().all(|v| v.is_finite())
            {
                return None;
            }
            let q = sanitize_quat(xf.rotation);
            let s = sanitize_scale(xf.scale);
            let local_off = Vec3::from_array(shape.offset) * s;
            let world_c = Vec3::from_array(c) + q * local_off;
            let inv_q = q.conjugate();
            let local_origin = inv_q * (Vec3::from_array(origin) - world_c);
            let local_dir = inv_q * Vec3::from_array(dir);
            let sr = r * s.x.abs().max(s.z.abs());
            let shh = hh * s.y.abs();
            if !(sr.is_finite() && sr > 0.0 && shh.is_finite() && shh > 0.0) {
                return None;
            }
            ray_cone(local_origin.to_array(), local_dir.to_array(), sr, shh)
        }
        ColliderShape::STATIC_SDF_ATOM => {
            let aabb = Aabb::from_center_half(c, shape.extents);
            ray_aabb(origin, dir, &aabb)
        }
        _ => None,
    }
}

fn ray_sphere(origin: [f32; 3], dir: [f32; 3], center: [f32; 3], radius: f32) -> Option<f32> {
    let oc = [
        origin[0] - center[0],
        origin[1] - center[1],
        origin[2] - center[2],
    ];
    let a = dot(dir, dir);
    let b = 2.0 * dot(oc, dir);
    let c = dot(oc, oc) - radius * radius;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 || a == 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let t0 = (-b - s) / (2.0 * a);
    let t1 = (-b + s) / (2.0 * a);
    if t0 >= 0.0 {
        Some(t0)
    } else if t1 >= 0.0 {
        Some(t1)
    } else {
        None
    }
}

/// Exact ray vs right circular cone centered at origin (apex `(0, +hh, 0)`, base `y = -hh`, radius `r`).
fn ray_cone(origin: [f32; 3], dir: [f32; 3], radius: f32, half_height: f32) -> Option<f32> {
    let height = 2.0 * half_height;
    let k = radius / height;
    let k2 = k * k;
    let ox = origin[0];
    let oy = origin[1];
    let oz = origin[2];
    let dx = dir[0];
    let dy = dir[1];
    let dz = dir[2];
    let u0 = half_height - oy;

    let a = dx * dx + dz * dz - k2 * dy * dy;
    let b = 2.0 * (ox * dx + oz * dz + k2 * u0 * dy);
    let c = ox * ox + oz * oz - k2 * u0 * u0;

    let mut best: Option<f32> = None;
    if a.abs() > 1e-12 {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let s = disc.sqrt();
            for t in [(-b - s) / (2.0 * a), (-b + s) / (2.0 * a)] {
                if t >= 0.0 {
                    let y = oy + t * dy;
                    if y >= -half_height && y <= half_height {
                        best = min_hit(best, Some(t));
                    }
                }
            }
        }
    } else if b.abs() > 1e-12 {
        let t = -c / b;
        if t >= 0.0 {
            let y = oy + t * dy;
            if y >= -half_height && y <= half_height {
                best = min_hit(best, Some(t));
            }
        }
    }

    // Base cap disk at y = -half_height.
    if dy.abs() > 1e-8 {
        let t = (-half_height - oy) / dy;
        if t >= 0.0 {
            let x = ox + t * dx;
            let z = oz + t * dz;
            if x * x + z * z <= radius * radius {
                best = min_hit(best, Some(t));
            }
        }
    }

    best
}

pub(super) fn ray_capsule(
    origin: [f32; 3],
    dir: [f32; 3],
    a: [f32; 3],
    b: [f32; 3],
    radius: f32,
) -> Option<f32> {
    // Exact: end-cap spheres + finite cylinder (segment-clamped). No axis sampling.
    let mut best = min_hit(
        ray_sphere(origin, dir, a, radius),
        ray_sphere(origin, dir, b, radius),
    );
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ab_len2 = dot(ab, ab);
    if ab_len2 < 1e-12 {
        return best;
    }
    let ao = [origin[0] - a[0], origin[1] - a[1], origin[2] - a[2]];
    // |(ao + t dir) × ab|^2 = r² |ab|²
    let aoxab = cross(ao, ab);
    let dxab = cross(dir, ab);
    let qa = dot(dxab, dxab);
    let qb = 2.0 * dot(aoxab, dxab);
    let qc = dot(aoxab, aoxab) - radius * radius * ab_len2;
    if qa > 1e-12 {
        let disc = qb * qb - 4.0 * qa * qc;
        if disc >= 0.0 {
            let s = disc.sqrt();
            for &t in &[(-qb - s) / (2.0 * qa), (-qb + s) / (2.0 * qa)] {
                if t < 0.0 {
                    continue;
                }
                let p = [
                    origin[0] + dir[0] * t,
                    origin[1] + dir[1] * t,
                    origin[2] + dir[2] * t,
                ];
                let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
                let u = dot(ap, ab) / ab_len2;
                if u > 0.0 && u < 1.0 {
                    best = min_hit(best, Some(t));
                }
            }
        }
    }
    best
}

#[inline]
fn min_hit(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

#[inline]
fn cross(u: [f32; 3], v: [f32; 3]) -> [f32; 3] {
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}

#[inline]
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn test_leaf_collider(
    node: &Bvh2Node,
    sheet: &EpochSheet,
    origin: [f32; 3],
    dir: [f32; 3],
    best_t: &mut f32,
    best_row: &mut Option<u32>,
) {
    let Some(row) = node.leaf_row_id() else {
        return;
    };
    let idx = row as usize;
    if idx >= sheet.readiness.len() || !sheet.readiness[idx].is_ready(ReadinessMask::COLLIDER) {
        return;
    }
    if let Some(t) = ray_collider(
        origin,
        dir,
        &sheet.world_transforms[idx],
        &sheet.colliders[idx],
    ) {
        if t.is_finite() && t >= 0.0 && t <= *best_t && (best_row.is_none() || t < *best_t) {
            *best_t = t;
            *best_row = Some(row);
        }
    }
}

/// Iterative fixed-stack ordered raycast over 64B-aligned sibling-pair BVH2.
///
/// Fails closed (`None`) on non-finite `origin`/`dir`/`max_t`, zero `dir`, or `max_t < 0.0`.
pub fn raycast(
    lbvh: &FlatLbvh,
    sheet: &EpochSheet,
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
) -> Option<RayHit> {
    if !max_t.is_finite() || max_t < 0.0 {
        return None;
    }
    let ray = WatertightRay::new(origin, dir)?;
    let root_pair = lbvh.root_pair()?;

    let mut stack = [(0u32, 0.0f32); RAYCAST_STACK_CAP];
    let mut sp = 1usize;
    stack[0] = (root_pair, 0.0);

    let mut best_t = max_t;
    let mut best_row: Option<u32> = None;

    while sp > 0 {
        sp -= 1;
        let (pair_idx, entry_t) = stack[sp];
        if entry_t > best_t {
            continue;
        }
        let Some(pair) = lbvh.pairs.get(pair_idx as usize) else {
            continue;
        };

        let t_left = if pair.left.is_empty() {
            None
        } else {
            ray.intersect_aabb_raw(pair.left.aabb_min, pair.left.aabb_max, best_t)
        };
        let t_right = if pair.right.is_empty() {
            None
        } else {
            ray.intersect_aabb_raw(pair.right.aabb_min, pair.right.aabb_max, best_t)
        };

        // Evaluate hit leaves immediately to tighten `best_t` before pushing internal siblings,
        // and push the farther internal child first so the nearer child is popped first (LIFO).
        match (t_left, t_right) {
            (Some(tl), Some(tr)) => {
                let (first, first_t, second, second_t) = if tl <= tr {
                    (&pair.left, tl, &pair.right, tr)
                } else {
                    (&pair.right, tr, &pair.left, tl)
                };
                if first.leaf_row_id().is_some() {
                    test_leaf_collider(first, sheet, origin, dir, &mut best_t, &mut best_row);
                    if second_t <= best_t {
                        if second.leaf_row_id().is_some() {
                            test_leaf_collider(
                                second,
                                sheet,
                                origin,
                                dir,
                                &mut best_t,
                                &mut best_row,
                            );
                        } else if let Some(c) = second.child_pair_index() {
                            if sp < RAYCAST_STACK_CAP {
                                stack[sp] = (c, second_t);
                                sp += 1;
                            }
                        }
                    }
                } else if second.leaf_row_id().is_some() {
                    test_leaf_collider(second, sheet, origin, dir, &mut best_t, &mut best_row);
                    if first_t <= best_t {
                        if let Some(c) = first.child_pair_index() {
                            if sp < RAYCAST_STACK_CAP {
                                stack[sp] = (c, first_t);
                                sp += 1;
                            }
                        }
                    }
                } else {
                    if let Some(c_far) = second.child_pair_index() {
                        if sp < RAYCAST_STACK_CAP {
                            stack[sp] = (c_far, second_t);
                            sp += 1;
                        }
                    }
                    if let Some(c_near) = first.child_pair_index() {
                        if sp < RAYCAST_STACK_CAP {
                            stack[sp] = (c_near, first_t);
                            sp += 1;
                        }
                    }
                }
            }
            (Some(tl), None) => {
                if pair.left.leaf_row_id().is_some() {
                    test_leaf_collider(&pair.left, sheet, origin, dir, &mut best_t, &mut best_row);
                } else if let Some(c) = pair.left.child_pair_index() {
                    if sp < RAYCAST_STACK_CAP {
                        stack[sp] = (c, tl);
                        sp += 1;
                    }
                }
            }
            (None, Some(tr)) => {
                if pair.right.leaf_row_id().is_some() {
                    test_leaf_collider(&pair.right, sheet, origin, dir, &mut best_t, &mut best_row);
                } else if let Some(c) = pair.right.child_pair_index() {
                    if sp < RAYCAST_STACK_CAP {
                        stack[sp] = (c, tr);
                        sp += 1;
                    }
                }
            }
            (None, None) => {}
        }
    }

    best_row.map(|row_id| RayHit {
        row_id,
        t: best_t,
        point: [
            origin[0] + dir[0] * best_t,
            origin[1] + dir[1] * best_t,
            origin[2] + dir[2] * best_t,
        ],
    })
}
