//! Mid-band Avatar sync LOD delta application, batch drain, and enter-snapshot scheduling.

use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Instant;

use alchemy_protocol::decode_limits::{check_frame, check_payload_bytes, WireClass};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{frame_entities_finite, verify_frame};
use alchemy_protocol::{scene_entry_is_user_root, Message, RenderFrame};
use alchemy_shared_sim::sim_pages::CellId;
use zenoh::bytes::ZBytes;

use super::sample_gate::FrameGateCounters;
use super::subscription::snapshot_world_poses_for_epoch;
use crate::bus::wire::open_zenoh_payload;
use crate::scene::{self, EntityPose, SharedState, LOCAL_USER_ROOT_UNSET};

fn entity_pose_unchanged(existing: &EntityPose, e: &alchemy_protocol::Entity) -> bool {
    existing.x == e.x as f32
        && existing.y == e.y as f32
        && existing.z == e.z as f32
        && existing.qx == e.qx as f32
        && existing.qy == e.qy as f32
        && existing.qz == e.qz as f32
        && existing.qw == e.qw as f32
        && existing.sx == e.sx as f32
        && existing.sy == e.sy as f32
        && existing.sz == e.sz as f32
        && existing.r == e.r
        && existing.g == e.g
        && existing.b == e.b
        && existing.a == e.a
}

fn lod_remove_blocked_by_near(
    world: &scene::WorldView,
    id: u32,
    near: &HashSet<[i32; 3]>,
    keep_id: u32,
) -> bool {
    if keep_id != LOCAL_USER_ROOT_UNSET && id == keep_id {
        return true;
    }
    if !scene_entry_is_user_root(id) {
        return true;
    }
    if let Some(existing) = world.entities.get(&id) {
        let existing_cell = CellId::from_world_f64(
            f64::from(existing.x),
            f64::from(existing.y),
            f64::from(existing.z),
        )
        .0;
        if near.contains(&existing_cell) {
            return true;
        }
    }
    false
}

/// Apply mid-band lod upserts/removes without touching frame tick authority (x00c7c).
///
/// Near wins: skip ids whose current or incoming fine cell is inside `near`, and never
/// overwrite / remove local `user_root`. Host lod is an occupied roster + exit removes.
/// Unchanged roster re-sends do not count as applied (avoids redundant epoch ingest).
///
/// Order matches cell (x00c3): upserts first, then removes. When `merge` is true,
/// same-tick cross-LodCell removes of a guarded id are skipped unless that id is also in
/// this frame's upserts (within-frame upsert∩remove → remove wins).
pub(super) fn apply_lod_delta_entities(
    world: &mut scene::WorldView,
    upserts: &[alchemy_protocol::Entity],
    removes: &[u32],
    near: &HashSet<[i32; 3]>,
    keep_id: u32,
    merge: bool,
    upsert_guard: &mut HashSet<u32>,
) -> usize {
    let mut applied = 0usize;
    let upsert_ids_this_frame: HashSet<u32> = if merge {
        upserts.iter().map(|e| e.id).collect()
    } else {
        HashSet::new()
    };

    for e in upserts {
        if !scene_entry_is_user_root(e.id) {
            continue;
        }
        if keep_id != LOCAL_USER_ROOT_UNSET && e.id == keep_id {
            continue;
        }
        let incoming = CellId::from_world_f64(e.x, e.y, e.z).0;
        if near.contains(&incoming) {
            continue;
        }
        if let Some(existing) = world.entities.get(&e.id) {
            let existing_cell = CellId::from_world_f64(
                f64::from(existing.x),
                f64::from(existing.y),
                f64::from(existing.z),
            )
            .0;
            if near.contains(&existing_cell) {
                continue;
            }
            if entity_pose_unchanged(existing, e) {
                world.entity_holders.insert(e.id, e.holder);
                if merge {
                    upsert_guard.insert(e.id);
                }
                continue;
            }
        }
        world.entities.insert(
            e.id,
            EntityPose {
                x: e.x as f32,
                y: e.y as f32,
                z: e.z as f32,
                qx: e.qx as f32,
                qy: e.qy as f32,
                qz: e.qz as f32,
                qw: e.qw as f32,
                sx: e.sx as f32,
                sy: e.sy as f32,
                sz: e.sz as f32,
                r: e.r,
                g: e.g,
                b: e.b,
                a: e.a,
            },
        );
        world.entity_holders.insert(e.id, e.holder);
        if merge {
            upsert_guard.insert(e.id);
        }
        applied += 1;
    }

    for &id in removes {
        if lod_remove_blocked_by_near(world, id, near, keep_id) {
            continue;
        }
        // Cross-LodCell (x00c3-equivalent): skip remove when a same-tick upsert already landed.
        if merge && !upsert_ids_this_frame.contains(&id) && upsert_guard.contains(&id) {
            continue;
        }
        if world.entities.remove(&id).is_some() {
            world.entity_holders.remove(&id);
            if merge {
                upsert_guard.remove(&id);
            }
            applied += 1;
        }
    }
    applied
}

/// Apply a drain of verified lod frames with same-tick LodCell merge (x00c7c / x00c3).
///
/// Frames are sorted by ascending `tick` first so a backlog of multiple host batches
/// cannot let an older tick overwrite a newer one after `upsert_guard` resets.
///
/// Returns `(frames_with_changes, epoch_tick)` where `epoch_tick` is the max tick among
/// frames that contributed at least one apply (0 if none).
pub(super) fn apply_lod_drain_frames(
    world: &mut scene::WorldView,
    frames: &mut [RenderFrame],
    near: &HashSet<[i32; 3]>,
    keep_id: u32,
) -> (usize, u64) {
    frames.sort_by_key(|f| f.tick);
    let mut upsert_guard: HashSet<u32> = HashSet::new();
    let mut guard_tick: Option<u64> = None;
    let mut frames_with_changes = 0usize;
    let mut epoch_tick = 0u64;
    for frame in frames.iter() {
        if guard_tick != Some(frame.tick) {
            upsert_guard.clear();
            guard_tick = Some(frame.tick);
        }
        let n = apply_lod_delta_entities(
            world,
            &frame.upserts,
            &frame.removes,
            near,
            keep_id,
            true,
            &mut upsert_guard,
        );
        if n == 0 {
            continue;
        }
        frames_with_changes = frames_with_changes.saturating_add(1);
        epoch_tick = epoch_tick.max(frame.tick);
    }
    (frames_with_changes, epoch_tick)
}

/// Interest-enter snapshot scheduling (x00c6b): rate-limit delays fetch; never drops the need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnterSnapAction {
    Idle,
    WaitCooldown,
    FetchNow,
}

pub(super) fn enter_snapshot_action(
    pending: bool,
    now: Instant,
    cooldown_until: Instant,
) -> EnterSnapAction {
    if !pending {
        EnterSnapAction::Idle
    } else if now < cooldown_until {
        EnterSnapAction::WaitCooldown
    } else {
        EnterSnapAction::FetchNow
    }
}

/// Decode + verify a lod sample (no world mutation · x00c7c).
fn decode_verified_lod_frame(
    shared: &SharedState,
    bytes: &ZBytes,
    gates: &mut FrameGateCounters,
) -> Option<RenderFrame> {
    let payload = match open_zenoh_payload(shared, AeadKind::Frame, bytes) {
        Ok((pt, _)) => pt,
        Err(err) => {
            gates.dropped_aead += 1;
            log::warn!("drop RenderFrame lod: AEAD: {err}");
            return None;
        }
    };
    if let Err(err) = check_payload_bytes(WireClass::Frame, payload.len()) {
        gates.dropped_limits += 1;
        log::warn!("drop RenderFrame lod: {err}");
        return None;
    }
    let frame = match RenderFrame::decode(payload.as_ref()) {
        Ok(f) => f,
        Err(err) => {
            log::warn!("RenderFrame lod decode failed: {err}");
            return None;
        }
    };
    if let Err(err) = check_frame(&frame) {
        gates.dropped_limits += 1;
        log::warn!("drop RenderFrame lod: {err}");
        return None;
    }
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone());
    let Some(host_pub) = host_pub else {
        log::warn!("drop RenderFrame lod: host_pub not yet known from Manifest");
        return None;
    };
    if let Err(err) = verify_frame(&host_pub, &frame) {
        log::warn!("drop RenderFrame lod: bad host_sig: {err}");
        return None;
    }
    if !frame_entities_finite(&frame) {
        log::warn!(
            "drop RenderFrame lod: non-finite entity fields (tick={})",
            frame.tick
        );
        return None;
    }
    Some(frame)
}

/// Drain pending lod samples: apply all under one world lock, then **one** pose-only
/// epoch ingest (avoids flipping PublishedPair once per LodCell · x00c7c).
pub(super) fn drain_lod_samples(
    shared: &SharedState,
    lod_rx: &mpsc::Receiver<ZBytes>,
    near: &HashSet<[i32; 3]>,
    gates: &mut FrameGateCounters,
) {
    let mut frames = Vec::new();
    while let Ok(bytes) = lod_rx.try_recv() {
        if let Some(frame) = decode_verified_lod_frame(shared, &bytes, gates) {
            frames.push(frame);
        }
    }
    if frames.is_empty() {
        return;
    }
    let keep = shared.local_user_root();
    let (poses_for_epoch, epoch_tick) = {
        let Ok(mut world) = shared.world.lock() else {
            log::warn!("drop RenderFrame lod: world lock poisoned/failed");
            return;
        };
        let (changed, epoch_tick) = apply_lod_drain_frames(&mut world, &mut frames, near, keep);
        if changed == 0 {
            return;
        }
        gates.applied = gates.applied.saturating_add(changed as u64);
        (snapshot_world_poses_for_epoch(&world), epoch_tick)
    };
    crate::sync::epoch_mirror::ingest_applied_world_poses(
        &shared.epoch,
        &poses_for_epoch,
        epoch_tick,
    );
}
