//! Position-based capsule character extrusion against static colliders.

use glam::Vec3;

use super::aabb::{sanitize_quat, sanitize_scale};
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask};

/// Capsule character extrude against static boxes/cones/spheres (position-based).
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
