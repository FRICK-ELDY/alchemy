//! World-space AABB, scene Morton bounds, collider AABB projection, and StaticSDF stub.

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
        ColliderShape::BOX => Aabb::from_center_half(c, shape.extents),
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
