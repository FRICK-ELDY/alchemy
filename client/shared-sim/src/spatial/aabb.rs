//! World-space AABB, scene Morton bounds, collider AABB projection, and StaticSDF stub.

use glam::{Mat3, Quat, Vec3};

use crate::tape::{ColliderShape, WorldTransformf64};

/// Axis-aligned bounds in world space (f32 for LBVH nodes).
#[derive(Clone, Copy, Debug, Default)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    pub fn from_center_half(center: [f32; 3], half: [f32; 3]) -> Self {
        Self {
            min: [
                center[0] - half[0],
                center[1] - half[1],
                center[2] - half[2],
            ],
            max: [
                center[0] + half[0],
                center[1] + half[1],
                center[2] + half[2],
            ],
        }
    }

    pub fn center(&self) -> [f32; 3] {
        [
            0.5 * (self.min[0] + self.max[0]),
            0.5 * (self.min[1] + self.max[1]),
            0.5 * (self.min[2] + self.max[2]),
        ]
    }

    pub fn merge(self, other: Self) -> Self {
        Self {
            min: [
                self.min[0].min(other.min[0]),
                self.min[1].min(other.min[1]),
                self.min[2].min(other.min[2]),
            ],
            max: [
                self.max[0].max(other.max[0]),
                self.max[1].max(other.max[1]),
                self.max[2].max(other.max[2]),
            ],
        }
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.min[0] <= other.max[0]
            && self.max[0] >= other.min[0]
            && self.min[1] <= other.max[1]
            && self.max[1] >= other.min[1]
            && self.min[2] <= other.max[2]
            && self.max[2] >= other.min[2]
    }

    pub fn contains_point(&self, p: [f32; 3]) -> bool {
        p[0] >= self.min[0]
            && p[0] <= self.max[0]
            && p[1] >= self.min[1]
            && p[1] <= self.max[1]
            && p[2] >= self.min[2]
            && p[2] <= self.max[2]
    }
}

/// Scene bounds used to normalize positions into Morton space.
#[derive(Clone, Copy, Debug)]
pub struct SceneBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Default for SceneBounds {
    fn default() -> Self {
        let r = crate::MAX_GRAB_HIT_DISTANCE;
        Self {
            min: [-r, -r, -r],
            max: [r, r, r],
        }
    }
}

#[inline]
pub(super) fn sanitize_quat(q: [f32; 4]) -> Quat {
    let norm_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if norm_sq.is_finite() && norm_sq > 1e-8 {
        Quat::from_array(q).normalize()
    } else {
        Quat::IDENTITY
    }
}

#[inline]
pub(super) fn sanitize_scale(s: [f32; 3]) -> Vec3 {
    let fallback = |v: f32| if v.is_finite() { v } else { 1.0 };
    Vec3::new(fallback(s[0]), fallback(s[1]), fallback(s[2]))
}

pub fn collider_world_aabb(xf: &WorldTransformf64, shape: &ColliderShape) -> Aabb {
    let c = [
        xf.position[0] as f32,
        xf.position[1] as f32,
        xf.position[2] as f32,
    ];
    match shape.shape_type {
        ColliderShape::SPHERE => {
            let r = shape.extents[0];
            Aabb::from_center_half(c, [r, r, r])
        }
        ColliderShape::CAPSULE => {
            let r = shape.extents[0];
            let hh = shape.extents[1];
            Aabb::from_center_half(c, [r, hh + r, r])
        }
        ColliderShape::BOX => {
            if !c.iter().all(|v| v.is_finite()) {
                return Aabb::from_center_half([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
            }
            if !shape.extents.iter().all(|&v| v.is_finite() && v > 0.0)
                || !shape.offset.iter().all(|v| v.is_finite())
            {
                return Aabb::from_center_half(c, [0.0, 0.0, 0.0]);
            }
            let q = sanitize_quat(xf.rotation);
            let s = sanitize_scale(xf.scale);
            let local_off = Vec3::from_array(shape.offset) * s;
            let world_c = Vec3::from_array(c) + q * local_off;
            let h = Vec3::from_array(shape.extents) * s.abs();
            let m = Mat3::from_quat(q);
            let ext = m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z;
            Aabb::from_center_half(world_c.to_array(), ext.to_array())
        }
        ColliderShape::CONE => {
            if !c.iter().all(|v| v.is_finite()) {
                return Aabb::from_center_half([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
            }
            let r = shape.extents[0];
            let hh = shape.extents[1];
            if !(r.is_finite() && r > 0.0 && hh.is_finite() && hh > 0.0)
                || !shape.offset.iter().all(|v| v.is_finite())
            {
                return Aabb::from_center_half(c, [0.0, 0.0, 0.0]);
            }
            let q = sanitize_quat(xf.rotation);
            let s = sanitize_scale(xf.scale);
            let local_off = Vec3::from_array(shape.offset) * s;
            let world_c = Vec3::from_array(c) + q * local_off;
            let sr = r * s.x.abs().max(s.z.abs());
            let shh = hh * s.y.abs();
            let h = Vec3::new(sr, shh, sr);
            let m = Mat3::from_quat(q);
            let ext = m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z;
            Aabb::from_center_half(world_c.to_array(), ext.to_array())
        }
        ColliderShape::STATIC_SDF_ATOM => {
            // Stub: treat as large static box until Atom SDF is hydrated.
            Aabb::from_center_half(c, [shape.extents[0], shape.extents[1], shape.extents[2]])
        }
        _ => Aabb::from_center_half(c, [0.0, 0.0, 0.0]),
    }
}

/// Static SDF Atom handle stub (blake3 of precomputed field). Runtime O(1) ref only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaticSdfAtomRef {
    pub blake3: [u8; 32],
}
