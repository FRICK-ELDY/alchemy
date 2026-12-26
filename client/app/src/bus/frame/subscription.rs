//! Cell / lod Interest subscription helpers (x00c6 / x00c7 / x011a).
//!
//! Guarantees: Moore per-key ≤27 sync; near/lod prune keep local root; AOI periodic prune gate.
//! Non-guarantees: `|` union delivery; lod snapshot; raising Full-drop capacity.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_protocol::{
    cell_to_lod_cell, frame_cell_key, frame_lod_key, moore_neighborhood_cells,
    scene_entry_is_user_root, MOORE_NEIGHBORHOOD_LEN,
};
use alchemy_shared_sim::spatial::CellId;
use anyhow::Result;
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::scene::{self, SharedState, LOCAL_USER_ROOT_UNSET};
pub(crate) const AOI_PERIODIC_PRUNE_INTERVAL: Duration = Duration::from_secs(5);

/// Whether a periodic AOI prune may run (x0107).
pub(crate) fn aoi_periodic_prune_due(last_prune_at: Option<Instant>, now: Instant) -> bool {
    match last_prune_at {
        None => true,
        Some(t) => now.saturating_duration_since(t) >= AOI_PERIODIC_PRUNE_INTERVAL,
    }
}

/// Poll interval for wire-position interest center checks (x00c1).
pub(crate) const CELL_INTEREST_POLL: Duration = Duration::from_millis(250);

/// Wire xyz for interest when Presence has assigned `local_user_root` and the entity exists.
pub(crate) fn wire_user_root_xyz(shared: &SharedState) -> Option<[f64; 3]> {
    let id = shared.local_user_root();
    if id == LOCAL_USER_ROOT_UNSET {
        return None;
    }
    let p = shared.world.read().pose(id)?;
    Some([f64::from(p.x), f64::from(p.y), f64::from(p.z)])
}

/// Advance interest center only after hysteresis trips; then snap to world `CellId` (x00c1).
pub(crate) fn maybe_advance_interest_center(current: CellId, xyz: [f64; 3]) -> CellId {
    let origin = current.origin_f64();
    let local = [
        (xyz[0] - origin[0]) as f32,
        (xyz[1] - origin[1]) as f32,
        (xyz[2] - origin[2]) as f32,
    ];
    match current.should_cross_cell(local) {
        Some(_) => CellId::from_world_f64(xyz[0], xyz[1], xyz[2]),
        None => current,
    }
}

/// Moore neighborhood as a set (x00c6 Interest).
pub(crate) fn moore_cell_set(center: CellId) -> HashSet<[i32; 3]> {
    moore_neighborhood_cells(center.0[0], center.0[1], center.0[2])
        .into_iter()
        .collect()
}

/// LodCell derived from a fine interest center (x00c7).
pub(crate) fn lod_center_from_fine(center: CellId) -> [i32; 3] {
    cell_to_lod_cell(center.0[0], center.0[1], center.0[2])
}

/// Lod Moore neighborhood as a set (x00c7 mid-band).
pub(crate) fn moore_lod_set(lod_center: [i32; 3]) -> HashSet<[i32; 3]> {
    moore_neighborhood_cells(lod_center[0], lod_center[1], lod_center[2])
        .into_iter()
        .collect()
}

/// Drop entity poses outside near Interest; keep local root and mid-band remote roots in lod.
///
/// x00c6 exit + x00c7c: world/static outside near are removed; remote `user_root` still inside
/// `lod` Moore survive so mid-band sync is not wiped by near prune.
pub(crate) fn prune_entities_outside_moore(
    world: &mut scene::WorldView,
    near: &HashSet<[i32; 3]>,
    lod: Option<&HashSet<[i32; 3]>>,
    keep_id: u32,
) {
    world.entities.retain(|id, pose| {
        if keep_id != LOCAL_USER_ROOT_UNSET && *id == keep_id {
            return true;
        }
        let fine =
            CellId::from_world_f64(f64::from(pose.x), f64::from(pose.y), f64::from(pose.z)).0;
        if near.contains(&fine) {
            return true;
        }
        if let Some(lod) = lod {
            if scene_entry_is_user_root(*id) {
                let lc = cell_to_lod_cell(fine[0], fine[1], fine[2]);
                return lod.contains(&lc);
            }
        }
        false
    });
    world
        .entity_holders
        .retain(|id, _| world.entities.contains_key(id));
}

pub(crate) fn snapshot_world_poses_for_epoch(
    world: &scene::WorldView,
) -> HashMap<u32, crate::sync::epoch_mirror::KinematicPose> {
    world
        .entities
        .iter()
        .map(|(&id, p)| {
            (
                id,
                crate::sync::epoch_mirror::KinematicPose {
                    x: p.x,
                    y: p.y,
                    z: p.z,
                    qx: p.qx,
                    qy: p.qy,
                    qz: p.qz,
                    qw: p.qw,
                    sx: p.sx,
                    sy: p.sy,
                    sz: p.sz,
                },
            )
        })
        .collect()
}

pub(crate) fn prune_shared_outside_moore(
    shared: &SharedState,
    near: &HashSet<[i32; 3]>,
    lod: Option<&HashSet<[i32; 3]>>,
) {
    let keep = shared.local_user_root();
    let (poses, tick) = {
        let Some(mut world) = shared.world.try_write() else {
            return;
        };
        let before = world.entities.len();
        prune_entities_outside_moore(&mut world, near, lod, keep);
        if world.entities.len() == before {
            world.skip_publish();
        }
        let tick = world.last_frame_tick.unwrap_or(0);
        (snapshot_world_poses_for_epoch(&world), tick)
    };
    // Pose-only: AOI prune must not advance near jitter (host_time_ms=0 would collapse α).
    crate::sync::epoch_mirror::ingest_applied_world_poses(&shared.epoch, &poses, tick);
}

/// Drop remote `user_root` poses whose LodCell is outside mid-band Interest (x00c7c exit).
pub(crate) fn prune_lod_user_roots_outside(
    world: &mut scene::WorldView,
    lod: &HashSet<[i32; 3]>,
    near: &HashSet<[i32; 3]>,
    keep_id: u32,
) {
    world.entities.retain(|id, pose| {
        if keep_id != LOCAL_USER_ROOT_UNSET && *id == keep_id {
            return true;
        }
        if !scene_entry_is_user_root(*id) {
            return true;
        }
        let fine =
            CellId::from_world_f64(f64::from(pose.x), f64::from(pose.y), f64::from(pose.z)).0;
        if near.contains(&fine) {
            return true;
        }
        let lc = cell_to_lod_cell(fine[0], fine[1], fine[2]);
        lod.contains(&lc)
    });
    world
        .entity_holders
        .retain(|id, _| world.entities.contains_key(id));
}

pub(crate) fn prune_shared_lod_outside(
    shared: &SharedState,
    lod: &HashSet<[i32; 3]>,
    near: &HashSet<[i32; 3]>,
) {
    let keep = shared.local_user_root();
    let (poses, tick) = {
        let Some(mut world) = shared.world.try_write() else {
            return;
        };
        let before = world.entities.len();
        prune_lod_user_roots_outside(&mut world, lod, near, keep);
        if world.entities.len() == before {
            world.skip_publish();
        }
        let tick = world.last_frame_tick.unwrap_or(0);
        (snapshot_world_poses_for_epoch(&world), tick)
    };
    crate::sync::epoch_mirror::ingest_applied_world_poses(&shared.epoch, &poses, tick);
}

pub(crate) fn sync_moore_cell_subscribers(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    center: CellId,
    tx: &SyncSender<ZBytes>,
    dropped_backpressure: &Arc<AtomicU64>,
    subs: &mut HashMap<[i32; 3], zenoh::pubsub::Subscriber<()>>,
) -> Result<()> {
    let wanted = moore_cell_set(center);
    debug_assert!(wanted.len() <= MOORE_NEIGHBORHOOD_LEN);
    // Declare missing first so a mid-failure still leaves a superset (safer than holes).
    for cell in &wanted {
        if subs.contains_key(cell) {
            continue;
        }
        let key = frame_cell_key(room_id, wire_cap, cell[0], cell[1], cell[2]);
        let tx = tx.clone();
        let dropped_backpressure = Arc::clone(dropped_backpressure);
        let sub = session
            .declare_subscriber(key.clone())
            .callback(move |sample| match tx.try_send(sample.payload().clone()) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    dropped_backpressure.fetch_add(1, Ordering::Relaxed);
                }
                Err(TrySendError::Disconnected(_)) => {}
            })
            .wait()
            .map_err(|e| anyhow::anyhow!("declare_subscriber cell {key}: {e}"))?;
        subs.insert(*cell, sub);
    }
    subs.retain(|cell, _| wanted.contains(cell));
    Ok(())
}

/// Fan-in LodCell Moore subscribers (per-key ≤27 · x00c7c). Separate channel from near cell.
pub(crate) fn sync_moore_lod_subscribers(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    lod_center: [i32; 3],
    tx: &SyncSender<ZBytes>,
    dropped_backpressure: &Arc<AtomicU64>,
    subs: &mut HashMap<[i32; 3], zenoh::pubsub::Subscriber<()>>,
) -> Result<()> {
    let wanted = moore_lod_set(lod_center);
    debug_assert!(wanted.len() <= MOORE_NEIGHBORHOOD_LEN);
    for cell in &wanted {
        if subs.contains_key(cell) {
            continue;
        }
        let key = frame_lod_key(room_id, wire_cap, cell[0], cell[1], cell[2]);
        let tx = tx.clone();
        let dropped_backpressure = Arc::clone(dropped_backpressure);
        let sub = session
            .declare_subscriber(key.clone())
            .callback(move |sample| match tx.try_send(sample.payload().clone()) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    dropped_backpressure.fetch_add(1, Ordering::Relaxed);
                }
                Err(TrySendError::Disconnected(_)) => {}
            })
            .wait()
            .map_err(|e| anyhow::anyhow!("declare_subscriber lod {key}: {e}"))?;
        subs.insert(*cell, sub);
    }
    subs.retain(|cell, _| wanted.contains(cell));
    Ok(())
}
