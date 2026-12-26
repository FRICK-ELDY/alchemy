//! Mid-band Avatar sync LOD delta application, batch drain, and enter-snapshot scheduling.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Instant;

use alchemy_protocol::decode_limits::{check_payload_bytes, WireClass};
use alchemy_protocol::frame_delta::{
    parse_host_pub, verify_and_decode_frame_delta_with_key, FrameDelta, FrameDeltaError,
};
use alchemy_protocol::scene_entry_is_user_root;
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::VerifyingKey;
#[cfg(test)]
use alchemy_protocol::RenderFrame;
use alchemy_shared_sim::spatial::CellId;
use zenoh::bytes::ZBytes;

use super::apply::WireEntityPose;
use super::sample_gate::FrameGateCounters;
use super::subscription::snapshot_world_poses_for_epoch;
use crate::bus::wire::open_zenoh_payload_into;
use crate::scene::{self, EntityPose, SharedState, LOCAL_USER_ROOT_UNSET};

/// Reusable plaintext buffer pool for batched LOD sample drains (s-898).
///
/// Guarantees: retains heap capacities across drains so steady-state LOD bursts avoid
/// per-sample plaintext `Vec<u8>` allocations; failed samples recycle their slot immediately.
///
/// Two-phase usage (ready for zero-copy borrowed views in s-899):
/// 1. Phase 1 (mutable): call [`Self::reset`], then [`Self::acquire`] / [`Self::release_last`]
///    to decrypt every drained sample into distinct slots.
/// 2. Phase 2 (shared): iterate [`Self::active_slices`] to verify and build borrowed
///    [`LodDeltaView`]s without conflicting with mutable pool borrows.
#[derive(Default)]
pub(super) struct LodPlaintextPool {
    buffers: Vec<Vec<u8>>,
    used: usize,
}

impl LodPlaintextPool {
    /// Reset active slot count for a new drain while keeping allocated capacities.
    pub(super) fn reset(&mut self) {
        self.used = 0;
    }

    /// Acquire the next cleared plaintext buffer slot in this drain.
    pub(super) fn acquire(&mut self) -> &mut Vec<u8> {
        let idx = self.used;
        self.used += 1;
        if idx == self.buffers.len() {
            self.buffers.push(Vec::new());
        }
        let buf = &mut self.buffers[idx];
        buf.clear();
        buf
    }

    /// Return the most recently acquired slot when AEAD/size checks failed so the next
    /// sample in the same drain reuses it without growing the pool.
    pub(super) fn release_last(&mut self) {
        if self.used > 0 {
            self.used -= 1;
            self.buffers[self.used].clear();
        }
    }

    /// Iterate populated plaintext slices from the current drain (shared borrow for Phase 2).
    pub(super) fn active_slices(&self) -> impl Iterator<Item = &[u8]> {
        self.buffers[..self.used].iter().map(Vec::as_slice)
    }

    #[cfg(test)]
    pub(super) fn slot_count(&self) -> usize {
        self.buffers.len()
    }

    #[cfg(test)]
    pub(super) fn used_count(&self) -> usize {
        self.used
    }
}

/// Borrowed view contract for a verified LOD frame inside [`apply_lod_drain_frames`] (s-898 / s-899).
pub(super) trait LodDeltaView {
    fn tick(&self) -> u64;

    fn apply_to_world(
        &self,
        world: &mut scene::WorldView,
        near: &HashSet<[i32; 3]>,
        keep_id: u32,
        upsert_guard: &mut HashSet<u32>,
    ) -> usize;
}

impl LodDeltaView for FrameDelta<'_> {
    fn tick(&self) -> u64 {
        FrameDelta::tick(self)
    }

    fn apply_to_world(
        &self,
        world: &mut scene::WorldView,
        near: &HashSet<[i32; 3]>,
        keep_id: u32,
        upsert_guard: &mut HashSet<u32>,
    ) -> usize {
        apply_lod_delta_entities(
            world,
            self.upserts()
                .into_iter()
                .flatten()
                .map(WireEntityPose::from_fb_pose),
            self.removes().into_iter().flatten(),
            near,
            keep_id,
            true,
            upsert_guard,
        )
    }
}

#[cfg(test)]
impl LodDeltaView for RenderFrame {
    fn tick(&self) -> u64 {
        self.tick
    }

    fn apply_to_world(
        &self,
        world: &mut scene::WorldView,
        near: &HashSet<[i32; 3]>,
        keep_id: u32,
        upsert_guard: &mut HashSet<u32>,
    ) -> usize {
        apply_lod_delta_entities(
            world,
            self.upserts.iter(),
            self.removes.iter(),
            near,
            keep_id,
            true,
            upsert_guard,
        )
    }
}

fn entity_pose_unchanged(existing: &EntityPose, e: &WireEntityPose) -> bool {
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
pub(super) fn apply_lod_delta_entities<U, R>(
    world: &mut scene::WorldView,
    upserts: U,
    removes: R,
    near: &HashSet<[i32; 3]>,
    keep_id: u32,
    merge: bool,
    upsert_guard: &mut HashSet<u32>,
) -> usize
where
    U: IntoIterator,
    U::Item: Into<WireEntityPose>,
    R: IntoIterator,
    R::Item: Borrow<u32>,
{
    let mut applied = 0usize;
    let mut upsert_ids_this_frame: HashSet<u32> = HashSet::new();

    for raw in upserts {
        let e: WireEntityPose = raw.into();
        if merge {
            upsert_ids_this_frame.insert(e.id);
        }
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
            if entity_pose_unchanged(existing, &e) {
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

    for raw_id in removes {
        let id = *raw_id.borrow();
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
pub(super) fn apply_lod_drain_frames<F: LodDeltaView>(
    world: &mut scene::WorldView,
    frames: &mut [F],
    near: &HashSet<[i32; 3]>,
    keep_id: u32,
) -> (usize, u64) {
    frames.sort_by_key(|f| f.tick());
    let mut upsert_guard: HashSet<u32> = HashSet::new();
    let mut guard_tick: Option<u64> = None;
    let mut frames_with_changes = 0usize;
    let mut epoch_tick = 0u64;
    for frame in frames.iter() {
        let tick = frame.tick();
        if guard_tick != Some(tick) {
            upsert_guard.clear();
            guard_tick = Some(tick);
        }
        let n = frame.apply_to_world(world, near, keep_id, &mut upsert_guard);
        if n == 0 {
            continue;
        }
        frames_with_changes = frames_with_changes.saturating_add(1);
        epoch_tick = epoch_tick.max(tick);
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

/// Phase 1: AEAD-open and size-check one lod sample into a pooled plaintext buffer.
fn open_lod_plaintext_into(
    shared: &SharedState,
    bytes: &ZBytes,
    plaintext_buf: &mut Vec<u8>,
    gates: &mut FrameGateCounters,
) -> bool {
    if let Err(err) = open_zenoh_payload_into(shared, AeadKind::Frame, bytes, plaintext_buf) {
        gates.dropped_aead += 1;
        log::warn!("drop FrameDelta lod: AEAD: {err}");
        return false;
    }
    if let Err(err) = check_payload_bytes(WireClass::Frame, plaintext_buf.len()) {
        gates.dropped_limits += 1;
        log::warn!("drop FrameDelta lod: {err}");
        return false;
    }
    true
}

/// Phase 2: verify + zero-copy decode one opened lod plaintext slice (no world mutation · s-899).
fn decode_verified_lod_frame<'a>(
    vk: &VerifyingKey,
    plaintext: &'a [u8],
    gates: &mut FrameGateCounters,
) -> Option<FrameDelta<'a>> {
    match verify_and_decode_frame_delta_with_key(vk, plaintext) {
        Ok(delta) => Some(delta),
        Err(err) => {
            if matches!(
                err,
                FrameDeltaError::PayloadTooLarge { .. } | FrameDeltaError::Limit(_)
            ) {
                gates.dropped_limits += 1;
            }
            log::warn!("drop FrameDelta lod: {err}");
            None
        }
    }
}

/// Drain pending lod samples: apply all under one world lock, then **one** pose-only
/// epoch ingest (avoids flipping PublishedPair once per LodCell · x00c7c).
pub(super) fn drain_lod_samples(
    shared: &SharedState,
    lod_rx: &mpsc::Receiver<ZBytes>,
    near: &HashSet<[i32; 3]>,
    plaintext_pool: &mut LodPlaintextPool,
    gates: &mut FrameGateCounters,
) {
    plaintext_pool.reset();
    // Phase 1: open all drained envelopes into reusable pool slots.
    while let Ok(bytes) = lod_rx.try_recv() {
        let buf = plaintext_pool.acquire();
        if !open_lod_plaintext_into(shared, &bytes, buf, gates) {
            plaintext_pool.release_last();
        }
    }
    if plaintext_pool.active_slices().next().is_none() {
        return;
    }
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone());
    let Some(host_pub) = host_pub else {
        log::warn!("drop FrameDelta lod: host_pub not yet known from Manifest");
        return;
    };
    let Ok(vk) = parse_host_pub(&host_pub) else {
        log::warn!("drop FrameDelta lod: invalid host_pub from Manifest");
        return;
    };
    // Phase 2: borrow populated slices immutably to verify and build zero-copy views.
    let mut frames = Vec::new();
    for plaintext in plaintext_pool.active_slices() {
        if let Some(frame) = decode_verified_lod_frame(&vk, plaintext, gates) {
            frames.push(frame);
        }
    }
    if frames.is_empty() {
        return;
    }
    let keep = shared.local_user_root();
    let (poses_for_epoch, epoch_tick) = {
        let Some(mut world) = shared.world.try_write() else {
            log::warn!("drop FrameDelta lod: world writer poisoned");
            return;
        };
        let (changed, epoch_tick) = apply_lod_drain_frames(&mut world, &mut frames, near, keep);
        if changed == 0 {
            // Pose-stable LOD upserts can still refresh `entity_holders`; publish so readers
            // observe the holder slab even when epoch ingest is skipped.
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
