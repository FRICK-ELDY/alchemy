//! RenderFrame delta subscriber + snapshot convergence (x0023 / x0024 / x0029 / x00bf / x00c1 / x00c3 / x00c4 / x00c5 / x00c6).
//!
//! Guarantees:
//! - Frame finite / tick / `host_sig` verified before apply; snapshot requires non-empty `upserts`
//! - Tick gap beyond `FRAME_TICK_GAP_RESYNC` → delta not applied (world unchanged); `…/snapshot`
//!   replace via `fetch_snapshot`, rate-limited by `SNAPSHOT_GAP_RESYNC_COOLDOWN`
//! - Snapshot skips the tick gate so a racing delta cannot block convergence
//! - RenderFrame Entity carries quat + scale; client applies TRS (x0029)
//! - Class-specific decode byte/count limits and AEAD failure → drop (x003b)
//! - Default path is **cell mainline** (x00c5/x00c6): Room `…/frame` is **not** subscribed.
//!   `ALCHEMY_ROOM_FRAME=1` opts into Room `…/frame` only. Exactly one frame mode runs;
//!   both modes share apply crypto; tick gates differ (x00bf / x00c0 / x00c3): cell uses
//!   [`decide_cell_frame_tick`] (same-tick merge); Room uses [`decide_room_frame_tick`]
//! - Whichever mode is active may gap→Room `…/snapshot` (`gap_resync=true`); there is no
//!   cell-scoped snapshot
//! - **x00c6**: cell mainline subscribes Moore 3³ **per-key ≤27** (`frame_cell_key`), follows
//!   wire `local_user_root` with hysteresis (x00c1), diffs resub on center change. Interest
//!   **enter** (new Moore cell) → rate-limited Room snapshot that is **deferred, never
//!   dropped** (`enter_snapshot_pending`); P1-1 prefers `…/edit_log` catchup first when an
//!   edit watermark exists, then falls back to full Room snapshot for pose AOI; a successful
//!   **gap→Interest snapshot clears pending** (enter need already satisfied). **exit** prune
//!   runs in the same world lock as snapshot replace. Fan-in uses `try_send` (full → drop +
//!   count) so snapshot `get` cannot stall Zenoh callbacks. `…/frame/cell/*` is not the
//!   default path (debug/ACL helper only)
//! - **x0107**: host ≤1Hz cell keyframes recover missed soft-puts; client runs **periodic**
//!   Moore(+lod) exterior prune (AOI-invariant far ghosts) on
//!   [`subscription::AOI_PERIODIC_PRUNE_INTERVAL`]
//! - x00c2/x00c3: host may soft-put old-cell removes and new-cell upserts on the **same**
//!   `net_tick`. Client merges same-tick cell samples (cross-cell upsert guard; within-frame
//!   remove wins). Room same-tick override remains for the Room opt-out path / unit tests
//! - **x00c6c**: `NeedResync` / snapshot cooldown must not stop MoveIntent publish or owned
//!   prediction ticks (those run on other threads / input paths; this module only applies wire)
//! - Cell mainline exits when `session.is_closed()` (#525): `_tx_keep` would otherwise keep the
//!   mpsc alive after Zenoh callbacks drop, spamming `snapshot get failed: session closed`
//! - **x00c7c**: mid-band Avatar sync LOD — LodCell Moore ≤27 on `frame_lod_key`, ≤5 Hz host
//!   puts. Lod apply does **not** advance `last_frame_tick`. Near wins for the same
//!   `entity_id`. Near exit prune keeps remote `user_root` still inside lod Moore; lod exit
//!   prunes only `user_root` outside lod Moore. Epoch reflect uses
//!   [`crate::epoch_mirror::ingest_applied_world_poses`] (**pose only / jitter untouched**);
//!   lod `try_recv` drain batches world applies then **one** pose ingest per drain;
//!   same-tick LodCell samples merge like x00c3 (cross-LodCell upsert guard; within-frame
//!   upsert∩remove → remove wins); drain sorts frames by ascending `tick` before merge
//!
//! Non-guarantees: retransmission of missed deltas, reliable-delivery ACK channel, Manifest trust
//! (see `bus::manifest`; `host_pub` is read, not established here); host dual-publish stop;
//! Presence-unset follow; keyframe-interval-sub soft-put recovery (host ≤1Hz; Room frame not
//! subscribed to backfill); AOI-exterior continuous visibility; Moore `|` union delivery;
//! `FRAME_TICK_GAP_RESYNC` relaxation; lod snapshot; avatar mesh / bones on lod
//! Hot-path note: receive budget is Moore-bounded (≤27 cell + ≤27 lod keys). Snapshot / gap /
//! enter authority remains Room `…/snapshot`.

mod subscription;

#[cfg(test)]
pub(crate) use subscription::AOI_PERIODIC_PRUNE_INTERVAL;
pub(crate) use subscription::{
    aoi_periodic_prune_due, lod_center_from_fine, maybe_advance_interest_center, moore_cell_set,
    moore_lod_set, prune_entities_outside_moore, prune_shared_lod_outside,
    prune_shared_outside_moore, snapshot_world_poses_for_epoch, sync_moore_cell_subscribers,
    sync_moore_lod_subscribers, wire_user_root_xyz, CELL_INTEREST_POLL,
};

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::decode_limits::{check_frame, check_payload_bytes, WireClass};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{frame_entities_finite, verify_frame};
use alchemy_protocol::{
    decide_cell_frame_tick, decide_room_frame_tick, scene_entry_is_user_root, snapshot_key,
    FrameTickDecision, Message, RenderFrame, SnapshotQueryRequest, FRAME_TICK_GAP_RESYNC,
    MOORE_NEIGHBORHOOD_LEN,
};
use alchemy_shared_sim::sim_pages::CellId;
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::edit::fetch_edit_catchup;
use super::wire::{open_zenoh_payload, seal_zenoh_payload};
use super::GATE_LOG_INTERVAL;
use crate::scene::{self, EntityPose, SharedState, LOCAL_USER_ROOT_UNSET};

/// Outcome of [`apply_frame`] (x0023 / x0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyFrameOutcome {
    /// Entity table updated.
    Applied,
    /// Dropped (bad sig / stale / not ready); no resync.
    Dropped,
    /// Tick gap on a delta — do not apply; caller must `fetch_snapshot`.
    NeedResync,
}

/// Apply a tick-gated delta to a [`scene::WorldView`] (no crypto). Snapshot path skips the gate.
///
/// `from_room`: Room `…/frame` / snapshot use Room authority gate; cell interest uses
/// [`decide_cell_frame_tick`] (x00c3 same-tick merge).
/// On [`ApplyFrameOutcome::NeedResync`], the world is left unchanged.
fn apply_delta_entities(
    world: &mut scene::WorldView,
    tick: u64,
    upserts: &[alchemy_protocol::Entity],
    removes: &[u32],
    replace_entities: bool,
    from_room: bool,
) -> ApplyFrameOutcome {
    if !replace_entities {
        let decision = if from_room {
            decide_room_frame_tick(
                world.last_frame_tick,
                tick,
                FRAME_TICK_GAP_RESYNC,
                world.last_frame_from_room,
            )
        } else {
            decide_cell_frame_tick(
                world.last_frame_tick,
                tick,
                FRAME_TICK_GAP_RESYNC,
                world.last_frame_from_room,
            )
        };
        match decision {
            FrameTickDecision::DropStale => return ApplyFrameOutcome::Dropped,
            FrameTickDecision::ResyncSnapshot => return ApplyFrameOutcome::NeedResync,
            FrameTickDecision::Apply => {}
        }
    }

    let same_tick_cell_merge = !from_room
        && !replace_entities
        && world.last_frame_tick == Some(tick)
        && !world.last_frame_from_room;
    let tick_advanced = world.last_frame_tick != Some(tick);
    if from_room || replace_entities || tick_advanced {
        world.cell_tick_upsert_guard.clear();
    }

    if replace_entities {
        world.entities.clear();
        world.entity_holders.clear();
    }
    for e in upserts {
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
    }
    // Per-id membership for merge removes (avoid O(|removes|·|upserts|) scans).
    let upsert_ids_this_frame: std::collections::HashSet<u32> = if same_tick_cell_merge {
        upserts.iter().map(|e| e.id).collect()
    } else {
        std::collections::HashSet::new()
    };
    for id in removes {
        // Priority (x00c3): within-frame upserts∩removes → remove wins (host 契約).
        // Cross-cell: skip remove of id only when that id has no upsert this frame and is guarded.
        if same_tick_cell_merge
            && !upsert_ids_this_frame.contains(id)
            && world.cell_tick_upsert_guard.contains(id)
        {
            continue;
        }
        world.entities.remove(id);
        world.entity_holders.remove(id);
    }

    if !from_room && !replace_entities {
        for e in upserts {
            if world.entities.contains_key(&e.id) {
                world.cell_tick_upsert_guard.insert(e.id);
            } else {
                world.cell_tick_upsert_guard.remove(&e.id);
            }
        }
    }

    world.last_frame_tick = Some(tick);
    // Snapshot and Room commits are Room authority; cell leaves the flag false for override/merge.
    world.last_frame_from_room = from_room || replace_entities;
    ApplyFrameOutcome::Applied
}

/// Apply a verified frame. `replace_entities` clears the map first (snapshot convergence).
///
/// Snapshot contract (x0023): success requires **non-empty `upserts`**. Empty signed
/// frames (host not ready) must not set `snapshot_ok`. Snapshot also **skips** the
/// tick gate so a racing delta cannot block convergence.
///
/// Delta contract (x0024): tick advance beyond [`FRAME_TICK_GAP_RESYNC`] →
/// [`ApplyFrameOutcome::NeedResync`] (no partial apply).
fn apply_frame(
    shared: &SharedState,
    frame: RenderFrame,
    replace_entities: bool,
    from_room: bool,
    // When set on successful snapshot replace: prune Moore-exterior under the same lock
    // (x00c6 Interest exit — no Room-full ghost frame between replace and prune).
    interest_near: Option<&HashSet<[i32; 3]>>,
    // x00c7c: keep mid-band remote user_roots inside lod Moore across snapshot prune.
    interest_lod: Option<&HashSet<[i32; 3]>>,
) -> ApplyFrameOutcome {
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone());
    let Some(host_pub) = host_pub else {
        log::warn!("drop RenderFrame: host_pub not yet known from Manifest");
        return ApplyFrameOutcome::Dropped;
    };
    if let Err(err) = verify_frame(&host_pub, &frame) {
        log::warn!("drop RenderFrame: bad host_sig: {err}");
        return ApplyFrameOutcome::Dropped;
    }
    if !frame_entities_finite(&frame) {
        log::warn!(
            "drop RenderFrame: non-finite entity fields (tick={})",
            frame.tick
        );
        return ApplyFrameOutcome::Dropped;
    }
    if replace_entities && frame.upserts.is_empty() {
        log::warn!(
            "drop snapshot: empty upserts (tick={}); host not ready — retry later",
            frame.tick
        );
        return ApplyFrameOutcome::Dropped;
    }
    let keep_root = shared.local_user_root();
    // Single lock for tick gate + entity mutate (+ optional Interest prune).
    let Ok(mut world) = shared.world.lock() else {
        log::warn!("drop RenderFrame: world lock poisoned/failed");
        return ApplyFrameOutcome::Dropped;
    };
    let prev_tick = world.last_frame_tick;
    let outcome = apply_delta_entities(
        &mut world,
        frame.tick,
        &frame.upserts,
        &frame.removes,
        replace_entities,
        from_room,
    );
    if outcome == ApplyFrameOutcome::Applied && replace_entities {
        if let Some(near) = interest_near {
            prune_entities_outside_moore(&mut world, near, interest_lod, keep_root);
        }
    }
    // TRS + holder copy under world lock on Applied only; mirror after drop (avoid world ↔
    // epoch/owned_prediction lock order and keep DropStale/NeedResync lock-free w.r.t. owned).
    // Only clone `entity_holders` while a local Grab hold is active (0 alloc on non-grab frames).
    let applied_snapshot = if outcome == ApplyFrameOutcome::Applied {
        if frame.scene_rev > 0 {
            shared
                .last_observed_host_scene_rev
                .fetch_max(frame.scene_rev, Ordering::Relaxed);
        }
        let poses = world
            .entities
            .iter()
            .map(|(&id, p)| {
                (
                    id,
                    crate::epoch_mirror::KinematicPose {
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
            .collect::<std::collections::HashMap<_, _>>();
        let holders = shared.has_held_grab().then(|| world.entity_holders.clone());
        Some((poses, holders))
    } else {
        None
    };
    drop(world);
    match outcome {
        ApplyFrameOutcome::Dropped
            if !replace_entities && prev_tick.is_some_and(|p| frame.tick < p) =>
        {
            log::warn!(
                "drop RenderFrame: tick {} < last {}",
                frame.tick,
                prev_tick.unwrap_or(0)
            );
        }
        ApplyFrameOutcome::NeedResync => {
            log::warn!(
                "frame tick gap: got {} last {:?} (max_gap={FRAME_TICK_GAP_RESYNC}); defer delta → snapshot",
                frame.tick,
                prev_tick
            );
            // Verified host Frame still proves the host is alive (x007c stall / Inventory Live).
            shared.note_host_alive();
        }
        ApplyFrameOutcome::Applied => {
            shared.metrics.note_frame_accepted();
            shared.note_host_alive();
            shared.note_room_acked_intent_seq(&frame.acked_intent_seq);
            if let Ok(mut ov) = shared.volatile_visual_overrides.lock() {
                ov.apply_wire(&frame.visual_overrides);
            }
            if let Some((poses, holders)) = applied_snapshot {
                // Phase 3 will add wire `sim_tick`; until then net `tick` is the sim clock.
                crate::epoch_mirror::ingest_applied_world(
                    &shared.epoch,
                    &poses,
                    frame.tick,
                    frame.host_time_ms,
                );
                // x00ab / #558 / #565: reconcile held Grab on authority with wire Entity.holder
                // and local slot `acked_intent_seq`.
                if let Some(holders) = holders.as_ref() {
                    shared.reconcile_held_on_authority(
                        &poses,
                        holders,
                        Some(frame.tick),
                        &frame.acked_intent_seq,
                    );
                }
            }
        }
        _ => {}
    }
    outcome
}

/// Returns true when a non-empty snapshot was verified and applied (replace).
///
/// `interest_near`: when `Some`, Moore-exterior entities are pruned in the **same** world
/// lock as the replace (x00c6 Interest enter/exit). Pass `None` for Room-only / Manifest paths.
/// `interest_lod`: x00c7c mid-band keep set for remote user_roots across that prune.
pub(crate) fn fetch_snapshot(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    shared: &SharedState,
) -> bool {
    fetch_snapshot_interest(session, room_id, wire_cap, shared, None, None)
}

fn fetch_snapshot_interest(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    shared: &SharedState,
    interest_near: Option<&HashSet<[i32; 3]>>,
    interest_lod: Option<&HashSet<[i32; 3]>>,
) -> bool {
    let key = snapshot_key(room_id, wire_cap);
    let mut applied = false;
    let mut dropped_limits: u64 = 0;
    let mut dropped_aead: u64 = 0;
    // P1-1: optional sealed SnapshotQueryRequest so host can key the soft token bucket.
    let sealed_req = snapshot_query_request_payload(shared);
    // Cap get so cold-join Manifest→snapshot (and gap) cannot stall threads on Zenoh's 10s default.
    let get_builder = session.get(&key).timeout(SNAPSHOT_GET_TIMEOUT);
    let get_builder = match sealed_req.as_ref() {
        Some(payload) => get_builder.payload(payload.clone()),
        None => get_builder,
    };
    match get_builder.wait() {
        Ok(receiver) => {
            while let Ok(reply) = receiver.recv() {
                match reply.result() {
                    Ok(sample) => {
                        let bytes: ZBytes = sample.payload().clone();
                        let payload = match open_zenoh_payload(shared, AeadKind::Snapshot, &bytes) {
                            Ok((pt, _)) => pt,
                            Err(err) => {
                                dropped_aead += 1;
                                log::warn!("drop snapshot: AEAD: {err}");
                                continue;
                            }
                        };
                        if let Err(err) = check_payload_bytes(WireClass::Frame, payload.len()) {
                            dropped_limits += 1;
                            log::warn!("drop snapshot: {err}");
                            continue;
                        }
                        match RenderFrame::decode(payload.as_ref()) {
                            Ok(frame) => {
                                if let Err(err) = check_frame(&frame) {
                                    dropped_limits += 1;
                                    log::warn!("drop snapshot: {err}");
                                    continue;
                                }
                                let snap_scene_rev = frame.scene_rev;
                                let snap_scene = frame.scene_snapshot.clone();
                                if apply_frame(
                                    shared,
                                    frame,
                                    /* replace */ true,
                                    /* from_room */ true,
                                    interest_near,
                                    interest_lod,
                                ) == ApplyFrameOutcome::Applied
                                {
                                    log::info!("snapshot applied from {key}");
                                    applied = true;
                                    // S8 + S12 + S16: atomically apply sparse SceneStore + watermark
                                    // `(last_edit_scene_rev, last_op_chain_hash)` only if the snapshot
                                    // is not behind already-applied live `EditCommit`s.
                                    let room_snap = snap_scene
                                        .as_ref()
                                        .map(alchemy_shared_sim::RoomSnapshot::from_proto);
                                    if shared.apply_snapshot_scene_and_watermark(
                                        snap_scene_rev,
                                        room_snap.as_ref(),
                                    ) {
                                        shared.sync_render_defs_from_scene_store();
                                    }
                                    // One success is enough (storage + queryable may both reply).
                                    break;
                                }
                            }
                            Err(err) => log::warn!("snapshot decode failed: {err}"),
                        }
                    }
                    Err(err) => log::warn!("snapshot reply err: {err}"),
                }
            }
        }
        Err(err) => log::warn!("snapshot get failed: {err}"),
    }
    if dropped_limits > 0 || dropped_aead > 0 {
        log::info!("snapshot gate: dropped_limits={dropped_limits} dropped_aead={dropped_aead}");
    }
    if !applied {
        // Do not blame "timeout" alone — reply_err / AEAD / decode / apply drop share this path.
        // `SNAPSHOT_GET_TIMEOUT` is only the get budget (Zenoh default 10s is not used).
        log::warn!(
            "snapshot not applied yet (get_budget={}ms dropped_aead={dropped_aead} dropped_limits={dropped_limits}); will retry on next Manifest or frame gap",
            SNAPSHOT_GET_TIMEOUT.as_millis()
        );
    }
    applied
}

/// Cap snapshot get (Zenoh default query timeout is 10s; #306 cold-join / gap bound).
const SNAPSHOT_GET_TIMEOUT: Duration = Duration::from_millis(500);

/// Optional sealed `SnapshotQueryRequest` for host per-`session_pub` soft rate limit (P1-1).
///
/// Seal failure (missing room key) omits the payload — host treats that as anonymous.
/// Bound clients with a live room key should always succeed here.
fn snapshot_query_request_payload(shared: &SharedState) -> Option<Vec<u8>> {
    let session_pub = shared
        .intent_session
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.session_pub().to_vec()))?;
    if session_pub.len() != 32 {
        return None;
    }
    let req = SnapshotQueryRequest { session_pub };
    match seal_zenoh_payload(shared, AeadKind::Snapshot, &req.encode_to_vec()) {
        Ok(sealed) => Some(sealed),
        Err(err) => {
            log::debug!("snapshot query request seal skipped (anonymous fallback): {err}");
            None
        }
    }
}

/// Interest-enter: prefer incremental `…/edit_log` catchup when the edit watermark is behind
/// the last observed Frame tip (P1-1).
///
/// Pose AOI convergence still needs Room `…/snapshot` afterward — catchup alone does not
/// clear `enter_snapshot_pending`. Returns whether catchup advanced the watermark.
fn try_interest_enter_edit_catchup(
    session: &zenoh::Session,
    shared: &SharedState,
    room_id: &str,
    wire_cap: &str,
) -> bool {
    let from_rev = shared
        .last_edit_scene_rev
        .lock()
        .ok()
        .and_then(|g| *g)
        .filter(|&r| r > 0);
    let Some(from_rev) = from_rev else {
        return false;
    };
    let host_tip = shared
        .last_observed_host_scene_rev
        .load(Ordering::Relaxed);
    // No observed tip, or already caught up — skip the queryable RTT.
    if host_tip == 0 || from_rev >= host_tip {
        return false;
    }
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone());
    let Some(host_pub) = host_pub else {
        return false;
    };
    fetch_edit_catchup(
        session,
        room_id,
        wire_cap,
        shared,
        &host_pub,
        from_rev,
        host_tip,
    )
}

/// Minimum spacing between gap-triggered snapshot gets (x0024). Applied **before**
/// `fetch_snapshot` so success and failure share the same 500ms wait (load shed;
/// see `protocol/peer-delivery.md`). Manifest path can still retry independently.
const SNAPSHOT_GAP_RESYNC_COOLDOWN: Duration = Duration::from_millis(500);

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
fn apply_lod_delta_entities(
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
fn apply_lod_drain_frames(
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
enum EnterSnapAction {
    Idle,
    WaitCooldown,
    FetchNow,
}

fn enter_snapshot_action(pending: bool, now: Instant, cooldown_until: Instant) -> EnterSnapAction {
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
fn drain_lod_samples(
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
    crate::epoch_mirror::ingest_applied_world_poses(&shared.epoch, &poses_for_epoch, epoch_tick);
}

struct FrameGateCounters {
    dropped_limits: u64,
    dropped_aead: u64,
    applied: u64,
    dropped_tick: u64,
    need_resync: u64,
    dropped_backpressure: u64,
    dropped_lod_backpressure: u64,
}

/// Options for [`handle_frame_sample`] gap→snapshot / Interest prune (keeps arity low).
struct FrameSampleOpts<'a> {
    from_room: bool,
    gap_resync: bool,
    /// When `Some` and gap→snapshot fires, prune Moore-exterior under the same lock.
    interest_near: Option<&'a HashSet<[i32; 3]>>,
    /// x00c7c: mid-band keep set paired with `interest_near` on snapshot prune.
    interest_lod: Option<&'a HashSet<[i32; 3]>>,
    /// Cleared when an interest-scoped Room snapshot applies (enter need already satisfied).
    enter_snapshot_pending: Option<&'a mut bool>,
}

/// Handle one sealed frame sample (AEAD / decode / apply / optional Room gap→snapshot).
fn handle_frame_sample(
    shared: &SharedState,
    session: &zenoh::Session,
    bytes: &ZBytes,
    opts: FrameSampleOpts<'_>,
    resync_cooldown_until: &mut Instant,
    gates: &mut FrameGateCounters,
) {
    let FrameSampleOpts {
        from_room,
        gap_resync,
        interest_near,
        interest_lod,
        enter_snapshot_pending,
    } = opts;
    let payload = match open_zenoh_payload(shared, AeadKind::Frame, bytes) {
        Ok((pt, _)) => pt,
        Err(err) => {
            gates.dropped_aead += 1;
            log::warn!("drop RenderFrame: AEAD: {err}");
            return;
        }
    };
    if let Err(err) = check_payload_bytes(WireClass::Frame, payload.len()) {
        gates.dropped_limits += 1;
        log::warn!("drop RenderFrame: {err}");
        return;
    }
    match RenderFrame::decode(payload.as_ref()) {
        Ok(frame) => {
            if let Err(err) = check_frame(&frame) {
                gates.dropped_limits += 1;
                log::warn!("drop RenderFrame: {err}");
                return;
            }
            match apply_frame(
                shared, frame, /* replace */ false, from_room, /* interest_near */ None,
                /* interest_lod */ None,
            ) {
                ApplyFrameOutcome::Applied => {
                    gates.applied += 1;
                }
                ApplyFrameOutcome::Dropped => {
                    gates.dropped_tick += 1;
                }
                ApplyFrameOutcome::NeedResync => {
                    gates.need_resync += 1;
                    // x0024 / x00c4: active frame path (Room XOR cell) may fetch Room `…/snapshot`.
                    // Cooldown sheds bursty NeedResync (gap storms / snapshot get storms).
                    // x00c6c: this path must not pause Intent publish or owned prediction —
                    // those live on other threads / input surfaces; we only refresh wire.
                    let now = Instant::now();
                    if now < *resync_cooldown_until {
                        return;
                    }
                    *resync_cooldown_until = now + SNAPSHOT_GAP_RESYNC_COOLDOWN;
                    // Production callers always pass `gap_resync=true` (Room default + cell
                    // mainline). `false` is kept as an apply-only API for tests / future paths.
                    if !gap_resync {
                        log::warn!(
                            "frame NeedResync (tick gap) with gap_resync=false; skip snapshot get"
                        );
                        return;
                    }
                    if let Some(cap) = shared.wire_cap() {
                        let applied = fetch_snapshot_interest(
                            session,
                            shared.get_room_id().as_ref(),
                            &cap,
                            shared,
                            interest_near,
                            interest_lod,
                        );
                        // Gap snapshot with Interest prune already converges enter need.
                        clear_enter_pending_after_interest_snapshot(
                            applied,
                            enter_snapshot_pending,
                        );
                    }
                }
            }
        }
        Err(err) => log::warn!("RenderFrame decode failed: {err}"),
    }
}

/// Clear Interest-enter pending after a successful interest-scoped Room snapshot (gap or enter).
fn clear_enter_pending_after_interest_snapshot(
    applied: bool,
    enter_snapshot_pending: Option<&mut bool>,
) {
    if applied {
        if let Some(pending) = enter_snapshot_pending {
            *pending = false;
        }
    }
}

fn maybe_log_frame_gate(
    thread_name: &str,
    last_gate_log: &mut Instant,
    gates: &mut FrameGateCounters,
) {
    if last_gate_log.elapsed() < GATE_LOG_INTERVAL {
        return;
    }
    let noisy = gates.dropped_limits > 0
        || gates.dropped_aead > 0
        || gates.need_resync > 0
        || gates.dropped_backpressure > 0
        || gates.dropped_lod_backpressure > 0;
    if noisy {
        log::info!(
            "frame gate ({thread_name}): applied={} dropped_tick={} need_resync={} dropped_limits={} dropped_aead={} dropped_backpressure={} dropped_lod_backpressure={} (last ~5s)",
            gates.applied,
            gates.dropped_tick,
            gates.need_resync,
            gates.dropped_limits,
            gates.dropped_aead,
            gates.dropped_backpressure,
            gates.dropped_lod_backpressure
        );
    } else if gates.applied > 0 || gates.dropped_tick > 0 {
        log::debug!(
            "frame gate ({thread_name}): applied={} dropped_tick={} (last ~5s)",
            gates.applied,
            gates.dropped_tick
        );
    }
    gates.dropped_limits = 0;
    gates.dropped_aead = 0;
    gates.applied = 0;
    gates.dropped_tick = 0;
    gates.need_resync = 0;
    gates.dropped_backpressure = 0;
    gates.dropped_lod_backpressure = 0;
    *last_gate_log = Instant::now();
}

/// Room `…/frame` — tick authority; gap → Room `…/snapshot`.
pub(crate) fn spawn_frame_subscriber(
    session: zenoh::Session,
    key: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber frame failed: {e}"))?;

    const THREAD_NAME: &str = "zenoh-frame";
    thread::Builder::new()
        .name(THREAD_NAME.into())
        .spawn(move || {
            log::info!(
                "subscribed to {key} (signed delta upserts/removes; kind=Room; gap_resync=true)"
            );
            let mut resync_cooldown_until = Instant::now();
            let mut gates = FrameGateCounters {
                dropped_limits: 0,
                dropped_aead: 0,
                applied: 0,
                dropped_tick: 0,
                need_resync: 0,
                dropped_backpressure: 0,
                dropped_lod_backpressure: 0,
            };
            let mut last_gate_log = Instant::now();
            while let Ok(sample) = subscriber.recv() {
                let bytes: ZBytes = sample.payload().clone();
                handle_frame_sample(
                    &shared,
                    &session,
                    &bytes,
                    FrameSampleOpts {
                        from_room: true,
                        gap_resync: true,
                        interest_near: None,
                        interest_lod: None,
                        enter_snapshot_pending: None,
                    },
                    &mut resync_cooldown_until,
                    &mut gates,
                );
                maybe_log_frame_gate(THREAD_NAME, &mut last_gate_log, &mut gates);
            }
        })
        .context("spawn frame thread")?;
    Ok(())
}

/// Default cell mainline (x00c6) + mid-band lod (x00c7c).
pub(crate) fn spawn_cell_interest_subscriber(
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let center = CellId([0, 0, 0]);
    let lod_center0 = lod_center_from_fine(center);
    // Bounded fan-in from ≤27 cell callbacks (no flume dependency; std mpsc).
    let (tx, rx) = mpsc::sync_channel::<ZBytes>(512);
    let (lod_tx, lod_rx) = mpsc::sync_channel::<ZBytes>(128);
    let dropped_backpressure = Arc::new(AtomicU64::new(0));
    let lod_dropped_backpressure = Arc::new(AtomicU64::new(0));
    let mut subs: HashMap<[i32; 3], zenoh::pubsub::Subscriber<()>> = HashMap::new();
    let mut lod_subs: HashMap<[i32; 3], zenoh::pubsub::Subscriber<()>> = HashMap::new();
    sync_moore_cell_subscribers(
        &session,
        &room_id,
        &wire_cap,
        center,
        &tx,
        &dropped_backpressure,
        &mut subs,
    )
    .context("declare initial Moore cell subscribers")?;
    sync_moore_lod_subscribers(
        &session,
        &room_id,
        &wire_cap,
        lod_center0,
        &lod_tx,
        &lod_dropped_backpressure,
        &mut lod_subs,
    )
    .context("declare initial Moore lod subscribers")?;

    const THREAD_NAME: &str = "zenoh-frame-cell";
    thread::Builder::new()
        .name(THREAD_NAME.into())
        .spawn(move || {
            // Keep senders alive so callback clones do not disconnect the channels.
            let _tx_keep = tx;
            let _lod_tx_keep = lod_tx;
            log::info!(
                "subscribed Moore per-key ≤{MOORE_NEIGHBORHOOD_LEN} cells around {:?} + \
                 lod Moore ≤{MOORE_NEIGHBORHOOD_LEN} around {:?} \
                 (kind=CellInterest+Lod; gap_resync=true; enter→Room snapshot deferred-not-dropped; \
                  exit prune; try_send fan-in; x00c6/x00c7)",
                center.0,
                lod_center0
            );
            let mut center = center;
            let mut lod_center = lod_center0;
            let mut near_cells = moore_cell_set(center);
            let mut lod_cells = moore_lod_set(lod_center);
            let mut subs = subs;
            let mut lod_subs = lod_subs;
            let mut resync_cooldown_until = Instant::now();
            let mut enter_snapshot_pending = false;
            let mut gates = FrameGateCounters {
                dropped_limits: 0,
                dropped_aead: 0,
                applied: 0,
                dropped_tick: 0,
                need_resync: 0,
                dropped_backpressure: 0,
                dropped_lod_backpressure: 0,
            };
            let mut last_gate_log = Instant::now();
            // Deadline so busy cell traffic cannot starve interest follow (x00c1 / x00c6).
            let mut next_eval_at = Instant::now() + CELL_INTEREST_POLL;
            let mut primed_pose = false;
            let mut last_aoi_prune_at: Option<Instant> = None;

            // Drain backlog without blocking (critical after sync snapshot get).
            // `_tx_keep` keeps the mpsc alive after Zenoh callbacks drop on `session.close()`,
            // so Timeout alone never ends the loop — exit explicitly on closed (#525).
            loop {
                if session.is_closed() {
                    log::warn!(
                        "cell interest: session closed; stopping (wait for bus rebind)"
                    );
                    break;
                }
                let wait = next_eval_at.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(bytes) => {
                        handle_frame_sample(
                            &shared,
                            &session,
                            &bytes,
                            FrameSampleOpts {
                                from_room: false,
                                gap_resync: true,
                                interest_near: Some(&near_cells),
                                interest_lod: Some(&lod_cells),
                                enter_snapshot_pending: Some(&mut enter_snapshot_pending),
                            },
                            &mut resync_cooldown_until,
                            &mut gates,
                        );
                        while let Ok(more) = rx.try_recv() {
                            handle_frame_sample(
                                &shared,
                                &session,
                                &more,
                                FrameSampleOpts {
                                    from_room: false,
                                    gap_resync: true,
                                    interest_near: Some(&near_cells),
                                    interest_lod: Some(&lod_cells),
                                    enter_snapshot_pending: Some(&mut enter_snapshot_pending),
                                },
                                &mut resync_cooldown_until,
                                &mut gates,
                            );
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                drain_lod_samples(&shared, &lod_rx, &near_cells, &mut gates);
                gates.dropped_backpressure += dropped_backpressure.swap(0, Ordering::Relaxed);
                gates.dropped_lod_backpressure +=
                    lod_dropped_backpressure.swap(0, Ordering::Relaxed);
                maybe_log_frame_gate(THREAD_NAME, &mut last_gate_log, &mut gates);

                // x0107: AOI-invariant far-ghost sweep (independent of center motion).
                let now_prune = Instant::now();
                if primed_pose && aoi_periodic_prune_due(last_aoi_prune_at, now_prune) {
                    prune_shared_outside_moore(&shared, &near_cells, Some(&lod_cells));
                    last_aoi_prune_at = Some(now_prune);
                }

                // Pending enter may become due while idle / under frame traffic.
                match enter_snapshot_action(
                    enter_snapshot_pending,
                    Instant::now(),
                    resync_cooldown_until,
                ) {
                    EnterSnapAction::Idle | EnterSnapAction::WaitCooldown => {}
                    EnterSnapAction::FetchNow => {
                        if session.is_closed() {
                            log::warn!(
                                "cell interest: session closed before enter snapshot; stopping"
                            );
                            break;
                        }
                        resync_cooldown_until = Instant::now() + SNAPSHOT_GAP_RESYNC_COOLDOWN;
                        let applied = if let Some(cap) = shared.wire_cap() {
                            let room_id = shared.get_room_id();
                            // P1-1: prefer incremental edit_log catchup; full snapshot remains
                            // the pose-AOI authority for newly entered Moore cells.
                            if try_interest_enter_edit_catchup(
                                &session,
                                &shared,
                                room_id.as_ref(),
                                &cap,
                            ) {
                                log::info!(
                                    "cell interest enter: edit_log catchup ok; fetching Room snapshot for pose AOI"
                                );
                            }
                            fetch_snapshot_interest(
                                &session,
                                room_id.as_ref(),
                                &cap,
                                &shared,
                                Some(&near_cells),
                                Some(&lod_cells),
                            )
                        } else {
                            false
                        };
                        enter_snapshot_pending = !applied;
                        while let Ok(more) = rx.try_recv() {
                            handle_frame_sample(
                                &shared,
                                &session,
                                &more,
                                FrameSampleOpts {
                                    from_room: false,
                                    gap_resync: true,
                                    interest_near: Some(&near_cells),
                                    interest_lod: Some(&lod_cells),
                                    enter_snapshot_pending: Some(&mut enter_snapshot_pending),
                                },
                                &mut resync_cooldown_until,
                                &mut gates,
                            );
                        }
                        drain_lod_samples(&shared, &lod_rx, &near_cells, &mut gates);
                    }
                }

                if Instant::now() < next_eval_at {
                    continue;
                }
                next_eval_at = Instant::now() + CELL_INTEREST_POLL;
                let Some(xyz) = wire_user_root_xyz(&shared) else {
                    continue;
                };

                // First wire pose: snap center (join snapshot may include far ghosts).
                if !primed_pose {
                    let first = CellId::from_world_f64(xyz[0], xyz[1], xyz[2]);
                    if first != center {
                        match sync_moore_cell_subscribers(
                            &session,
                            &room_id,
                            &wire_cap,
                            first,
                            &_tx_keep,
                            &dropped_backpressure,
                            &mut subs,
                        ) {
                            Ok(()) => {
                                log::info!(
                                    "cell interest prime center={:?} -> {:?} (subs={})",
                                    center.0,
                                    first.0,
                                    subs.len()
                                );
                                center = first;
                                near_cells = moore_cell_set(center);
                            }
                            Err(err) => {
                                log::warn!(
                                    "cell interest prime declare failed (will retry): {err}"
                                );
                                // Do not set primed_pose — retry next poll.
                                continue;
                            }
                        }
                    } else {
                        near_cells = moore_cell_set(center);
                    }
                    let first_lod = lod_center_from_fine(center);
                    match sync_moore_lod_subscribers(
                        &session,
                        &room_id,
                        &wire_cap,
                        first_lod,
                        &_lod_tx_keep,
                        &lod_dropped_backpressure,
                        &mut lod_subs,
                    ) {
                        Ok(()) => {
                            lod_center = first_lod;
                            lod_cells = moore_lod_set(lod_center);
                        }
                        Err(err) => {
                            log::warn!("lod interest prime declare failed (will retry): {err}");
                            continue;
                        }
                    }
                    primed_pose = true;
                    // Enter-style converge once Presence has a pose (deferred if cooldown).
                    enter_snapshot_pending = true;
                    // Exit prune immediately so join far-ghosts do not linger until snapshot.
                    prune_shared_outside_moore(&shared, &near_cells, Some(&lod_cells));
                    last_aoi_prune_at = Some(Instant::now());
                    continue;
                }

                let next = maybe_advance_interest_center(center, xyz);
                let mut cell_moved = false;
                let mut entered = 0usize;
                if next != center {
                    let new_set = moore_cell_set(next);
                    entered = new_set.difference(&near_cells).count();
                    match sync_moore_cell_subscribers(
                        &session,
                        &room_id,
                        &wire_cap,
                        next,
                        &_tx_keep,
                        &dropped_backpressure,
                        &mut subs,
                    ) {
                        Ok(()) => {
                            log::info!(
                                "cell interest resub center={:?} -> {:?} entered={entered} subs={}",
                                center.0,
                                next.0,
                                subs.len()
                            );
                            center = next;
                            near_cells = new_set;
                            cell_moved = true;
                        }
                        Err(err) => {
                            log::warn!(
                                "cell interest resub declare failed (keeping {:?}): {err}",
                                center.0
                            );
                            continue;
                        }
                    }
                }

                // Lod may lag after a prior declare failure; retry even when fine center is stable.
                let want_lod = lod_center_from_fine(center);
                if want_lod != lod_center {
                    match sync_moore_lod_subscribers(
                        &session,
                        &room_id,
                        &wire_cap,
                        want_lod,
                        &_lod_tx_keep,
                        &lod_dropped_backpressure,
                        &mut lod_subs,
                    ) {
                        Ok(()) => {
                            log::info!(
                                "lod interest resub center={:?} -> {:?} subs={}",
                                lod_center,
                                want_lod,
                                lod_subs.len()
                            );
                            lod_center = want_lod;
                            lod_cells = moore_lod_set(lod_center);
                            prune_shared_lod_outside(&shared, &lod_cells, &near_cells);
                        }
                        Err(err) => {
                            log::warn!(
                                "lod interest resub declare failed (keeping {:?}; will retry): {err}",
                                lod_center
                            );
                        }
                    }
                } else if !cell_moved {
                    continue;
                }

                // Interest enter (x00c6b): always schedule; top-of-loop flushes when due.
                if cell_moved && entered > 0 {
                    enter_snapshot_pending = true;
                }
                // Exit prune for cells we no longer subscribe (do not wait for snapshot).
                if cell_moved {
                    prune_shared_outside_moore(&shared, &near_cells, Some(&lod_cells));
                }
            }
        })
        .context("spawn cell interest thread")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::Entity;
    use scene::WorldView;

    fn sample_entity(id: u32, x: f64) -> Entity {
        alchemy_protocol::entity_at(id, x, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0)
    }

    #[test]
    fn gap_delta_does_not_mutate_entities_and_signals_resync() {
        let mut world = WorldView {
            last_frame_tick: Some(10),
            last_frame_from_room: true,
            cell_tick_upsert_guard: Default::default(),
            entities: [(
                1,
                EntityPose {
                    x: 1.0,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let before = world.entities.clone();

        let outcome =
            apply_delta_entities(&mut world, 12, &[sample_entity(1, 9.0)], &[], false, true);

        assert_eq!(outcome, ApplyFrameOutcome::NeedResync);
        assert_eq!(world.last_frame_tick, Some(10));
        assert_eq!(world.entities, before);
    }

    #[test]
    fn consecutive_delta_applies_and_advances_tick() {
        let mut world = WorldView {
            last_frame_tick: Some(10),
            last_frame_from_room: true,
            cell_tick_upsert_guard: Default::default(),
            entities: Default::default(),
            ..Default::default()
        };

        let outcome =
            apply_delta_entities(&mut world, 11, &[sample_entity(7, 3.0)], &[], false, true);

        assert_eq!(outcome, ApplyFrameOutcome::Applied);
        assert_eq!(world.last_frame_tick, Some(11));
        assert!(world.last_frame_from_room);
        assert!((world.entities.get(&7).unwrap().x - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn delta_applies_quat_and_scale() {
        let mut world = WorldView {
            last_frame_tick: Some(1),
            last_frame_from_room: true,
            cell_tick_upsert_guard: Default::default(),
            entities: Default::default(),
            ..Default::default()
        };
        let e = alchemy_protocol::entity_trs(
            10,
            0.0,
            0.25,
            0.0,
            [0.0, 0.0, 0.70710677, 0.70710677],
            [2.0, 1.0, 0.5],
            1.0,
            1.0,
            1.0,
            1.0,
        );

        let outcome = apply_delta_entities(&mut world, 2, &[e], &[], false, true);

        assert_eq!(outcome, ApplyFrameOutcome::Applied);
        let p = world.entities.get(&10).unwrap();
        assert!((p.qw - 0.70710677).abs() < 1e-5);
        assert!((p.sx - 2.0).abs() < f32::EPSILON);
        assert!((p.sz - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn snapshot_replace_skips_tick_gate() {
        let mut world = WorldView {
            last_frame_tick: Some(100),
            last_frame_from_room: true,
            cell_tick_upsert_guard: Default::default(),
            entities: [(1, EntityPose::default())].into(),
            ..Default::default()
        };

        let outcome =
            apply_delta_entities(&mut world, 5, &[sample_entity(2, 1.5)], &[], true, true);

        assert_eq!(outcome, ApplyFrameOutcome::Applied);
        assert_eq!(world.last_frame_tick, Some(5));
        assert!(world.last_frame_from_room);
        assert!(!world.entities.contains_key(&1));
        assert!(world.entities.contains_key(&2));
    }

    /// Host must stamp snapshot with *last published* tick. If it wrongly used the next
    /// unpublished `net_tick`, the following delta would share that tick and DropStale —
    /// entity updates stall forever (x0024 regression).
    #[test]
    fn after_snapshot_next_published_tick_applies_same_tick_is_stale() {
        let mut world = WorldView::default();
        let snap = apply_delta_entities(&mut world, 5, &[sample_entity(1, 1.0)], &[], true, true);
        assert_eq!(snap, ApplyFrameOutcome::Applied);
        assert_eq!(world.last_frame_tick, Some(5));
        assert!(world.last_frame_from_room);

        // Wrong host: snapshot.tick == next delta.tick → DropStale, pose stuck.
        let same = apply_delta_entities(&mut world, 5, &[sample_entity(1, 9.0)], &[], false, true);
        assert_eq!(same, ApplyFrameOutcome::Dropped);
        assert!((world.entities.get(&1).unwrap().x - 1.0).abs() < f32::EPSILON);

        // Correct host: next publish is last_published+1.
        let next = apply_delta_entities(&mut world, 6, &[sample_entity(1, 9.0)], &[], false, true);
        assert_eq!(next, ApplyFrameOutcome::Applied);
        assert_eq!(world.last_frame_tick, Some(6));
        assert!((world.entities.get(&1).unwrap().x - 9.0).abs() < f32::EPSILON);
    }

    /// x00c2: cell-scoped removes clear entities (host exit/despawn on old cell topic).
    #[test]
    fn cell_removes_clear_entities() {
        let mut world = WorldView::default();
        assert_eq!(
            apply_delta_entities(
                &mut world,
                1,
                &[sample_entity(1, 1.0)],
                &[],
                false,
                /* from_room */ false,
            ),
            ApplyFrameOutcome::Applied
        );
        assert!(world.entities.contains_key(&1));
        assert_eq!(
            apply_delta_entities(&mut world, 2, &[], &[1], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entities.contains_key(&1));
        assert!(!world.last_frame_from_room);
    }

    /// x00c3: same-tick new-cell upsert then old-cell remove → merge; entity stays (Room 無し).
    #[test]
    fn cell_exit_same_tick_upsert_then_remove_merges() {
        let mut world = WorldView::default();
        assert_eq!(
            apply_delta_entities(&mut world, 4, &[sample_entity(1, 1.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );

        assert_eq!(
            apply_delta_entities(&mut world, 5, &[sample_entity(1, 32.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);
        assert!(world.cell_tick_upsert_guard.contains(&1));

        // Old cell remove same tick merges; guarded upsert wins.
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[], &[1], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.last_frame_from_room);
        assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);
    }

    /// x00c3: reverse arrival — old-cell remove then new-cell upsert merges (Room 無し).
    #[test]
    fn cell_exit_same_tick_remove_then_upsert_merges() {
        let mut world = WorldView::default();
        assert_eq!(
            apply_delta_entities(&mut world, 4, &[sample_entity(1, 1.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );

        assert_eq!(
            apply_delta_entities(&mut world, 5, &[], &[1], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entities.contains_key(&1));

        assert_eq!(
            apply_delta_entities(&mut world, 5, &[sample_entity(1, 32.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.last_frame_from_room);
        assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);
        assert!(world.cell_tick_upsert_guard.contains(&1));
    }

    /// x00c3: within a single cell frame, upserts∩removes stays remove-wins (host 契約).
    #[test]
    fn cell_same_frame_upsert_remove_intersection_remove_wins() {
        let mut world = WorldView::default();
        assert_eq!(
            apply_delta_entities(&mut world, 1, &[sample_entity(1, 8.0)], &[1], false, false,),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entities.contains_key(&1));
        assert!(!world.cell_tick_upsert_guard.contains(&1));
    }

    /// x00c3: mid-merge intersection still remove-wins even if id was already guarded.
    #[test]
    fn cell_merge_same_frame_intersection_remove_wins_over_guard() {
        let mut world = WorldView::default();
        assert_eq!(
            apply_delta_entities(&mut world, 1, &[sample_entity(1, 1.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(world.cell_tick_upsert_guard.contains(&1));

        // Same tick, another cell frame with upsert∩remove for the guarded id.
        assert_eq!(
            apply_delta_entities(&mut world, 1, &[sample_entity(1, 9.0)], &[1], false, false,),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entities.contains_key(&1));
        assert!(!world.cell_tick_upsert_guard.contains(&1));
    }

    /// x00c3/x00c5: Room same-tick override API (Room opt-out / gate regression; not cell-mainline runtime).
    #[test]
    fn room_overrides_same_tick_after_multi_cell_merge() {
        let mut world = WorldView::default();
        assert_eq!(
            apply_delta_entities(&mut world, 4, &[sample_entity(1, 1.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[sample_entity(1, 32.0)], &[], false, false),
            ApplyFrameOutcome::Applied
        );
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[], &[1], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.last_frame_from_room);
        assert!(world.cell_tick_upsert_guard.contains(&1));
        assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);

        assert_eq!(
            apply_delta_entities(
                &mut world,
                5,
                &[sample_entity(1, 40.0), sample_entity(2, 2.0)],
                &[],
                false,
                /* from_room */ true,
            ),
            ApplyFrameOutcome::Applied
        );
        assert!(world.last_frame_from_room);
        assert!(world.cell_tick_upsert_guard.is_empty());
        assert!((world.entities.get(&1).unwrap().x - 40.0).abs() < f32::EPSILON);
        assert!(world.entities.contains_key(&2));

        // Late cell after Room stays DropStale.
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[], &[2], false, false),
            ApplyFrameOutcome::Dropped
        );
        assert!(world.entities.contains_key(&2));
    }

    /// x00c0/x00c5: cell partial then same-tick Room full overrides (gate regression; Room opt-out path).
    #[test]
    fn room_overrides_same_tick_after_partial_cell() {
        let mut world = WorldView::default();
        let cell = apply_delta_entities(
            &mut world,
            3,
            &[sample_entity(1, 1.0)],
            &[],
            false,
            /* from_room */ false,
        );
        assert_eq!(cell, ApplyFrameOutcome::Applied);
        assert!(!world.last_frame_from_room);
        assert!((world.entities.get(&1).unwrap().x - 1.0).abs() < f32::EPSILON);

        let room = apply_delta_entities(
            &mut world,
            3,
            &[sample_entity(1, 9.0), sample_entity(2, 4.0)],
            &[99],
            false,
            /* from_room */ true,
        );
        assert_eq!(room, ApplyFrameOutcome::Applied);
        assert!(world.last_frame_from_room);
        assert!((world.entities.get(&1).unwrap().x - 9.0).abs() < f32::EPSILON);
        assert!(world.entities.contains_key(&2));

        // Second Room same tick stays DropStale (x0024).
        let dup = apply_delta_entities(&mut world, 3, &[sample_entity(1, 0.0)], &[], false, true);
        assert_eq!(dup, ApplyFrameOutcome::Dropped);

        // Peer cell same tick after Room stays DropStale.
        let late_cell =
            apply_delta_entities(&mut world, 3, &[sample_entity(1, 0.0)], &[], false, false);
        assert_eq!(late_cell, ApplyFrameOutcome::Dropped);
    }

    // Identity / presence pin / gen-rev unit tables live in alchemy-client-trust (x0070).

    /// x00c6: Moore per-key declares (≤27) must succeed on a local peer.
    #[test]
    fn moore_per_key_declare_subscriber_ok() {
        use alchemy_protocol::LOCAL_WIRE_CAP;
        use zenoh::Config;
        use zenoh::Wait;

        let mut config = Config::default();
        config.insert_json5("mode", r#""peer""#).expect("mode");
        config
            .insert_json5("listen/endpoints", r#"["tcp/127.0.0.1:0"]"#)
            .expect("listen");
        config
            .insert_json5("scouting/multicast/enabled", "false")
            .expect("scouting");
        let session = zenoh::open(config).wait().expect("zenoh open");
        let (tx, _rx) = mpsc::sync_channel::<ZBytes>(8);
        let dropped = Arc::new(AtomicU64::new(0));
        let mut subs = HashMap::new();
        sync_moore_cell_subscribers(
            &session,
            "local",
            LOCAL_WIRE_CAP,
            CellId([0, 0, 0]),
            &tx,
            &dropped,
            &mut subs,
        )
        .expect("declare Moore per-key");
        assert_eq!(subs.len(), MOORE_NEIGHBORHOOD_LEN);
        // Diff resub to a neighbor center must stay ≤27.
        sync_moore_cell_subscribers(
            &session,
            "local",
            LOCAL_WIRE_CAP,
            CellId([1, 0, 0]),
            &tx,
            &dropped,
            &mut subs,
        )
        .expect("resub Moore per-key");
        assert_eq!(subs.len(), MOORE_NEIGHBORHOOD_LEN);
    }

    /// x00c1: stay inside hysteresis; cross only past 32+2 from current center origin.
    #[test]
    fn interest_center_hysteresis_holds_then_snaps() {
        let origin = CellId([0, 0, 0]);
        assert_eq!(
            maybe_advance_interest_center(origin, [31.9, 0.0, 0.0]),
            origin
        );
        assert_eq!(
            maybe_advance_interest_center(origin, [34.1, 0.0, 0.0]),
            CellId([1, 0, 0])
        );
        // Far teleport: once hysteresis trips, snap to true world cell (not crawl ±1).
        assert_eq!(
            maybe_advance_interest_center(origin, [200.0, 0.0, 0.0]),
            CellId::from_world_f64(200.0, 0.0, 0.0)
        );
        // From cell 1 (origin x=64): world 34.1 → local≈-29.9 stays; world 29.9 → local≈-34.1 snaps.
        let c1 = CellId([1, 0, 0]);
        assert_eq!(maybe_advance_interest_center(c1, [34.1, 0.0, 0.0]), c1);
        assert_eq!(
            maybe_advance_interest_center(c1, [29.9, 0.0, 0.0]),
            CellId([0, 0, 0])
        );
    }

    /// x00c6: Moore key set changes when interest center moves.
    #[test]
    fn moore_set_changes_with_center() {
        let a = moore_cell_set(CellId([0, 0, 0]));
        let b = moore_cell_set(CellId([1, 0, 0]));
        assert_eq!(a.len(), MOORE_NEIGHBORHOOD_LEN);
        assert_eq!(b.len(), MOORE_NEIGHBORHOOD_LEN);
        assert!(a.contains(&[0, 0, 0]));
        assert!(b.contains(&[1, 0, 0]));
        assert_ne!(a, b);
        assert!(b.difference(&a).count() > 0);
    }

    /// x00c6b: exit prune drops far poses; keeps local user_root even if outside.
    #[test]
    fn prune_outside_moore_keeps_near_and_local_root() {
        let mut world = WorldView {
            last_frame_tick: Some(1),
            last_frame_from_room: true,
            cell_tick_upsert_guard: Default::default(),
            entities: [
                (
                    1,
                    EntityPose {
                        x: 1.0,
                        ..Default::default()
                    },
                ),
                (
                    2,
                    EntityPose {
                        x: 500.0,
                        ..Default::default()
                    },
                ),
                (
                    99,
                    EntityPose {
                        x: 999.0,
                        ..Default::default()
                    },
                ),
            ]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        prune_entities_outside_moore(&mut world, &near, None, 99);
        assert!(world.entities.contains_key(&1));
        assert!(!world.entities.contains_key(&2));
        assert!(world.entities.contains_key(&99));
    }

    /// x0107: periodic prune due gate + AOI-invariant exterior removal.
    #[test]
    fn aoi_periodic_prune_clears_far_ghost_when_due() {
        let t0 = Instant::now();
        assert!(aoi_periodic_prune_due(None, t0));
        assert!(!aoi_periodic_prune_due(Some(t0), t0));
        assert!(!aoi_periodic_prune_due(
            Some(t0),
            t0 + AOI_PERIODIC_PRUNE_INTERVAL - Duration::from_millis(1)
        ));
        assert!(aoi_periodic_prune_due(
            Some(t0),
            t0 + AOI_PERIODIC_PRUNE_INTERVAL
        ));

        let mut world = WorldView {
            last_frame_tick: Some(1),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [
                (
                    1,
                    EntityPose {
                        x: 1.0,
                        ..Default::default()
                    },
                ),
                (
                    2,
                    EntityPose {
                        x: 500.0,
                        ..Default::default()
                    },
                ),
            ]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        // Same prune used by the Interest-thread periodic sweep (AOI unchanged).
        prune_entities_outside_moore(&mut world, &near, None, LOCAL_USER_ROOT_UNSET);
        assert!(world.entities.contains_key(&1));
        assert!(!world.entities.contains_key(&2));
    }

    /// x00c7c: near prune keeps mid-band remote user_root still inside lod Moore.
    #[test]
    fn prune_outside_moore_keeps_lod_user_root() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        // Fine cell ~3 → LodCell 1; still inside lod Moore of center 0.
        let mid_x = 192.0_f32;
        let mut world = WorldView {
            last_frame_tick: Some(1),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [
                (
                    mid_id,
                    EntityPose {
                        x: mid_x,
                        ..Default::default()
                    },
                ),
                (
                    7,
                    EntityPose {
                        x: mid_x,
                        ..Default::default()
                    },
                ),
            ]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        let lod = moore_lod_set([0, 0, 0]);
        assert!(!near.contains(&CellId::from_world_f64(f64::from(mid_x), 0.0, 0.0).0));
        prune_entities_outside_moore(&mut world, &near, Some(&lod), LOCAL_USER_ROOT_UNSET);
        assert!(world.entities.contains_key(&mid_id));
        assert!(!world.entities.contains_key(&7));
    }

    /// x00c7c: lod apply skips entities whose fine cell is in near Interest.
    #[test]
    fn apply_lod_skips_near_and_non_user_root() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mut world = WorldView {
            last_frame_tick: Some(5),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: Default::default(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        let near_root = alchemy_protocol::entity_trs(
            USER_ROOT_ENTITY_FIRST,
            0.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            0.0,
            0.0,
            1.0,
        );
        let mid_root = alchemy_protocol::entity_trs(
            USER_ROOT_ENTITY_FIRST + 1,
            192.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        let world_ent = alchemy_protocol::entity_trs(
            42,
            192.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let mut guard = HashSet::new();
        let n = apply_lod_delta_entities(
            &mut world,
            &[near_root, mid_root, world_ent],
            &[],
            &near,
            LOCAL_USER_ROOT_UNSET,
            false,
            &mut guard,
        );
        assert_eq!(n, 1);
        assert!(!world.entities.contains_key(&USER_ROOT_ENTITY_FIRST));
        assert!(world.entities.contains_key(&(USER_ROOT_ENTITY_FIRST + 1)));
        assert!(!world.entities.contains_key(&42));
        assert_eq!(world.last_frame_tick, Some(5));
    }

    /// x00c7c: identical roster re-send is not applied (no redundant epoch ingest).
    #[test]
    fn apply_lod_skips_unchanged_roster_pose() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut world = WorldView {
            last_frame_tick: Some(3),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [(
                mid_id,
                EntityPose {
                    x: 192.0,
                    y: 0.0,
                    z: 0.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    r: 0.0,
                    g: 1.0,
                    b: 0.0,
                    a: 1.0,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        let same = alchemy_protocol::entity_trs(
            mid_id,
            192.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        let mut guard = HashSet::new();
        let n = apply_lod_delta_entities(
            &mut world,
            &[same],
            &[],
            &near,
            LOCAL_USER_ROOT_UNSET,
            false,
            &mut guard,
        );
        assert_eq!(n, 0);
        assert!(world.entities.contains_key(&mid_id));
    }

    /// x00c7c: lod removes clear mid-band user_roots (near / local kept).
    #[test]
    fn apply_lod_removes_mid_band_user_root() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut world = WorldView {
            last_frame_tick: Some(3),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [(
                mid_id,
                EntityPose {
                    x: 192.0,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        let mut guard = HashSet::new();
        let n = apply_lod_delta_entities(
            &mut world,
            &[],
            &[mid_id],
            &near,
            LOCAL_USER_ROOT_UNSET,
            false,
            &mut guard,
        );
        assert_eq!(n, 1);
        assert!(!world.entities.contains_key(&mid_id));
    }

    fn lod_sample_frame(
        tick: u64,
        upserts: Vec<alchemy_protocol::Entity>,
        removes: Vec<u32>,
    ) -> RenderFrame {
        RenderFrame {
            tick,
            host_time_ms: tick.saturating_mul(200),
            upserts,
            removes,
            host_sig: vec![],
            sim_tick: tick,
            redundancy: 0,
            acked_intent_seq: vec![],
            scene_rev: 0,
            scene_snapshot: None,
            visual_overrides: vec![],
        }
    }

    /// x00c7c: same-tick new LodCell upsert then old LodCell remove → entity stays.
    #[test]
    fn lod_drain_same_tick_upsert_then_remove_merges() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut world = WorldView::default();
        let near = moore_cell_set(CellId([0, 0, 0]));
        let moved = alchemy_protocol::entity_trs(
            mid_id,
            400.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        let mut frames = [
            lod_sample_frame(5, vec![moved.clone()], vec![]),
            lod_sample_frame(5, vec![], vec![mid_id]),
        ];
        let (changed, epoch_tick) =
            apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
        assert!(changed >= 1);
        assert_eq!(epoch_tick, 5);
        assert!((world.entities.get(&mid_id).unwrap().x - 400.0).abs() < f32::EPSILON);
    }

    /// x00c7c: reverse arrival — old LodCell remove then new LodCell upsert merges.
    #[test]
    fn lod_drain_same_tick_remove_then_upsert_merges() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut world = WorldView {
            last_frame_tick: Some(4),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [(
                mid_id,
                EntityPose {
                    x: 192.0,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        let moved = alchemy_protocol::entity_trs(
            mid_id,
            400.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        let mut frames = [
            lod_sample_frame(5, vec![], vec![mid_id]),
            lod_sample_frame(5, vec![moved], vec![]),
        ];
        let (changed, epoch_tick) =
            apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
        assert_eq!(changed, 2);
        assert_eq!(epoch_tick, 5);
        assert!((world.entities.get(&mid_id).unwrap().x - 400.0).abs() < f32::EPSILON);
    }

    /// x00c7c: backlog with newer tick before older — sort keeps newer authoritative.
    #[test]
    fn lod_drain_sorts_mixed_ticks_newer_wins() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut world = WorldView {
            last_frame_tick: Some(4),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [(
                mid_id,
                EntityPose {
                    // Outside near Moore around origin (cell [3,0,0]).
                    x: 192.0,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let near = moore_cell_set(CellId([0, 0, 0]));
        let stale = alchemy_protocol::entity_trs(
            mid_id,
            250.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        // Arrival order: tick 6 exit, then stale tick 5 upsert. Without ascending sort,
        // tick 5 would recreate the entity after the newer remove.
        let mut frames = [
            lod_sample_frame(6, vec![], vec![mid_id]),
            lod_sample_frame(5, vec![stale], vec![]),
        ];
        let (changed, epoch_tick) =
            apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
        assert!(changed >= 1);
        assert_eq!(epoch_tick, 6);
        assert!(
            !world.entities.contains_key(&mid_id),
            "newer tick-6 remove must win over stale tick-5 upsert"
        );
    }

    /// x00c7c: within a single lod frame, upserts∩removes stays remove-wins.
    #[test]
    fn lod_same_frame_upsert_remove_intersection_remove_wins() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut world = WorldView::default();
        let near = moore_cell_set(CellId([0, 0, 0]));
        let ent = alchemy_protocol::entity_trs(
            mid_id,
            192.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        let mut frames = [lod_sample_frame(1, vec![ent], vec![mid_id])];
        let (changed, _) =
            apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
        assert_eq!(changed, 1);
        assert!(!world.entities.contains_key(&mid_id));
    }

    /// x00c6b: enter snapshot is deferred under cooldown, never dropped.
    #[test]
    fn enter_snapshot_pending_waits_then_fetches() {
        let t0 = Instant::now();
        let cool = t0 + Duration::from_millis(500);
        assert_eq!(
            enter_snapshot_action(false, t0, cool),
            EnterSnapAction::Idle
        );
        assert_eq!(
            enter_snapshot_action(true, t0, cool),
            EnterSnapAction::WaitCooldown
        );
        assert_eq!(
            enter_snapshot_action(true, cool, cool),
            EnterSnapAction::FetchNow
        );
        assert_eq!(
            enter_snapshot_action(true, cool + Duration::from_millis(1), cool),
            EnterSnapAction::FetchNow
        );
    }

    /// x00c6b: successful interest-scoped snapshot clears enter pending (gap or enter path).
    #[test]
    fn gap_interest_snapshot_applied_clears_enter_pending() {
        let mut pending = true;
        clear_enter_pending_after_interest_snapshot(false, Some(&mut pending));
        assert!(pending, "failed snapshot must leave pending set");
        clear_enter_pending_after_interest_snapshot(true, Some(&mut pending));
        assert!(!pending, "applied interest snapshot satisfies enter need");
        clear_enter_pending_after_interest_snapshot(true, None);
    }

    /// x00c6c: NeedResync leaves world untouched — Intent/prediction are other threads
    /// (`spawn_input_publisher`, surface prediction) and are not locked here.
    #[test]
    fn need_resync_is_pure_wrt_world_and_has_no_intent_side_effect_api() {
        let mut world = WorldView {
            last_frame_tick: Some(10),
            last_frame_from_room: false,
            cell_tick_upsert_guard: Default::default(),
            entities: [(
                1,
                EntityPose {
                    x: 1.0,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let before = world.entities.clone();
        let outcome =
            apply_delta_entities(&mut world, 12, &[sample_entity(1, 9.0)], &[], false, false);
        assert_eq!(outcome, ApplyFrameOutcome::NeedResync);
        assert_eq!(world.entities, before);
        assert_eq!(world.last_frame_tick, Some(10));
        // Contract anchor: this module never takes `shared.intent` / owned_prediction locks
        // on the NeedResync path (see handle_frame_sample); MoveIntent publish continues.
    }

    #[test]
    fn entity_holders_stay_in_sync_across_upsert_remove_replace_and_prune() {
        let mut world = WorldView::default();
        let mut e1 = sample_entity(1, 1.0);
        e1.holder = alchemy_protocol::entity_holder_from_slot(0);
        let mut e2 = sample_entity(2, 500.0);
        e2.holder = alchemy_protocol::entity_holder_from_slot(2);

        assert_eq!(
            apply_delta_entities(&mut world, 1, &[e1, e2], &[], true, true),
            ApplyFrameOutcome::Applied
        );
        assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));
        assert_eq!(world.entity_holders.get(&2), Some(&e2.holder));

        // AOI prune drops far entity pose and its holder together.
        let near = moore_cell_set(CellId([0, 0, 0]));
        prune_entities_outside_moore(&mut world, &near, None, LOCAL_USER_ROOT_UNSET);
        assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));
        assert!(!world.entity_holders.contains_key(&2));

        // Remove clears both maps.
        assert_eq!(
            apply_delta_entities(&mut world, 2, &[], &[1], false, true),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entities.contains_key(&1));
        assert!(!world.entity_holders.contains_key(&1));

        // Snapshot replace clears stale holders before inserting new ones.
        world.entity_holders.insert(99, 7);
        let mut e3 = sample_entity(3, 0.0);
        e3.holder = alchemy_protocol::ENTITY_HOLDER_NONE;
        assert_eq!(
            apply_delta_entities(&mut world, 10, &[e3], &[], true, true),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entity_holders.contains_key(&99));
        assert_eq!(
            world.entity_holders.get(&3),
            Some(&alchemy_protocol::ENTITY_HOLDER_NONE)
        );
    }

    #[test]
    fn entity_holders_respect_same_tick_cell_merge_and_lod_sync() {
        use super::subscription::prune_lod_user_roots_outside;
        use alchemy_protocol::{entity_holder_from_slot, USER_ROOT_ENTITY_FIRST};

        // 1. same_tick_cell_merge: cross-cell remove skips guarded upsert + keeps its holder.
        let mut world = WorldView::default();
        let mut e1 = sample_entity(1, 32.0);
        e1.holder = entity_holder_from_slot(0);
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[e1], &[], false, false),
            ApplyFrameOutcome::Applied
        );
        assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[], &[1], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(world.entities.contains_key(&1));
        assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));

        // Within-frame upsert ∩ remove: remove wins and clears entity_holders too.
        assert_eq!(
            apply_delta_entities(&mut world, 5, &[e1], &[1], false, false),
            ApplyFrameOutcome::Applied
        );
        assert!(!world.entities.contains_key(&1));
        assert!(!world.entity_holders.contains_key(&1));

        // 2. apply_lod_delta_entities: pose unchanged + holder changed still updates entity_holders,
        //    and prune_lod_user_roots_outside drops holder alongside entity.
        let mid_id = USER_ROOT_ENTITY_FIRST + 1;
        let mut lod_world = WorldView::default();
        let near = moore_cell_set(CellId([0, 0, 0]));
        let mut mid = alchemy_protocol::entity_trs(
            mid_id,
            192.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            0.0,
            1.0,
            0.0,
            1.0,
        );
        mid.holder = alchemy_protocol::ENTITY_HOLDER_NONE;
        let mut guard = HashSet::new();
        assert_eq!(
            apply_lod_delta_entities(
                &mut lod_world,
                &[mid],
                &[],
                &near,
                LOCAL_USER_ROOT_UNSET,
                false,
                &mut guard,
            ),
            1
        );
        assert_eq!(
            lod_world.entity_holders.get(&mid_id),
            Some(&alchemy_protocol::ENTITY_HOLDER_NONE)
        );
        // Same pose, different holder -> updates entity_holders without triggering a pose apply.
        mid.holder = entity_holder_from_slot(3);
        assert_eq!(
            apply_lod_delta_entities(
                &mut lod_world,
                &[mid],
                &[],
                &near,
                LOCAL_USER_ROOT_UNSET,
                false,
                &mut guard,
            ),
            0
        );
        assert_eq!(
            lod_world.entity_holders.get(&mid_id),
            Some(&entity_holder_from_slot(3))
        );
        // LOD prune outside far lod center drops both entity and holder.
        let far_lod = moore_lod_set([10, 0, 0]);
        prune_lod_user_roots_outside(&mut lod_world, &far_lod, &near, LOCAL_USER_ROOT_UNSET);
        assert!(!lod_world.entities.contains_key(&mid_id));
        assert!(!lod_world.entity_holders.contains_key(&mid_id));
    }
}
