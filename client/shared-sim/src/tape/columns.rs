//! POD SoA column primitives (`NodeHandle`, `ReadinessMask`, `ColliderShape`, `WorldTransformf64`),
//! XPBD constraint row layout, hot-grow tracking, and `TapeError`.

use bytemuck::{Pod, Zeroable};

/// Generation-tagged row id (ABA-safe; index immutable for row lifetime).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
pub struct NodeHandle {
    pub row_id: u32,
    pub generation: u32,
}

/// Readiness & physics mode bitmask (Awake / OnDestroy / Grab unified).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct ReadinessMask(pub u64);

impl ReadinessMask {
    pub const ALLOCATED: u64 = 1 << 0;
    pub const TRANSFORM: u64 = 1 << 1;
    pub const MESH: u64 = 1 << 2;
    pub const SHADER: u64 = 1 << 3;
    pub const COLLIDER: u64 = 1 << 4;
    pub const DYNAMIC: u64 = 1 << 5;
    pub const GRABBED: u64 = 1 << 6;
    pub const SLEEPING: u64 = 1 << 7;
    pub const LOGIC: u64 = 1 << 8;
    pub const TOMBSTONE: u64 = 1 << 63;

    #[inline(always)]
    pub const fn is_ready(self, required: u64) -> bool {
        (self.0 & (required | Self::TOMBSTONE)) == required
    }

    #[inline(always)]
    pub const fn contains(self, bit: u64) -> bool {
        (self.0 & bit) == bit
    }

    #[inline(always)]
    pub const fn with_bits(self, bits: u64) -> Self {
        Self(self.0 | bits)
    }

    #[inline(always)]
    pub const fn without_bits(self, bits: u64) -> Self {
        Self(self.0 & !bits)
    }
}

/// Collider shape primitive (16-byte aligned, 32 bytes total, zero-padded POD · s-883).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct ColliderShape {
    /// 0: None, 1: Sphere, 2: Capsule, 3: Box, 4: StaticSdfAtom, 5: Cone
    pub shape_type: u32,
    /// Sphere: [r,0,0], Capsule: [r, half_h, 0], Box: [hx, hy, hz], Cone: [r, half_h, 0]
    pub extents: [f32; 3],
    /// Local-space center offset `[ox, oy, oz]` in meters (used by `BOX` / `CONE`; `[0, 0, 0]` otherwise).
    pub offset: [f32; 3],
    /// Explicit trailing pad so size is 32 bytes with no implicit holes (`Pod`).
    pub _pad: u32,
}

impl ColliderShape {
    pub const NONE: u32 = 0;
    pub const SPHERE: u32 = 1;
    pub const CAPSULE: u32 = 2;
    pub const BOX: u32 = 3;
    pub const STATIC_SDF_ATOM: u32 = 4;
    pub const CONE: u32 = 5;

    /// Construct a `BOX` collider shape with local half-extents and center offset.
    #[inline]
    pub const fn box_shape(extents: [f32; 3], offset: [f32; 3]) -> Self {
        Self {
            shape_type: Self::BOX,
            extents,
            offset,
            _pad: 0,
        }
    }

    /// Construct a `SPHERE` collider shape with the given radius.
    #[inline]
    pub const fn sphere(radius: f32) -> Self {
        Self {
            shape_type: Self::SPHERE,
            extents: [radius, 0.0, 0.0],
            offset: [0.0, 0.0, 0.0],
            _pad: 0,
        }
    }

    /// Construct a `CONE` collider shape (apex `+Y` / base `-Y` centered on local `offset`).
    #[inline]
    pub const fn cone(radius: f32, height: f32, offset: [f32; 3]) -> Self {
        Self {
            shape_type: Self::CONE,
            extents: [radius, height * 0.5, 0.0],
            offset,
            _pad: 0,
        }
    }
}

/// Unified XPBD constraint row (joint / Grab / IK / spring / contact).
#[repr(C, align(32))]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct XpbdConstraintRow {
    pub node_a: u32,
    /// World-fixed / Grab target when `u32::MAX`.
    pub node_b: u32,
    pub target_distance: f32,
    pub compliance: f32,
    pub damping: f32,
    pub anchor_offset_a: [f32; 3],
    pub anchor_offset_b: [f32; 3],
    /// Bit 0: inequality contact — skip when `dist >= target_distance` (no attract).
    pub flags: u32,
    pub _pad: [u32; 4],
}

impl XpbdConstraintRow {
    /// Inequality (non-penetration) contact constraint.
    pub const FLAG_INEQUALITY: u32 = 1;

    #[inline]
    pub fn is_inequality(self) -> bool {
        (self.flags & Self::FLAG_INEQUALITY) != 0
    }
}

/// High-precision world transform (binary64 position + XPBD state).
/// Explicit trailing pad keeps size a multiple of 32 with no implicit holes (Pod).
#[repr(C, align(32))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct WorldTransformf64 {
    pub position: [f64; 3],
    pub inv_mass: f64,
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub frame_delta_xyz: [f32; 3],
    pub flags: u32,
    pub _pad0: u32,
    pub _pad1: [u32; 4],
}

impl WorldTransformf64 {
    /// Ring3 GPU lerp must snap to Curr (maps Arena [`crate::sim_arena::STATE_TELEPORT_THIS_TICK`]).
    ///
    /// Not SceneEntry / readiness flags — sheet pose only (x00eb).
    pub const FLAG_TELEPORT: u32 = 1 << 0;

    /// Identity-ish default: unit quat, unit scale, dynamic mass.
    pub fn identity_at(position: [f64; 3]) -> Self {
        Self {
            position,
            inv_mass: 1.0,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            frame_delta_xyz: [0.0, 0.0, 0.0],
            flags: 0,
            _pad0: 0,
            _pad1: [0; 4],
        }
    }

    #[inline]
    pub fn is_teleport(self) -> bool {
        (self.flags & Self::FLAG_TELEPORT) != 0
    }

    #[inline]
    pub fn set_teleport(&mut self, on: bool) {
        if on {
            self.flags |= Self::FLAG_TELEPORT;
        } else {
            self.flags &= !Self::FLAG_TELEPORT;
        }
    }

    #[inline]
    pub fn is_finite(&self) -> bool {
        self.position.iter().all(|v| v.is_finite())
            && self.inv_mass.is_finite()
            && self.rotation.iter().all(|v| v.is_finite())
            && self.scale.iter().all(|v| v.is_finite())
            && self.frame_delta_xyz.iter().all(|v| v.is_finite())
    }
}

/// Counts Vec backing growth on the Epoch hot path (x0106; MVCC `tick_page_allocs` analogue).
#[derive(Clone, Copy, Debug, Default)]
pub struct EpochHotGrowCounter {
    tick_grows: u32,
    total_grows: u64,
}

impl EpochHotGrowCounter {
    pub fn begin_tick(&mut self) {
        self.tick_grows = 0;
    }

    pub fn tick_grows(&self) -> u32 {
        self.tick_grows
    }

    pub fn total_grows(&self) -> u64 {
        self.total_grows
    }

    #[inline]
    pub fn record_grow(&mut self) {
        self.tick_grows = self.tick_grows.saturating_add(1);
        self.total_grows = self.total_grows.saturating_add(1);
    }

    /// Record one grow when `capacity` cannot hold `need` elements.
    #[inline]
    pub fn note_reserve(&mut self, capacity: usize, need: usize) {
        if capacity < need {
            self.record_grow();
        }
    }

    /// Record a grow if `capacity_after > capacity_before` (e.g. after `Vec::push`).
    #[inline]
    pub fn note_capacity_change(&mut self, capacity_before: usize, capacity_after: usize) {
        if capacity_after > capacity_before {
            self.record_grow();
        }
    }
}

/// Clear+extend `dst` from `src`, recording a grow when capacity must expand.
#[inline]
pub fn vec_clone_from_tracked<T: Clone>(
    dst: &mut Vec<T>,
    src: &[T],
    grows: &mut EpochHotGrowCounter,
) {
    grows.note_reserve(dst.capacity(), src.len());
    dst.clear();
    dst.extend(src.iter().cloned());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapeError {
    OutOfBounds,
    Tombstoned,
    StaleGeneration,
    NonFinite,
    PhysicsCoordsPreserved,
}
