//! Narrow-phase raycast against colliders/LBVH and capsule character extrude.

use glam::Vec3;

use super::aabb::{sanitize_quat, sanitize_scale, Aabb};
use super::lbvh::FlatLbvh;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

/// Ray vs AABB (slab method). Returns entry t if hit.
pub fn ray_aabb(origin: [f32; 3], dir: [f32; 3], aabb: &Aabb) -> Option<f32> {
    let mut tmin = 0.0f32;
    let mut tmax = f32::MAX;
    for i in 0..3 {
        if dir[i].abs() < 1e-8 {
            if origin[i] < aabb.min[i] || origin[i] > aabb.max[i] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / dir[i];
        let mut t0 = (aabb.min[i] - origin[i]) * inv;
        let mut t1 = (aabb.max[i] - origin[i]) * inv;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmin > tmax {
            return None;
        }
    }
    if tmax < 0.0 {
        None
    } else {
        Some(tmin.max(0.0))
    }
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

pub fn raycast(
    lbvh: &FlatLbvh,
    sheet: &EpochSheet,
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
) -> Option<RayHit> {
    let root = lbvh.root?;
    let mut stack = vec![root];
    let mut best: Option<RayHit> = None;
    while let Some(ni) = stack.pop() {
        let node = &lbvh.nodes[ni as usize];
        let Some(t_box) = ray_aabb(origin, dir, &node.aabb) else {
            continue;
        };
        if t_box > max_t {
            continue;
        }
        if let Some(best_hit) = &best {
            if t_box > best_hit.t {
                continue;
            }
        }
        if let Some(row) = node.row_id {
            let idx = row as usize;
            if idx >= sheet.readiness.len() {
                continue;
            }
            if !sheet.readiness[idx].is_ready(ReadinessMask::COLLIDER) {
                continue;
            }
            if let Some(t) = ray_collider(
                origin,
                dir,
                &sheet.world_transforms[idx],
                &sheet.colliders[idx],
            ) {
                if t >= 0.0 && t <= max_t && best.as_ref().map(|h| t < h.t).unwrap_or(true) {
                    best = Some(RayHit {
                        row_id: row,
                        t,
                        point: [
                            origin[0] + dir[0] * t,
                            origin[1] + dir[1] * t,
                            origin[2] + dir[2] * t,
                        ],
                    });
                }
            }
        } else {
            if node.left != u32::MAX {
                stack.push(node.left);
            }
            if node.right != u32::MAX {
                stack.push(node.right);
            }
        }
    }
    best
}

/// Capsule character extrude against static boxes/spheres (position-based).
pub fn extrude_capsule(sheet: &EpochSheet, capsule_row: u32, iterations: u32) -> Option<[f64; 3]> {
    let idx = capsule_row as usize;
    if idx >= sheet.colliders.len() {
        return None;
    }
    if sheet.colliders[idx].shape_type != ColliderShape::CAPSULE {
        return None;
    }
    let r = sheet.colliders[idx].extents[0] as f64;
    let hh = sheet.colliders[idx].extents[1] as f64;
    let mut pos = sheet.world_transforms[idx].position;
    for _ in 0..iterations {
        for other in sheet.iter_active_rows() {
            if other == capsule_row {
                continue;
            }
            let oi = other as usize;
            if !sheet.readiness[oi].is_ready(ReadinessMask::COLLIDER) {
                continue;
            }
            let opos = sheet.world_transforms[oi].position;
            let shape = &sheet.colliders[oi];
            match shape.shape_type {
                ColliderShape::BOX | ColliderShape::CONE => {
                    let is_cone = shape.shape_type == ColliderShape::CONE;
                    let extents_ok = if is_cone {
                        shape.extents[0].is_finite()
                            && shape.extents[0] > 0.0
                            && shape.extents[1].is_finite()
                            && shape.extents[1] > 0.0
                    } else {
                        shape.extents.iter().all(|&v| v.is_finite() && v > 0.0)
                    };
                    if !opos.iter().all(|v| v.is_finite())
                        || !extents_ok
                        || !shape.offset.iter().all(|v| v.is_finite())
                    {
                        continue;
                    }
                    let oxf = &sheet.world_transforms[oi];
                    let q = sanitize_quat(oxf.rotation);
                    let s = sanitize_scale(oxf.scale);
                    let world_off = q * (Vec3::from_array(shape.offset) * s);
                    let ocenter = [
                        opos[0] + f64::from(world_off.x),
                        opos[1] + f64::from(world_off.y),
                        opos[2] + f64::from(world_off.z),
                    ];
                    let (hx, hy, hz) = if is_cone {
                        let sr = (shape.extents[0] * s.x.abs().max(s.z.abs())) as f64;
                        let shh = (shape.extents[1] * s.y.abs()) as f64;
                        (sr, shh, sr)
                    } else {
                        (
                            (shape.extents[0] * s.x.abs()) as f64,
                            (shape.extents[1] * s.y.abs()) as f64,
                            (shape.extents[2] * s.z.abs()) as f64,
                        )
                    };
                    // Transform capsule center into the box's rotated local frame so rotated
                    // anisotropic OBBs extrude along the true OBB face normals.
                    let rel = Vec3::new(
                        (pos[0] - ocenter[0]) as f32,
                        (pos[1] - ocenter[1]) as f32,
                        (pos[2] - ocenter[2]) as f32,
                    );
                    let inv_q = q.conjugate();
                    let local_rel = inv_q * rel;
                    // Project world-Y capsule half-height onto each local OBB axis.
                    let local_up = inv_q * Vec3::Y;
                    let ex = hx + r + hh * f64::from(local_up.x.abs());
                    let ey = hy + r + hh * f64::from(local_up.y.abs());
                    let ez = hz + r + hh * f64::from(local_up.z.abs());
                    let lx = f64::from(local_rel.x);
                    let ly = f64::from(local_rel.y);
                    let lz = f64::from(local_rel.z);
                    if lx.abs() <= ex && ly.abs() <= ey && lz.abs() <= ez {
                        let px = ex - lx.abs();
                        let py = ey - ly.abs();
                        let pz = ez - lz.abs();
                        let local_push = if px <= py && px <= pz {
                            Vec3::new(if lx >= 0.0 { px as f32 } else { -(px as f32) }, 0.0, 0.0)
                        } else if py <= px && py <= pz {
                            Vec3::new(0.0, if ly >= 0.0 { py as f32 } else { -(py as f32) }, 0.0)
                        } else {
                            Vec3::new(0.0, 0.0, if lz >= 0.0 { pz as f32 } else { -(pz as f32) })
                        };
                        let world_push = q * local_push;
                        pos[0] += f64::from(world_push.x);
                        pos[1] += f64::from(world_push.y);
                        pos[2] += f64::from(world_push.z);
                    }
                }
                ColliderShape::SPHERE => {
                    let sr = shape.extents[0] as f64 + r;
                    let d = [pos[0] - opos[0], pos[1] - opos[1], pos[2] - opos[2]];
                    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    if dist < sr && dist > 1e-8 {
                        let push = (sr - dist) / dist;
                        pos[0] += d[0] * push;
                        pos[1] += d[1] * push;
                        pos[2] += d[2] * push;
                    }
                }
                _ => {}
            }
        }
    }
    if pos.iter().all(|v| v.is_finite()) {
        Some(pos)
    } else {
        None
    }
}
