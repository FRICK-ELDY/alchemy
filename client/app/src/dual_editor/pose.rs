//! 3D world pose resolution, port anchor math, and non-coplanar cubic Bezier control-point
//! synthesis for Unpacked `FormulaNode` cards (s-913).
//!
//! Guarantees:
//! - Non-finite positions, rotations, scales, or Bezier tangents fail closed (`None`).
//! - Ancestor traversal is bounded by `MAX_PARENT_HOPS` (64) to prevent cycle loops.
//!
//! Non-guarantees:
//! - Automatic graph layout algorithms (only minimal deterministic grid fallback when a child
//!   Slot has no explicit `POS_X/Y/Z` transform).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{EntityId, PropValue, SceneStore};
use glam::{Quat, Vec3};

use crate::scene::SharedState;
use crate::sync::epoch_view::DisplayFrame;

/// Default 3D node card dimensions in meters.
pub const CARD_WIDTH_M: f32 = 0.28;
pub const CARD_HEIGHT_M: f32 = 0.16;
/// Port dot radius in meters.
pub const PORT_DOT_RADIUS_M: f32 = 0.011;

const FALLBACK_GRID_STEP_X: f32 = 0.36;
const FALLBACK_GRID_STEP_Y: f32 = 0.22;
const FALLBACK_GRID_COLS: usize = 6;
const MAX_PARENT_HOPS: usize = 64;

/// Pose source for resolving 3D world transforms of Unpacked `FormulaNode` child Slots.
#[derive(Clone, Copy)]
pub enum PoseSource<'a> {
    /// Live client path: `SharedState` Grab/prediction pose -> `DisplayFrame` -> `SceneStore` fallback.
    Shared {
        shared: &'a SharedState,
        display: Option<&'a DisplayFrame>,
    },
    /// Pure `SceneStore` transform resolution (unit tests / offline).
    #[cfg_attr(not(test), allow(dead_code))]
    StoreOnly,
}

/// Resolved 3D world pose for one node card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeWorldPose {
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: f32,
}

#[inline]
pub fn data_input_port_local(slot: u8, count: u8, scale: f32) -> Vec3 {
    let count = count.max(1) as f32;
    let frac = (slot as f32 + 0.5) / count;
    let y_span = CARD_HEIGHT_M * 0.52;
    let y = (0.5 - frac) * y_span - CARD_HEIGHT_M * 0.12;
    Vec3::new(-CARD_WIDTH_M * 0.5 * scale, y * scale, 0.002 * scale)
}

#[inline]
pub fn impulse_input_port_local(scale: f32) -> Vec3 {
    Vec3::new(
        -CARD_WIDTH_M * 0.5 * scale,
        CARD_HEIGHT_M * 0.24 * scale,
        0.002 * scale,
    )
}

#[inline]
pub fn data_output_port_local(scale: f32) -> Vec3 {
    Vec3::new(
        CARD_WIDTH_M * 0.5 * scale,
        -CARD_HEIGHT_M * 0.04 * scale,
        0.002 * scale,
    )
}

#[inline]
pub fn impulse_output_port_local(scale: f32) -> Vec3 {
    impulse_output_port_local_slot(0, 1, scale)
}

/// Local anchor for Impulse output port `slot` (`0` = Primary/True, `1` = Alt/False) when a
/// node exposes `count` Impulse outputs (`1` or `2`; s-1057).
#[inline]
pub fn impulse_output_port_local_slot(slot: u8, count: u8, scale: f32) -> Vec3 {
    let y = if count <= 1 {
        CARD_HEIGHT_M * 0.24
    } else if slot == 0 {
        CARD_HEIGHT_M * 0.28
    } else {
        CARD_HEIGHT_M * 0.06
    };
    Vec3::new(CARD_WIDTH_M * 0.5 * scale, y * scale, 0.002 * scale)
}

/// Transform a card-local offset into world space.
#[inline]
pub fn port_world_pos(pose: NodeWorldPose, local_offset: Vec3) -> Vec3 {
    pose.pos + pose.rot * local_offset
}

/// Synthesize non-coplanar 3D cubic Bezier control points `(p0, p1, p2, p3)` between
/// an output port and an input port with arbitrary 3D orientations.
///
/// Returns `None` fail-closed if any coordinate or direction is non-finite.
pub fn compute_bezier_controls(
    p0: Vec3,
    src_rot: Quat,
    p3: Vec3,
    dst_rot: Quat,
) -> Option<(Vec3, Vec3, Vec3, Vec3)> {
    if !p0.is_finite() || !p3.is_finite() || !src_rot.is_finite() || !dst_rot.is_finite() {
        return None;
    }
    let out_dir = (src_rot * Vec3::X).normalize_or_zero();
    let in_dir = (dst_rot * -Vec3::X).normalize_or_zero();
    if !out_dir.is_finite()
        || !in_dir.is_finite()
        || out_dir.length_squared() < 1e-6
        || in_dir.length_squared() < 1e-6
    {
        return None;
    }
    let dist = p0.distance(p3);
    if !dist.is_finite() {
        return None;
    }
    let handle = (dist * 0.35).clamp(0.06, 0.65);
    let p1 = p0 + out_dir * handle;
    let p2 = p3 + in_dir * handle;
    if !p1.is_finite() || !p2.is_finite() {
        return None;
    }
    Some((p0, p1, p2, p3))
}

pub(super) fn resolve_node_pose(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    entity_id: EntityId,
    root_entity_id: EntityId,
    fallback_slot_idx: usize,
) -> Option<NodeWorldPose> {
    let from_live = match pose_source {
        PoseSource::Shared { shared, display } => shared
            .canvas_display_pose(entity_id, display)
            .and_then(|p| sanitize_pose([p.x, p.y, p.z], [p.qx, p.qy, p.qz, p.qw], p.sx)),
        PoseSource::StoreOnly => None,
    };
    if let Some(pose) = from_live {
        return Some(pose);
    }

    let (mut pose, has_explicit_pos) = resolve_store_world_pose(store, entity_id)?;
    if !has_explicit_pos {
        let root_pos = resolve_store_world_pose(store, root_entity_id)
            .map(|(p, _)| p.pos)
            .unwrap_or(Vec3::ZERO);
        let col = (fallback_slot_idx % FALLBACK_GRID_COLS) as f32;
        let row = (fallback_slot_idx / FALLBACK_GRID_COLS) as f32;
        pose.pos =
            root_pos + Vec3::new(col * FALLBACK_GRID_STEP_X, row * FALLBACK_GRID_STEP_Y, 0.0);
        if !pose.pos.is_finite() {
            return None;
        }
    }
    Some(pose)
}

fn resolve_store_world_pose(
    store: &SceneStore,
    entity_id: EntityId,
) -> Option<(NodeWorldPose, bool)> {
    let mut chain: Vec<EntityId> = Vec::new();
    let mut cur = Some(entity_id);
    for _ in 0..=MAX_PARENT_HOPS {
        let Some(eid) = cur else {
            break;
        };
        if !store.is_live(eid) {
            return None;
        }
        chain.push(eid);
        cur = store.parent(eid);
    }
    if cur.is_some() {
        return None;
    }

    let has_explicit_pos = store.property(entity_id, edit_field_id::POS_X).is_some()
        || store.property(entity_id, edit_field_id::POS_Y).is_some()
        || store.property(entity_id, edit_field_id::POS_Z).is_some();

    let mut world_pos = Vec3::ZERO;
    let mut world_rot = Quat::IDENTITY;
    let mut world_scale = 1.0f32;

    for &eid in chain.iter().rev() {
        let local_pos = Vec3::new(
            read_f32_or_zero(store, eid, edit_field_id::POS_X)?,
            read_f32_or_zero(store, eid, edit_field_id::POS_Y)?,
            read_f32_or_zero(store, eid, edit_field_id::POS_Z)?,
        );
        let local_rot = read_quat_xyzw(store, eid)?;
        let local_scale = read_uniform_scale(store, eid)?;
        world_pos += world_rot * (local_pos * world_scale);
        world_rot = (world_rot * local_rot).normalize();
        world_scale *= local_scale;
        if !world_pos.is_finite() || !world_rot.is_finite() || !world_scale.is_finite() {
            return None;
        }
    }

    Some((
        NodeWorldPose {
            pos: world_pos,
            rot: world_rot,
            scale: world_scale.abs().clamp(0.1, 10.0),
        },
        has_explicit_pos,
    ))
}

fn read_f32_or_zero(store: &SceneStore, eid: EntityId, fid: u32) -> Option<f32> {
    match store.property(eid, fid) {
        None => Some(0.0),
        Some(PropValue::F32(v)) if v.is_finite() => Some(*v),
        Some(_) => None,
    }
}

fn read_quat_xyzw(store: &SceneStore, eid: EntityId) -> Option<Quat> {
    match store.property(eid, edit_field_id::ROT_QUAT) {
        None => Some(Quat::IDENTITY),
        Some(PropValue::F32x4(q)) if q.iter().all(|v| v.is_finite()) => {
            let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
            if quat.length_squared() > 1e-8 && quat.is_finite() {
                Some(quat.normalize())
            } else {
                Some(Quat::IDENTITY)
            }
        }
        Some(_) => None,
    }
}

fn read_uniform_scale(store: &SceneStore, eid: EntityId) -> Option<f32> {
    match store.property(eid, edit_field_id::SCALE_X) {
        None => Some(1.0),
        Some(PropValue::F32(v)) if v.is_finite() && *v > 0.0 => Some(*v),
        Some(_) => None,
    }
}

fn sanitize_pose(pos: [f32; 3], rot: [f32; 4], scale: f32) -> Option<NodeWorldPose> {
    let pos = Vec3::from(pos);
    if !pos.is_finite() {
        return None;
    }
    let q = Quat::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
    let rot = if q.length_squared() > 1e-8 && q.is_finite() {
        q.normalize()
    } else {
        Quat::IDENTITY
    };
    let scale = if scale.is_finite() && scale.abs() > 1e-4 {
        scale.abs().clamp(0.1, 10.0)
    } else {
        1.0
    };
    Some(NodeWorldPose { pos, rot, scale })
}
