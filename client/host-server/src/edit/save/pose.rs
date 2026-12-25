//! Pure pose sanitization, sparse metadata extraction, volatile UI filtering,
//! and parent-before-child topological ordering for Room Save (`s-1104`).
//!
//! Guarantees: non-finite or zero-norm quaternions/poses fall back to safe finite identity
//! defaults; volatile UI subtrees (`SceneInspector=29`, `ContextRadialRoot=30`,
//! `NodeBrowser=41`) are excluded deterministically.
//! Non-guarantees: HTTP transport or ledger mutation.

use std::collections::HashSet;

use crate::live_edit::LiveEditLedger;
use crate::room_token::{SceneComponentRecord, SceneEntryMeta, SceneFieldPatch};

pub(super) fn is_volatile_ui_component_kind(kind: u16) -> bool {
    matches!(
        alchemy_shared_sim::ComponentKind::from_u16(kind),
        Some(
            alchemy_shared_sim::ComponentKind::SceneInspector
                | alchemy_shared_sim::ComponentKind::ContextRadialRoot
                | alchemy_shared_sim::ComponentKind::NodeBrowser
        )
    )
}

/// True when `kind` is a volatile session component attached to a canonical entity (`user_root`)
/// whose component record alone must be excluded from Room Save (`AvatarWearer` · s-1148).
pub(super) fn is_volatile_avatar_component_kind(kind: u16) -> bool {
    matches!(
        alchemy_shared_sim::ComponentKind::from_u16(kind),
        Some(alchemy_shared_sim::ComponentKind::AvatarWearer)
    )
}

pub(super) fn collect_volatile_ui_subtree_ids(
    led: &LiveEditLedger,
    components: &[SceneComponentRecord],
) -> HashSet<u32> {
    let mut ids = HashSet::new();
    for c in components {
        if is_volatile_ui_component_kind(c.kind) {
            for eid in led.subtree_entity_ids(c.owner_entity_id) {
                ids.insert(eid);
            }
            ids.insert(c.owner_entity_id);
        }
    }
    ids
}

pub(super) fn topo_order_entity_ids(led: &LiveEditLedger, mut ids: Vec<u32>) -> Vec<u32> {
    ids.sort_unstable();
    let id_set: HashSet<u32> = ids.iter().copied().collect();
    let mut ordered = Vec::with_capacity(ids.len());
    let mut emitted = HashSet::with_capacity(ids.len());
    let mut remaining = ids;
    while !remaining.is_empty() {
        let mut next_remaining = Vec::new();
        let mut progress = false;
        for eid in remaining {
            let parent = led.parent_of(eid);
            if parent == 0 || !id_set.contains(&parent) || emitted.contains(&parent) {
                emitted.insert(eid);
                ordered.push(eid);
                progress = true;
            } else {
                next_remaining.push(eid);
            }
        }
        if !progress {
            ordered.extend(next_remaining);
            break;
        }
        remaining = next_remaining;
    }
    ordered
}

pub(super) fn apply_live_pose_to_entry(
    entry: &mut alchemy_protocol::SceneEntry,
    p: &alchemy_protocol::Entity,
) {
    let (x, y, z, qx, qy, qz, qw, sx, sy, sz) = live_pose_tuple(Some(p));
    entry.x = x;
    entry.y = y;
    entry.z = z;
    entry.qx = qx;
    entry.qy = qy;
    entry.qz = qz;
    entry.qw = qw;
    entry.sx = sx;
    entry.sy = sy;
    entry.sz = sz;
}

pub(super) fn live_pose_tuple(
    pose: Option<&alchemy_protocol::Entity>,
) -> (f64, f64, f64, f64, f64, f64, f64, f64, f64, f64) {
    let Some(p) = pose else {
        return (0.0, 1.5, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
    };
    let finite_or = |v: f64, d: f64| if v.is_finite() { v } else { d };
    let scale_or = |v: f64| {
        if v > 0.0 && v <= 1000.0 && v.is_finite() {
            v
        } else {
            1.0
        }
    };
    let quat_ok = p.qx.is_finite()
        && p.qy.is_finite()
        && p.qz.is_finite()
        && p.qw.is_finite()
        && p.qx.abs() <= 1.0e6
        && p.qy.abs() <= 1.0e6
        && p.qz.abs() <= 1.0e6
        && p.qw.abs() <= 1.0e6
        && (p.qx * p.qx + p.qy * p.qy + p.qz * p.qz + p.qw * p.qw) > 1.0e-12;
    let (qx, qy, qz, qw) = if quat_ok {
        (p.qx, p.qy, p.qz, p.qw)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    (
        finite_or(p.x, 0.0),
        finite_or(p.y, 1.5),
        finite_or(p.z, 2.0),
        qx,
        qy,
        qz,
        qw,
        scale_or(p.sx),
        scale_or(p.sy),
        scale_or(p.sz),
    )
}

pub(super) fn diff_canonical_pose(
    field: &mut SceneFieldPatch,
    canon: &alchemy_protocol::SceneEntry,
    live: &alchemy_protocol::Entity,
) -> bool {
    const EPS: f64 = 1.0e-5;
    let mut dirty = false;
    if live.x.is_finite() && (live.x - canon.x).abs() > EPS {
        field.x = Some(live.x);
        dirty = true;
    }
    if live.y.is_finite() && (live.y - canon.y).abs() > EPS {
        field.y = Some(live.y);
        dirty = true;
    }
    if live.z.is_finite() && (live.z - canon.z).abs() > EPS {
        field.z = Some(live.z);
        dirty = true;
    }
    let [cqx, cqy, cqz, cqw] = alchemy_protocol::scene_entry_quat_xyzw(canon);
    let quat_finite = live.qx.is_finite()
        && live.qy.is_finite()
        && live.qz.is_finite()
        && live.qw.is_finite()
        && live.qx.abs() <= 1.0e6
        && live.qy.abs() <= 1.0e6
        && live.qz.abs() <= 1.0e6
        && live.qw.abs() <= 1.0e6;
    let q_norm_sq = live.qx * live.qx + live.qy * live.qy + live.qz * live.qz + live.qw * live.qw;
    if quat_finite
        && q_norm_sq > 1.0e-12
        && ((live.qx - cqx).abs() > EPS
            || (live.qy - cqy).abs() > EPS
            || (live.qz - cqz).abs() > EPS
            || (live.qw - cqw).abs() > EPS)
    {
        field.qx = Some(live.qx);
        field.qy = Some(live.qy);
        field.qz = Some(live.qz);
        field.qw = Some(live.qw);
        dirty = true;
    }
    let [csx, csy, csz] = alchemy_protocol::scene_entry_scale(canon);
    if live.sx > 0.0 && live.sx <= 1000.0 && live.sx.is_finite() && (live.sx - csx).abs() > EPS {
        field.sx = Some(live.sx);
        dirty = true;
    }
    if live.sy > 0.0 && live.sy <= 1000.0 && live.sy.is_finite() && (live.sy - csy).abs() > EPS {
        field.sy = Some(live.sy);
        dirty = true;
    }
    if live.sz > 0.0 && live.sz <= 1000.0 && live.sz.is_finite() && (live.sz - csz).abs() > EPS {
        field.sz = Some(live.sz);
        dirty = true;
    }
    dirty
}

pub(super) fn live_entry_meta(led: &LiveEditLedger, eid: u32) -> SceneEntryMeta {
    let name = match led.property_of(eid, alchemy_protocol::edit_field_id::NODE_NAME) {
        Some(alchemy_shared_sim::PropValue::Bytes(b)) => {
            std::str::from_utf8(b).unwrap_or("").to_owned()
        }
        _ => String::new(),
    };
    let active = match led.property_of(eid, alchemy_protocol::edit_field_id::NODE_ACTIVE) {
        Some(alchemy_shared_sim::PropValue::Bool(v)) => *v,
        _ => true,
    };
    let edit_scope_owner_sub =
        match led.property_of(eid, alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB) {
            Some(alchemy_shared_sim::PropValue::Bytes(b)) => {
                std::str::from_utf8(b).unwrap_or("").to_owned()
            }
            _ => String::new(),
        };
    SceneEntryMeta {
        name,
        active,
        edit_scope_owner_sub,
    }
}

pub(super) fn decode_hex_bytes(hex: &str) -> Option<Vec<u8>> {
    let (chunks, rem) = hex.as_bytes().as_chunks::<2>();
    if !rem.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(chunks.len());
    for pair in chunks {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}
