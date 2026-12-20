//! Verified RenderFrame delta application, tick-gate, and epoch/owned-prediction dispatch.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use alchemy_protocol::wire_crypto::{frame_entities_finite, verify_frame};
use alchemy_protocol::{
    decide_cell_frame_tick, decide_room_frame_tick, FrameTickDecision, RenderFrame,
    FRAME_TICK_GAP_RESYNC,
};

use super::subscription::prune_entities_outside_moore;
use crate::scene::{self, EntityPose, SharedState};

/// Outcome of [`apply_frame`] (x0023 / x0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ApplyFrameOutcome {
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
pub(super) fn apply_delta_entities(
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
pub(super) fn apply_frame(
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
                crate::sync::epoch_mirror::ingest_applied_world(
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
