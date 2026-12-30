//! Verified RenderFrame delta application, tick-gate, and epoch/owned-prediction dispatch.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::sync::atomic::Ordering;

use alchemy_protocol::frame_delta::{EntityPose as FbEntityPose, FrameDelta};
use alchemy_protocol::wire_crypto::{frame_entities_finite, verify_frame};
use alchemy_protocol::{
    decide_cell_frame_tick, decide_room_frame_tick, FrameTickDecision, RenderFrame,
    FRAME_TICK_GAP_RESYNC,
};

use super::subscription::prune_entities_outside_moore;
use crate::scene::{self, EntityPose, SharedState, VisualOverrideEntry};

/// Wire-agnostic entity pose item accepted by [`apply_delta_entities`] and
/// [`super::lod::apply_lod_delta_entities`] (s-898: compatible with Protobuf slices and
/// FlatBuffers `Vector` iterators).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WireEntityPose {
    pub(super) id: u32,
    pub(super) holder: u32,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) z: f64,
    pub(super) qx: f64,
    pub(super) qy: f64,
    pub(super) qz: f64,
    pub(super) qw: f64,
    pub(super) sx: f64,
    pub(super) sy: f64,
    pub(super) sz: f64,
    pub(super) r: f32,
    pub(super) g: f32,
    pub(super) b: f32,
    pub(super) a: f32,
}

impl From<&alchemy_protocol::Entity> for WireEntityPose {
    #[inline]
    fn from(e: &alchemy_protocol::Entity) -> Self {
        Self {
            id: e.id,
            holder: e.holder,
            x: e.x,
            y: e.y,
            z: e.z,
            qx: e.qx,
            qy: e.qy,
            qz: e.qz,
            qw: e.qw,
            sx: e.sx,
            sy: e.sy,
            sz: e.sz,
            r: e.r,
            g: e.g,
            b: e.b,
            a: e.a,
        }
    }
}

impl From<alchemy_protocol::Entity> for WireEntityPose {
    #[inline]
    fn from(e: alchemy_protocol::Entity) -> Self {
        Self::from(&e)
    }
}

impl WireEntityPose {
    #[inline]
    pub(super) fn from_fb_pose(e: &FbEntityPose) -> Self {
        let pos = e.pos();
        let rot = e.rot();
        let scale = e.scale();
        let color = e.color();
        Self {
            id: e.id(),
            holder: e.holder(),
            x: pos.x(),
            y: pos.y(),
            z: pos.z(),
            qx: rot.x(),
            qy: rot.y(),
            qz: rot.z(),
            qw: rot.w(),
            sx: scale.x(),
            sy: scale.y(),
            sz: scale.z(),
            r: color.r(),
            g: color.g(),
            b: color.b(),
            a: color.a(),
        }
    }
}

/// Scalar metadata of an already-verified frame delta / snapshot.
#[derive(Debug, Clone, Copy)]
pub(super) struct VerifiedFrameMeta {
    pub(super) tick: u64,
    pub(super) host_time_ms: u64,
    pub(super) scene_rev: u64,
}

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
pub(super) fn apply_delta_entities<U, R>(
    world: &mut scene::WorldView,
    tick: u64,
    upserts: U,
    removes: R,
    replace_entities: bool,
    from_room: bool,
) -> ApplyFrameOutcome
where
    U: IntoIterator + Clone,
    U::Item: Into<WireEntityPose>,
    R: IntoIterator,
    R::Item: Borrow<u32>,
{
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
    // Per-id membership for merge removes (avoid O(|removes|·|upserts|) scans).
    let mut upsert_ids_this_frame: HashSet<u32> = HashSet::new();
    for raw in upserts.clone() {
        let e: WireEntityPose = raw.into();
        if same_tick_cell_merge {
            upsert_ids_this_frame.insert(e.id);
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
    }
    for raw_id in removes {
        let id = *raw_id.borrow();
        // Priority (x00c3): within-frame upserts∩removes → remove wins (host 契約).
        // Cross-cell: skip remove of id only when that id has no upsert this frame and is guarded.
        if same_tick_cell_merge
            && !upsert_ids_this_frame.contains(&id)
            && world.cell_tick_upsert_guard.contains(&id)
        {
            continue;
        }
        world.entities.remove(&id);
        world.entity_holders.remove(&id);
    }

    if !from_room && !replace_entities {
        for raw in upserts {
            let e: WireEntityPose = raw.into();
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

/// Options for [`apply_verified_frame`] (keeps arity low and avoids paired `bool` confusion).
#[derive(Debug, Clone, Copy)]
pub(super) struct ApplyFrameOpts<'a> {
    pub(super) replace_entities: bool,
    pub(super) from_room: bool,
    /// When set on successful snapshot replace: prune Moore-exterior under the same lock
    /// (x00c6 Interest exit — no Room-full ghost frame between replace and prune).
    pub(super) interest_near: Option<&'a HashSet<[i32; 3]>>,
    /// x00c7c: keep mid-band remote user_roots inside lod Moore across snapshot prune.
    pub(super) interest_lod: Option<&'a HashSet<[i32; 3]>>,
}

/// Apply an already-verified frame delta / snapshot from borrowed iterator inputs (s-898).
///
/// Snapshot contract (x0023): success requires **non-empty `upserts`**. Empty signed
/// frames (host not ready) must not set `snapshot_ok`. Snapshot also **skips** the
/// tick gate so a racing delta cannot block convergence.
///
/// Delta contract (x0024): tick advance beyond [`FRAME_TICK_GAP_RESYNC`] →
/// [`ApplyFrameOutcome::NeedResync`] (no partial apply).
pub(super) fn apply_verified_frame<U, R, A, V>(
    shared: &SharedState,
    meta: VerifiedFrameMeta,
    upserts: U,
    removes: R,
    acked_intent_seq: A,
    visual_overrides: V,
    opts: ApplyFrameOpts<'_>,
) -> ApplyFrameOutcome
where
    U: IntoIterator + Clone,
    U::Item: Into<WireEntityPose>,
    R: IntoIterator,
    R::Item: Borrow<u32>,
    A: IntoIterator<Item = u64> + Clone,
    V: IntoIterator<Item = VisualOverrideEntry>,
{
    let ApplyFrameOpts {
        replace_entities,
        from_room,
        interest_near,
        interest_lod,
    } = opts;
    if replace_entities && upserts.clone().into_iter().next().is_none() {
        log::warn!(
            "drop snapshot: empty upserts (tick={}); host not ready — retry later",
            meta.tick
        );
        return ApplyFrameOutcome::Dropped;
    }
    let keep_root = shared.local_user_root();
    // Single lock for tick gate + entity mutate (+ optional Interest prune).
    let Some(mut world) = shared.world.try_write() else {
        log::warn!("drop Frame: world writer poisoned");
        return ApplyFrameOutcome::Dropped;
    };
    let prev_tick = world.last_frame_tick;
    let outcome = apply_delta_entities(
        &mut world,
        meta.tick,
        upserts,
        removes,
        replace_entities,
        from_room,
    );
    if outcome != ApplyFrameOutcome::Applied {
        world.skip_publish();
    }
    if outcome == ApplyFrameOutcome::Applied && replace_entities {
        if let Some(near) = interest_near {
            prune_entities_outside_moore(&mut world, near, interest_lod, keep_root);
        }
    }
    // TRS + holder copy under world lock on Applied only; mirror after drop (avoid world ↔
    // epoch/owned_prediction lock order and keep DropStale/NeedResync lock-free w.r.t. owned).
    // Only clone `entity_holders` while a local Grab hold is active (0 alloc on non-grab frames).
    let applied_snapshot = if outcome == ApplyFrameOutcome::Applied {
        if meta.scene_rev > 0 {
            shared
                .last_observed_host_scene_rev
                .fetch_max(meta.scene_rev, Ordering::Relaxed);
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
            if !replace_entities && prev_tick.is_some_and(|p| meta.tick < p) =>
        {
            log::warn!(
                "drop RenderFrame: tick {} < last {}",
                meta.tick,
                prev_tick.unwrap_or(0)
            );
        }
        ApplyFrameOutcome::NeedResync => {
            log::warn!(
                "frame tick gap: got {} last {:?} (max_gap={FRAME_TICK_GAP_RESYNC}); defer delta → snapshot",
                meta.tick,
                prev_tick
            );
            // Verified host Frame still proves the host is alive (x007c stall / Inventory Live).
            shared.note_host_alive();
        }
        ApplyFrameOutcome::Applied => {
            shared.metrics.note_frame_accepted();
            shared.note_host_alive();
            // Room frames and snapshots keep override / ack / grab apply.
            // Override / ack stay tick-gated so a newer dedicated key is not rewound.
            // Snapshot still replaces pose / holder without that gate, so grab reconcile
            // and the grab_correct watermark follow the snapshot even when overrides skip.
            // Cell FrameDelta leaves dedicated-key state unchanged (s-1205).
            let room_or_snapshot = from_room || replace_entities;
            if room_or_snapshot {
                let _ = shared.volatile_visual_overrides.apply_wire_at_tick(
                    meta.tick,
                    visual_overrides,
                    || shared.note_room_acked_intent_seq(acked_intent_seq.clone()),
                );
                shared.note_grab_correct_watermark(meta.tick);
            }
            if let Some((poses, holders)) = applied_snapshot {
                // Phase 3 will add wire `sim_tick`; until then net `tick` is the sim clock.
                crate::sync::epoch_mirror::ingest_applied_world(
                    &shared.epoch,
                    &poses,
                    meta.tick,
                    meta.host_time_ms,
                );
                // x00ab / #558 / #565: reconcile held Grab on authority with wire Entity.holder
                // and local slot `acked_intent_seq`.
                if room_or_snapshot {
                    if let Some(holders) = holders.as_ref() {
                        shared.reconcile_held_on_authority(
                            &poses,
                            holders,
                            Some(meta.tick),
                            acked_intent_seq,
                        );
                    }
                }
            }
        }
        _ => {}
    }
    outcome
}

/// Apply an already-verified FlatBuffers [`FrameDelta`] (30Hz `…/frame*` delta path · s-899 / s-941).
pub(super) fn apply_frame_delta(
    shared: &SharedState,
    delta: &FrameDelta<'_>,
    from_room: bool,
) -> ApplyFrameOutcome {
    apply_verified_frame(
        shared,
        VerifiedFrameMeta {
            tick: delta.tick(),
            host_time_ms: delta.host_time_ms(),
            scene_rev: delta.scene_rev(),
        },
        delta
            .upserts()
            .into_iter()
            .flatten()
            .map(WireEntityPose::from_fb_pose),
        delta.removes().into_iter().flatten(),
        delta.acked_intent_seq().into_iter().flatten(),
        delta
            .visual_overrides()
            .into_iter()
            .flatten()
            .map(VisualOverrideEntry::from),
        ApplyFrameOpts {
            replace_entities: false,
            from_room,
            interest_near: None,
            interest_lod: None,
        },
    )
}

/// Verify and apply a Protobuf [`RenderFrame`]. `replace_entities` clears the map first
/// (snapshot convergence).
pub(super) fn apply_frame(
    shared: &SharedState,
    frame: &RenderFrame,
    replace_entities: bool,
    from_room: bool,
    interest_near: Option<&HashSet<[i32; 3]>>,
    interest_lod: Option<&HashSet<[i32; 3]>>,
) -> ApplyFrameOutcome {
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone());
    let Some(host_pub) = host_pub else {
        log::warn!("drop RenderFrame: host_pub not yet known from Manifest");
        return ApplyFrameOutcome::Dropped;
    };
    if let Err(err) = verify_frame(&host_pub, frame) {
        log::warn!("drop RenderFrame: bad host_sig: {err}");
        return ApplyFrameOutcome::Dropped;
    }
    if !frame_entities_finite(frame) {
        log::warn!(
            "drop RenderFrame: non-finite entity fields (tick={})",
            frame.tick
        );
        return ApplyFrameOutcome::Dropped;
    }
    apply_verified_frame(
        shared,
        VerifiedFrameMeta {
            tick: frame.tick,
            host_time_ms: frame.host_time_ms,
            scene_rev: frame.scene_rev,
        },
        frame.upserts.iter(),
        frame.removes.iter(),
        frame.acked_intent_seq.iter().copied(),
        frame.visual_overrides.iter().map(VisualOverrideEntry::from),
        ApplyFrameOpts {
            replace_entities,
            from_room,
            interest_near,
            interest_lod,
        },
    )
}
