//! Entity / SceneEntry TRS helpers, user_root ID band, flags, and release-velocity clamping.

use crate::{Entity, SceneEntry};

/// Wire `Entity.holder`: nobody holds the entity.
pub const ENTITY_HOLDER_NONE: u32 = 0;

/// Default linear release-speed clamp (m/s) for Intent `release_v*` (x00af).
pub const RELEASE_LINEAR_SPEED_MAX: f32 = 20.0;

/// Default angular release-speed clamp (rad/s) for Intent `release_w*` (x00af).
pub const RELEASE_ANGULAR_SPEED_MAX: f32 = 40.0;

/// Identity orientation on the wire (`Entity.qx..qw`, xyzw).
pub const ENTITY_QUAT_IDENTITY: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

/// Unit scale on the wire (`Entity.sx..sz`).
pub const ENTITY_SCALE_ONE: [f64; 3] = [1.0, 1.0, 1.0];

/// `SceneEntry.flags`: entity may be Grab-held (x0027).
pub const SCENE_FLAG_GRABBABLE: u32 = 1;

/// `SceneEntry.flags`: entity is edit-protected (locked against Co-Editor edits;
/// only Host / Owner may edit or clear this flag · S9).
pub const SCENE_FLAG_LOCKED: u32 = 1 << 4;

/// Default free-move speed (m/s) when Manifest `move_speed` is 0.
/// Shared by host Noclip and client Settings display (x000a).
pub const DEFAULT_MOVE_SPEED: f32 = 4.0;

/// First entity id reserved for Presence user_roots (protocol band rule; x004d / x009b).
///
/// High range so Manifest-driven width (5+) cannot collide with low demo content ids
/// (coin=`1`, boxes=`10..`).
pub const USER_ROOT_ENTITY_FIRST: u32 = 0x1000_0000;

/// Implementation / DoS ceiling on concurrent user_roots (id band width).
///
/// Room Presence capacity is **not** this constant — it comes from contiguous
/// Manifest `user_root` entries via [`user_root_slots_from_entries`] (x004d / x009b).
/// Raising room size within this ceiling does **not** require another pin bump.
pub const USER_ROOT_SLOTS_MAX: usize = 32;

/// Inclusive last entity id of the user_root band ([`USER_ROOT_ENTITY_FIRST`] + max − 1).
pub const fn user_root_entity_last() -> u32 {
    USER_ROOT_ENTITY_FIRST + USER_ROOT_SLOTS_MAX as u32 - 1
}

/// Why [`user_root_slots_from_entries`] rejected Manifest entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserRootSlotsError {
    Empty,
    Duplicate { entity_id: u32 },
    Gap { missing_entity_id: u32 },
}

impl std::fmt::Display for UserRootSlotsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "Manifest has no user_root entries"),
            Self::Duplicate { entity_id } => {
                write!(f, "duplicate user_root entity_id={entity_id}")
            }
            Self::Gap { missing_entity_id } => {
                write!(
                    f,
                    "user_root ids must be contiguous from {}; missing {missing_entity_id}",
                    USER_ROOT_ENTITY_FIRST
                )
            }
        }
    }
}

impl std::error::Error for UserRootSlotsError {}

/// True when `flags` includes [`SCENE_FLAG_GRABBABLE`].
pub const fn scene_entry_grabbable(flags: u32) -> bool {
    flags & SCENE_FLAG_GRABBABLE != 0
}

/// True when `flags` includes [`SCENE_FLAG_LOCKED`] (S9 protection lock).
pub const fn scene_entry_locked(flags: u32) -> bool {
    flags & SCENE_FLAG_LOCKED != 0
}

/// True when `entity_id` is in the Presence user_root **band** (protocol ceiling).
///
/// Room capacity may be smaller; see [`user_root_slots_from_entries`].
pub const fn scene_entry_is_user_root(entity_id: u32) -> bool {
    entity_id >= USER_ROOT_ENTITY_FIRST && entity_id <= user_root_entity_last()
}

/// Cuboid draw/collision candidate (x0027).
///
/// Classification priority (host + client must match):
/// 1. user_root id band → Presence spawn (not a box)
/// 2. `blake3` non-empty → mesh only (`half_extent` / Grab flags ignored for box path)
/// 3. `half_extent > 0` → cuboid; Grab only when [`scene_entry_grabbable`]
pub fn scene_entry_is_box(blake3: &str, half_extent: f32, entity_id: u32) -> bool {
    !scene_entry_is_user_root(entity_id) && blake3.is_empty() && half_extent > 0.0
}

/// Wire `Entity.holder` from a user_root slot index (`0..USER_ROOT_SLOTS_MAX`).
///
/// Returns [`ENTITY_HOLDER_NONE`] when `slot` is out of range (callers should not
/// pass page `NO_HOLDER=255` here — map that to none first).
pub const fn entity_holder_from_slot(slot: u8) -> u32 {
    if (slot as usize) >= USER_ROOT_SLOTS_MAX {
        ENTITY_HOLDER_NONE
    } else {
        slot as u32 + 1
    }
}

/// Inverse of [`entity_holder_from_slot`]. `None` when holder is none / invalid.
pub const fn entity_holder_slot(holder: u32) -> Option<u8> {
    if holder == ENTITY_HOLDER_NONE || holder > USER_ROOT_SLOTS_MAX as u32 {
        None
    } else {
        Some((holder - 1) as u8)
    }
}

/// Clamp / sanitize Intent release linear+angular velocity (x00af).
///
/// Non-finite components become 0. Magnitude above `lin_max` / `ang_max` is scaled down.
/// Does **not** apply impulse to sim — host callers decide when to use the result.
pub fn clamp_release_velocity(
    lin: [f32; 3],
    ang: [f32; 3],
    lin_max: f32,
    ang_max: f32,
) -> ([f32; 3], [f32; 3]) {
    (
        clamp_vec3_speed(lin, lin_max),
        clamp_vec3_speed(ang, ang_max),
    )
}

fn clamp_vec3_speed(v: [f32; 3], max_speed: f32) -> [f32; 3] {
    let [x, y, z] = v;
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return [0.0, 0.0, 0.0];
    }
    let max_speed = if max_speed.is_finite() && max_speed > 0.0 {
        max_speed
    } else {
        return [0.0, 0.0, 0.0];
    };
    let speed_sq = x * x + y * y + z * z;
    if speed_sq <= max_speed * max_speed {
        return [x, y, z];
    }
    let speed = speed_sq.sqrt();
    if !speed.is_finite() || speed <= 0.0 {
        return [0.0, 0.0, 0.0];
    }
    let s = max_speed / speed;
    [x * s, y * s, z * s]
}

/// Build an [`Entity`] with identity orientation and unit scale (x0029).
#[allow(clippy::too_many_arguments)]
pub fn entity_at(id: u32, x: f64, y: f64, z: f64, r: f32, g: f32, b: f32, a: f32) -> Entity {
    entity_trs(
        id,
        x,
        y,
        z,
        ENTITY_QUAT_IDENTITY,
        ENTITY_SCALE_ONE,
        r,
        g,
        b,
        a,
    )
}

/// Build an [`Entity`] with explicit TRS (x0029). `holder` defaults to none.
#[allow(clippy::too_many_arguments)]
pub fn entity_trs(
    id: u32,
    x: f64,
    y: f64,
    z: f64,
    quat_xyzw: [f64; 4],
    scale: [f64; 3],
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) -> Entity {
    Entity {
        id,
        x,
        y,
        z,
        r,
        g,
        b,
        a,
        qx: quat_xyzw[0],
        qy: quat_xyzw[1],
        qz: quat_xyzw[2],
        qw: quat_xyzw[3],
        sx: scale[0],
        sy: scale[1],
        sz: scale[2],
        holder: ENTITY_HOLDER_NONE,
    }
}

/// `InputEvent.buttons` bits (mirror of proto `InputButtons`).
pub mod input_buttons {
    pub const PRIMARY: u32 = 1;
    pub const SECONDARY: u32 = 2;
    pub const GRAB: u32 = 4;
    pub const CONTEXT: u32 = 8;
    pub const JUMP: u32 = 16;
}

/// Dirty-axis bits for [`crate::InspectorPosScrub::dirty_mask`] (x012a / S4 · §9).
pub mod scrub_dirty {
    pub const X: u32 = 1;
    pub const Y: u32 = 2;
    pub const Z: u32 = 4;
    pub const ROT: u32 = 1 << 3;
    pub const SCALE_X: u32 = 1 << 4;
    pub const SCALE_Y: u32 = 1 << 5;
    pub const SCALE_Z: u32 = 1 << 6;
    pub const ANY: u32 = X | Y | Z | ROT | SCALE_X | SCALE_Y | SCALE_Z;
}

/// Room Presence / user_root capacity from Manifest entries (x004d).
///
/// Guarantees: counts ids in the protocol band; requires contiguous
/// `FIRST..FIRST+n-1` with `1 <= n <= USER_ROOT_SLOTS_MAX`; rejects duplicates.
/// Non-guarantees: spawn pose validity; color; runtime resize after host boot.
pub fn user_root_slots_from_entries(entries: &[SceneEntry]) -> Result<usize, UserRootSlotsError> {
    let mut seen = [false; USER_ROOT_SLOTS_MAX];
    let mut max_slot: Option<usize> = None;
    for entry in entries {
        if !scene_entry_is_user_root(entry.entity_id) {
            continue;
        }
        let slot = (entry.entity_id - USER_ROOT_ENTITY_FIRST) as usize;
        if seen[slot] {
            return Err(UserRootSlotsError::Duplicate {
                entity_id: entry.entity_id,
            });
        }
        seen[slot] = true;
        max_slot = Some(max_slot.map_or(slot, |m| m.max(slot)));
    }
    let Some(max_slot) = max_slot else {
        return Err(UserRootSlotsError::Empty);
    };
    let n = max_slot + 1;
    for (slot, &present) in seen.iter().enumerate().take(n) {
        if !present {
            return Err(UserRootSlotsError::Gap {
                missing_entity_id: USER_ROOT_ENTITY_FIRST + slot as u32,
            });
        }
    }
    Ok(n)
}

/// Normalized SceneEntry quat xyzw (proto3 zero → identity; x002c).
pub fn scene_entry_quat_xyzw(entry: &SceneEntry) -> [f64; 4] {
    let n2 = entry.qx * entry.qx + entry.qy * entry.qy + entry.qz * entry.qz + entry.qw * entry.qw;
    if !n2.is_finite() || n2 < 1e-24 {
        return ENTITY_QUAT_IDENTITY;
    }
    let inv = 1.0 / n2.sqrt();
    [
        entry.qx * inv,
        entry.qy * inv,
        entry.qz * inv,
        entry.qw * inv,
    ]
}

/// SceneEntry scale (x002c).
///
/// - all-zero → unit `(1,1,1)` (proto3 unset)
/// - any non-finite component → unit (poisoned JSON must not seed NaN Frames)
/// - partial zeros / negatives kept (draw may flatten or mirror; host collider ignores scale)
pub fn scene_entry_scale(entry: &SceneEntry) -> [f64; 3] {
    if entry.sx == 0.0 && entry.sy == 0.0 && entry.sz == 0.0 {
        return ENTITY_SCALE_ONE;
    }
    if !entry.sx.is_finite() || !entry.sy.is_finite() || !entry.sz.is_finite() {
        return ENTITY_SCALE_ONE;
    }
    [entry.sx, entry.sy, entry.sz]
}

/// Write identity-or-normalized TRS onto `entry` (for publishers / JSON bridges).
pub fn normalize_scene_entry_trs(entry: &mut SceneEntry) {
    let q = scene_entry_quat_xyzw(entry);
    let s = scene_entry_scale(entry);
    entry.qx = q[0];
    entry.qy = q[1];
    entry.qz = q[2];
    entry.qw = q[3];
    entry.sx = s[0];
    entry.sy = s[1];
    entry.sz = s[2];
}
