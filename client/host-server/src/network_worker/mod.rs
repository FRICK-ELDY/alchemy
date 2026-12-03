//! Zenoh publish worker (x0042 / P1-3 remainder · x0095 pose scratch).
//!
//! Guarantees: Frame / Manifest / Presence `put().wait()` run only on `zenoh-publish`;
//! Frame channel payload is wire-agnostic poses (+ removes / gate flags); encode+sign
//! stay inside this module (protobuf today); Frame slot coalesce keeps **latest poses**
//! but **unions `removes`** and **sticky-OR `resume_catchup`** (mid-net removes and
//! gate catch-up are not dropped); gated samples **defer** coalesced removes /
//! sticky catch-up until the next allowed Frame (does not rely on physics alone);
//! empty-hold / catch-up / 30Hz tick match pre-x0042;
//! net-tick pose `Vec`s recycle via [`PoseScratchPool`] (acquire → submit → coalesce/worker
//! release) so the steady path does not `Vec::with_capacity` each net tick.
//! `put` failure on Room `…/frame` is fail-closed via `process::exit(78)` (same
//! severity as former main-loop `?`, without returning to physics).
//! x00c0: after a successful Room frame put, dirty upserts are bucketed by
//! [`alchemy_shared_sim::sim_pages::CellId`] and each non-empty cell is soft-put as a
//! **separately sealed** `…/frame/cell/{cx}_{cy}_{cz}` frame (same `net_tick`).
//! x00c2: `last_wire_cell` tracks the last published delivery cell per entity; on
//! cell-boundary cross or Room `removes` / `removes_only`, the **old cell** also
//! receives a soft-put with cell-scoped `removes` (remove-only cells included).
//! Room still carries full `removes` + `acked_intent_seq` (fail-closed). Cell
//! seal/put failure and LRU eviction are logged + counted and do **not** kill the
//! Room path.
//! x00c7b: after Room success, occupied `user_root` poses from `last_sent` are
//! bucketed by LodCell (`cell_to_lod_cell` / stride=3) and soft-put to
//! `…/frame/lod/{lx}_{ly}_{lz}` at ≤5 Hz (wall ≈200 ms) as an **occupied roster**
//! plus **exit removes** vs `last_lod_ids` (empty LodCell → remove-only). Rate gate
//! (`last_lod_put_at`) and `last_lod_ids` advance only when at least one lod put
//! reaches the wire. Lod seal/put / LRU are isolated from cell stats and never
//! fail-close Room.
//! x0107: after Room success (including empty-delta keyframe Room puts), occupied
//! cells from `last_sent` are soft-put at ≤1 Hz as an **occupied roster** plus
//! **exit removes** vs `last_keyframe_ids`. **Attempt** gate (`last_cell_keyframe_attempt_at`)
//! advances whenever a keyframe batch is tried (empty-delta Room put included) so a
//! total soft-put failure cannot Room-flood at physics Hz. `last_keyframe_ids` advances
//! on **successful keyframe cell put** and on **successful dirty cell soft-put**
//! (`merge_keyframe_ids_after_dirty`; keeps exit-remove / empty-cell roster coherent).
//! `last_cell_keyframe_at` advances only when ≥1 keyframe cell put reaches the wire.
//! Empty-delta Room put is **keyframe carriage** only (≤1 Hz attempt); not a free
//! empty-tick publisher. Same-tick dirty cell puts skip a keyframe for those cells
//! (retry on the next attempt window if dirty failed).
//! #359: `snapshot_cache` upserts track the full `last_sent` roster (minus this tick's
//! published removes), not the dirty-only Frame sample — late-join `…/snapshot` GET must
//! not shrink to the current dirty subset.
//! Non-guarantees: rkyv/bytemuck wire; Prometheus; backpressure that stalls physics;
//! draining pending jobs / joining the worker on `stop()` (process exit may drop
//! in-flight puts); Manifest logical (non-bytes) jobs — sealed bytes pass through;
//! zero-alloc encode/AEAD/Zenoh; pooling of `removes` / upsert `Entity` vecs;
//! zero-clone cell upsert packing (cell path still clones `Entity` for sign/seal);
//! cell / lod put reachability (x00c5 client default is cell mainline); same-tick multi-cell merge;
//! keyframe-interval-sub recovery; lod snapshot; world mesh / Grab on lod keys.

mod coalesce;
mod publish;

// Public surface kept for tests / external refs; the bin crate does not use every item.
#[allow(unused_imports)]
pub use coalesce::{coalesce_frame, OutboundHub, PoseScratchPool};
#[allow(unused_imports)]
pub use publish::{
    apply_last_keyframe_ids, apply_last_lod_ids, bucket_cell_exit_removes, bucket_entities_by_cell,
    bucket_upsert_indices_by_cell, bucket_user_roots_by_lod_cell, catchup_after_publish_gate,
    cell_keyframe_rate_gate_open, lod_rate_gate_open, materialize_cell_soft_puts,
    merge_keyframe_ids_after_dirty, plan_cell_frame_buckets, plan_cell_keyframe_puts,
    plan_lod_soft_puts, CellSoftPut, CELL_KEYFRAME_MIN_INTERVAL, CELL_PUBLISHER_CACHE_MAX,
    LOD_MIN_INTERVAL, LOD_PUBLISHER_CACHE_MAX,
};
#[cfg(test)]
use publish::{
    apply_last_wire_cell, bucket_upserts_by_cell, collect_keyframe_entities,
    lru_evicts_before_insert, pick_lru_victim,
};

use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{Entity, PresenceState, RenderFrame};
use alchemy_shared_sim::sim_pages::BITMASK_WORDS;
use anyhow::{Context, Result};
use publish::{CellPublisherCache, LodPublisherCache};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use crate::pose_delta;

/// Host pose sample shared across physics → network (not a wire type).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub qx: f64,
    pub qy: f64,
    pub qz: f64,
    pub qw: f64,
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
    /// Wire `Entity.holder` (0 = none, 1..=32 = slot+1 · x00af).
    pub holder: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum ManifestReason {
    Epoch,
    Republish,
    JoinAssist,
}

#[derive(Clone, Debug)]
pub struct ManifestJob {
    pub bytes: Vec<u8>,
    pub revision: u64,
    pub epoch: u64,
    pub reason: ManifestReason,
}

#[derive(Clone, Debug)]
pub struct PresenceJob {
    pub state: PresenceState,
    /// True when this is a late-joiner republish (same revision cadence).
    pub republish: bool,
}

/// Wire-agnostic Frame sample produced by physics.
///
/// Not `Clone`: `poses` may be a pooled scratch (x0095). Cloning would bypass the
/// recycle contract and allocate a duplicate `Vec`.
#[derive(Debug, Default)]
pub struct FrameSample {
    /// Full live pose set (empty for mid-net remove-only flush; not pooled).
    pub poses: Vec<(u32, Pose)>,
    pub removes: Vec<u32>,
    pub resume_catchup: bool,
    pub publish_allowed: bool,
    /// Mid-net reclaim flush (no pose delta this physics step).
    pub removes_only: bool,
    pub host_time_ms: u64,
    /// Physics tick at sample time (`RenderFrame.sim_tick` · x00af).
    pub sim_tick: u64,
    /// Per user_root slot last applied Intent seq (`RenderFrame.acked_intent_seq`).
    pub acked_intent_seq: Vec<u64>,
    /// When true, `poses` is the dirty set (x00b1): skip `last_sent` pose_changed filter.
    pub dirty_authored: bool,
    /// Bits detached from acc at pack (x00b1): restore on empty/fail, discard on success.
    pub dirty_inflight_mask: Option<[u64; BITMASK_WORDS]>,
    /// Host live_scene_rev tip (x00b3); stamped onto `RenderFrame.scene_rev`.
    pub scene_rev: u64,
}

/// Counters shared with the physics 1s log.
#[derive(Default)]
pub struct PublishStats {
    pub publishes: AtomicU64,
    pub upsert_entities: AtomicU64,
    pub empty_delta_frames: AtomicU64,
    pub coalesce_frames: AtomicU64,
    pub net_tick: AtomicU64,
    /// Successful soft-puts to `…/frame/cell/…` (x00c0 multi-cell).
    pub cell_publishes: AtomicU64,
    /// Soft-fail count for cell put (Room path still advanced).
    pub cell_publish_failures: AtomicU64,
    /// LRU evictions when publisher cache is at [`CELL_PUBLISHER_CACHE_MAX`] (x00c0).
    pub cell_publish_skips: AtomicU64,
    /// Successful soft-puts to `…/frame/lod/…` (x00c7).
    pub lod_publishes: AtomicU64,
    /// Soft-fail count for lod put / declare (Room path still advanced).
    pub lod_publish_failures: AtomicU64,
    /// LRU evictions when lod publisher cache is at [`LOD_PUBLISHER_CACHE_MAX`] (x00c7).
    pub lod_publish_skips: AtomicU64,
    /// In-flight dirty masks to OR back on the physics thread after empty/fail put (x00b1).
    pub wire_dirty_restores: Mutex<Vec<[u64; BITMASK_WORDS]>>,
}

/// 1s window snapshot from [`PublishStats::snapshot_and_reset`] (x00c0 multi-cell · x00c7 lod).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PublishStatsWindow {
    pub publishes: u64,
    pub upsert_entities: u64,
    pub empty_delta_frames: u64,
    pub coalesce_frames: u64,
    /// Cumulative net tick (not window-reset).
    pub net_tick: u64,
    pub cell_ok: u64,
    pub cell_fail: u64,
    pub cell_skip: u64,
    pub lod_ok: u64,
    pub lod_fail: u64,
    pub lod_skip: u64,
}

impl PublishStats {
    pub fn snapshot_and_reset(&self) -> PublishStatsWindow {
        PublishStatsWindow {
            publishes: self.publishes.swap(0, Ordering::Relaxed),
            upsert_entities: self.upsert_entities.swap(0, Ordering::Relaxed),
            empty_delta_frames: self.empty_delta_frames.swap(0, Ordering::Relaxed),
            coalesce_frames: self.coalesce_frames.swap(0, Ordering::Relaxed),
            net_tick: self.net_tick.load(Ordering::Relaxed),
            cell_ok: self.cell_publishes.swap(0, Ordering::Relaxed),
            cell_fail: self.cell_publish_failures.swap(0, Ordering::Relaxed),
            cell_skip: self.cell_publish_skips.swap(0, Ordering::Relaxed),
            lod_ok: self.lod_publishes.swap(0, Ordering::Relaxed),
            lod_fail: self.lod_publish_failures.swap(0, Ordering::Relaxed),
            lod_skip: self.lod_publish_skips.swap(0, Ordering::Relaxed),
        }
    }
}

pub struct NetworkWorkerHandles {
    pub hub: Arc<OutboundHub>,
    pub stats: Arc<PublishStats>,
}

pub struct NetworkWorkerConfig {
    pub manifest_pub: zenoh::pubsub::Publisher<'static>,
    pub presence_pub: zenoh::pubsub::Publisher<'static>,
    pub frame_pub: zenoh::pubsub::Publisher<'static>,
    /// Zenoh session for on-demand cell publishers (x00c0).
    pub session: zenoh::Session,
    /// Room wire_cap for [`frame_cell_key`].
    pub wire_cap: String,
    pub snapshot_cache: Arc<Mutex<RenderFrame>>,
    pub host_key: SigningKey,
    /// Room id for AEAD AAD (x0069).
    pub room_id: String,
    /// Shared Room AEAD keys (current + prev grace · x007e).
    pub room_aead: host_server::room_aead::SharedRoomAead,
}

fn to_entity(id: u32, pose: Pose) -> Entity {
    let mut e = alchemy_protocol::entity_trs(
        id,
        pose.x,
        pose.y,
        pose.z,
        [pose.qx, pose.qy, pose.qz, pose.qw],
        [pose.sx, pose.sy, pose.sz],
        pose.r,
        pose.g,
        pose.b,
        pose.a,
    );
    e.holder = pose.holder;
    e
}

fn pose_changed(prev: Pose, next: Pose) -> bool {
    pose_delta::translation_changed([prev.x, prev.y, prev.z], [next.x, next.y, next.z])
        || pose_delta::orientation_changed(
            [prev.qx, prev.qy, prev.qz, prev.qw],
            [next.qx, next.qy, next.qz, next.qw],
        )
        || pose_delta::scale_changed([prev.sx, prev.sy, prev.sz], [next.sx, next.sy, next.sz])
        || prev.holder != next.holder
}

struct WorkerState {
    last_sent: HashMap<u32, Pose>,
    /// Last successfully published delivery cell per entity (x00c2 cell-exit removes).
    last_wire_cell: HashMap<u32, [i32; 3]>,
    net_tick: u64,
    last_published_tick: Option<u64>,
    /// Wall clock of last **successful** lod soft-put batch (x00c7 ≤5 Hz).
    last_lod_put_at: Option<Instant>,
    /// Last successfully published user_root ids per LodCell (roster / exit removes · x00c7).
    last_lod_ids: HashMap<[i32; 3], HashSet<u32>>,
    /// Wall clock of last **attempted** cell keyframe batch (x0107 ≤1 Hz; success or fail).
    /// Empty-delta Room carriage uses this so soft-put total failure cannot flood Room.
    last_cell_keyframe_attempt_at: Option<Instant>,
    /// Wall clock of last **successful** cell keyframe soft-put batch (x0107).
    last_cell_keyframe_at: Option<Instant>,
    /// Last successfully keyframed entity ids per fine cell (roster / exit removes · x0107).
    last_keyframe_ids: HashMap<[i32; 3], HashSet<u32>>,
    /// Removes / catch-up deferred while `publish_allowed == false` (or mid-net
    /// during an in-flight catch-up). Applied on the next allowed Frame.
    deferred_removes: Vec<u32>,
    deferred_catchup: bool,
}

/// Spawn `zenoh-publish`. Returns hub/stats for the physics loop.
pub fn spawn_network_worker(config: NetworkWorkerConfig) -> Result<NetworkWorkerHandles> {
    let hub = Arc::new(OutboundHub::new());
    let stats = Arc::new(PublishStats::default());

    let hub_w = Arc::clone(&hub);
    let stats_w = Arc::clone(&stats);

    thread::Builder::new()
        .name("zenoh-publish".into())
        .spawn(move || {
            let NetworkWorkerConfig {
                manifest_pub,
                presence_pub,
                frame_pub,
                session,
                wire_cap,
                snapshot_cache,
                host_key,
                room_id,
                room_aead,
            } = config;
            let mut cell_pubs =
                CellPublisherCache::new(session.clone(), room_id.clone(), wire_cap.clone());
            let mut lod_pubs = LodPublisherCache::new(session, room_id.clone(), wire_cap);
            let mut state = WorkerState {
                last_sent: HashMap::new(),
                last_wire_cell: HashMap::new(),
                net_tick: 0,
                last_published_tick: None,
                last_lod_put_at: None,
                last_lod_ids: HashMap::new(),
                last_cell_keyframe_attempt_at: None,
                last_cell_keyframe_at: None,
                last_keyframe_ids: HashMap::new(),
                deferred_removes: Vec::new(),
                deferred_catchup: false,
            };
            log::info!(
                "network worker ready (Zenoh put off physics thread; AEAD on; cell dirty filter x00c0; cell exit remove x00c2; lod roster+exit soft-put x00c7; cell keyframe ≤1Hz attempt-gated x0107)"
            );
            while let Some((frame, presence, manifest)) = hub_w.take_batch() {
                if let Some(job) = manifest {
                    state.handle_manifest(&manifest_pub, &room_id, &room_aead, job);
                }
                if let Some(job) = presence {
                    state.handle_presence(&presence_pub, &host_key, &room_id, &room_aead, job);
                }
                if let Some(sample) = frame {
                    state.handle_frame(
                        &frame_pub,
                        &mut cell_pubs,
                        &mut lod_pubs,
                        &host_key,
                        &room_id,
                        &room_aead,
                        &snapshot_cache,
                        &stats_w,
                        sample,
                        &hub_w,
                    );
                }
            }
            log::info!("network worker stopped");
        })
        .context("spawn zenoh-publish")?;

    Ok(NetworkWorkerHandles { hub, stats })
}

#[cfg(test)]
mod tests {
    use super::coalesce::{POSE_SCRATCH_CAPACITY, POSE_SCRATCH_POOLED};
    use super::*;
    use std::time::Duration;

    /// x00c0: 1s window swaps cell soft-put / skip counters with Room delta stats.
    #[test]
    fn snapshot_and_reset_includes_cell_window() {
        let stats = PublishStats::default();
        stats.publishes.store(3, Ordering::Relaxed);
        stats.cell_publishes.store(2, Ordering::Relaxed);
        stats.cell_publish_failures.store(1, Ordering::Relaxed);
        stats.cell_publish_skips.store(4, Ordering::Relaxed);
        stats.net_tick.store(9, Ordering::Relaxed);
        let w = stats.snapshot_and_reset();
        assert_eq!(
            w,
            PublishStatsWindow {
                publishes: 3,
                upsert_entities: 0,
                empty_delta_frames: 0,
                coalesce_frames: 0,
                net_tick: 9,
                cell_ok: 2,
                cell_fail: 1,
                cell_skip: 4,
                lod_ok: 0,
                lod_fail: 0,
                lod_skip: 0,
            }
        );
        assert_eq!(stats.publishes.load(Ordering::Relaxed), 0);
        assert_eq!(stats.cell_publishes.load(Ordering::Relaxed), 0);
        assert_eq!(stats.cell_publish_failures.load(Ordering::Relaxed), 0);
        assert_eq!(stats.cell_publish_skips.load(Ordering::Relaxed), 0);
        assert_eq!(stats.net_tick.load(Ordering::Relaxed), 9);
    }

    #[test]
    fn snapshot_and_reset_includes_lod_window() {
        let stats = PublishStats::default();
        stats.lod_publishes.store(5, Ordering::Relaxed);
        stats.lod_publish_failures.store(2, Ordering::Relaxed);
        stats.lod_publish_skips.store(1, Ordering::Relaxed);
        let w = stats.snapshot_and_reset();
        assert_eq!(w.lod_ok, 5);
        assert_eq!(w.lod_fail, 2);
        assert_eq!(w.lod_skip, 1);
        assert_eq!(stats.lod_publishes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn lod_rate_gate_respects_min_interval() {
        let t0 = Instant::now();
        assert!(lod_rate_gate_open(None, t0));
        assert!(!lod_rate_gate_open(Some(t0), t0));
        assert!(!lod_rate_gate_open(
            Some(t0),
            t0 + LOD_MIN_INTERVAL - Duration::from_millis(1)
        ));
        assert!(lod_rate_gate_open(Some(t0), t0 + LOD_MIN_INTERVAL));
    }

    #[test]
    fn cell_keyframe_rate_gate_respects_min_interval() {
        let t0 = Instant::now();
        assert!(cell_keyframe_rate_gate_open(None, t0));
        assert!(!cell_keyframe_rate_gate_open(Some(t0), t0));
        assert!(!cell_keyframe_rate_gate_open(
            Some(t0),
            t0 + CELL_KEYFRAME_MIN_INTERVAL - Duration::from_millis(1)
        ));
        assert!(cell_keyframe_rate_gate_open(
            Some(t0),
            t0 + CELL_KEYFRAME_MIN_INTERVAL
        ));
    }

    #[test]
    fn plan_cell_keyframe_puts_resends_roster_and_exit_removes() {
        let a = entity_at(1, 0.0, 0.0, 0.0);
        let mut last = HashMap::new();
        last.insert([0, 0, 0], HashSet::from([1u32]));
        last.insert([1, 0, 0], HashSet::from([2u32]));
        // A stays at origin; B gone → cell [1,0,0] remove-only; origin roster re-sent.
        let puts = plan_cell_keyframe_puts(&[a], &last);
        let origin = puts.iter().find(|(c, _, _)| *c == [0, 0, 0]).unwrap();
        assert_eq!(origin.1.len(), 1);
        assert_eq!(origin.1[0].id, 1);
        assert!(origin.2.is_empty());
        let far = puts.iter().find(|(c, _, _)| *c == [1, 0, 0]).unwrap();
        assert!(far.1.is_empty());
        assert_eq!(far.2, vec![2]);
    }

    #[test]
    fn plan_cell_keyframe_puts_full_roster_when_unchanged_and_empty_when_vacant() {
        let a = entity_at(1, 0.0, 0.0, 0.0);
        let mut last = HashMap::new();
        last.insert([0, 0, 0], HashSet::from([1u32]));
        // Same roster as last keyframe → still emits occupied upserts (full keyframe).
        let puts = plan_cell_keyframe_puts(&[a], &last);
        assert_eq!(puts.len(), 1);
        assert_eq!(puts[0].0, [0, 0, 0]);
        assert_eq!(puts[0].1.len(), 1);
        assert!(puts[0].2.is_empty());

        // No live entities and no prior → nothing to put (empty-delta should skip Room).
        let empty = plan_cell_keyframe_puts(&[], &HashMap::new());
        assert!(empty.is_empty());
    }

    #[test]
    fn empty_delta_keyframe_attempt_gate_blocks_flood_after_try() {
        // Attempt stamp (not only success) must close the ≤1 Hz gate so empty-delta
        // Room carriage cannot re-enter every physics tick after total soft-put failure.
        let t0 = Instant::now();
        assert!(cell_keyframe_rate_gate_open(None, t0));
        assert!(!cell_keyframe_rate_gate_open(Some(t0), t0));
        assert!(cell_keyframe_rate_gate_open(
            Some(t0),
            t0 + CELL_KEYFRAME_MIN_INTERVAL
        ));
    }

    #[test]
    fn apply_last_keyframe_ids_clears_empty_cell() {
        let mut last = HashMap::new();
        apply_last_keyframe_ids(&mut last, [0, 0, 0], &[1, 2]);
        assert_eq!(last.get(&[0, 0, 0]).map(|s| s.len()), Some(2));
        apply_last_keyframe_ids(&mut last, [0, 0, 0], &[]);
        assert!(!last.contains_key(&[0, 0, 0]));
    }

    #[test]
    fn merge_keyframe_ids_after_dirty_upserts_and_removes() {
        let mut last = HashMap::new();
        last.insert([0, 0, 0], HashSet::from([1u32, 2]));
        merge_keyframe_ids_after_dirty(&mut last, [0, 0, 0], &[entity_at(3, 0.0, 0.0, 0.0)], &[1]);
        let set = last.get(&[0, 0, 0]).expect("cell kept");
        assert!(set.contains(&2));
        assert!(set.contains(&3));
        assert!(!set.contains(&1));
        merge_keyframe_ids_after_dirty(&mut last, [0, 0, 0], &[], &[2, 3]);
        assert!(!last.contains_key(&[0, 0, 0]));
    }

    #[test]
    fn empty_delta_keyframe_planned_when_gate_open_and_occupied() {
        // Pure planning: empty dirty + occupied last_sent ⇒ keyframe puts non-empty.
        let mut last_sent = HashMap::new();
        last_sent.insert(
            7,
            Pose {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                ..Pose::default()
            },
        );
        let kf_entities = collect_keyframe_entities(&last_sent);
        let puts = plan_cell_keyframe_puts(&kf_entities, &HashMap::new());
        assert!(!puts.is_empty());
        assert!(cell_keyframe_rate_gate_open(None, Instant::now()));
    }

    #[test]
    fn plan_lod_soft_puts_emits_exit_removes_and_empty_cells() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let a = alchemy_protocol::entity_trs(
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
        let mut last = HashMap::new();
        last.insert([0, 0, 0], HashSet::from([USER_ROOT_ENTITY_FIRST]));
        last.insert([1, 0, 0], HashSet::from([USER_ROOT_ENTITY_FIRST + 1]));
        // Only A remains at origin; B despawned → LodCell [1,0,0] remove-only.
        let puts = plan_lod_soft_puts(&[a], &last);
        let origin = puts.iter().find(|(c, _, _)| *c == [0, 0, 0]).unwrap();
        assert_eq!(origin.1.len(), 1);
        assert!(origin.2.is_empty());
        let far = puts.iter().find(|(c, _, _)| *c == [1, 0, 0]).unwrap();
        assert!(far.1.is_empty());
        assert_eq!(far.2, vec![USER_ROOT_ENTITY_FIRST + 1]);
    }

    #[test]
    fn bucket_user_roots_by_lod_cell_filters_and_strides() {
        use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
        let root = alchemy_protocol::entity_trs(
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
        // Fine cell [3,0,0] → LodCell [1,0,0] (stride 3); world x = 192 → cell 3.
        let root_far = alchemy_protocol::entity_trs(
            USER_ROOT_ENTITY_FIRST + 1,
            192.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            0.0,
            0.0,
            1.0,
        );
        let world = alchemy_protocol::entity_trs(
            42,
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
        let buckets = bucket_user_roots_by_lod_cell(&[root, root_far, world]);
        assert_eq!(buckets.get(&[0, 0, 0]).map(|v| v.len()), Some(1));
        assert_eq!(buckets[&[0, 0, 0]][0].id, USER_ROOT_ENTITY_FIRST);
        assert_eq!(buckets.get(&[1, 0, 0]).map(|v| v.len()), Some(1));
        assert_eq!(buckets[&[1, 0, 0]][0].id, USER_ROOT_ENTITY_FIRST + 1);
        assert_eq!(buckets.values().map(|v| v.len()).sum::<usize>(), 2);
    }

    #[test]
    fn pick_lru_victim_selects_oldest_stamp() {
        let stamps = [([0, 0, 0], 1u64), ([1, 0, 0], 5u64), ([2, 0, 0], 3u64)];
        assert_eq!(
            pick_lru_victim(stamps.iter().map(|(c, t)| (c, *t))),
            Some([0, 0, 0])
        );
        assert_eq!(pick_lru_victim(std::iter::empty()), None);
    }

    #[test]
    fn lru_evicts_before_insert_matches_declare_then_evict() {
        assert_eq!(lru_evicts_before_insert(0, 64), 0);
        assert_eq!(lru_evicts_before_insert(63, 64), 0);
        assert_eq!(lru_evicts_before_insert(64, 64), 1);
        assert_eq!(lru_evicts_before_insert(65, 64), 2);
        // Failed declare never reaches this helper (no shrink).
    }

    /// Exercises [`CellPublisherCache::evict_lru`] via declare-then-evict with cap=2.
    #[test]
    fn cell_publisher_cache_declare_then_evicts_lru() {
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
        let stats = PublishStats::default();
        let mut cache =
            CellPublisherCache::with_cap(session, "local".into(), LOCAL_WIRE_CAP.into(), 2);

        assert!(cache.publisher_for([0, 0, 0], &stats).is_some());
        assert!(cache.publisher_for([1, 0, 0], &stats).is_some());
        assert_eq!(cache.pubs.len(), 2);
        assert_eq!(stats.cell_publish_skips.load(Ordering::Relaxed), 0);

        // Touch [1,0,0] so [0,0,0] is LRU; third declare must evict [0,0,0] after success.
        cache.touch([1, 0, 0]);
        assert!(cache.publisher_for([2, 0, 0], &stats).is_some());
        assert_eq!(cache.pubs.len(), 2);
        assert!(!cache.pubs.contains_key(&[0, 0, 0]));
        assert!(cache.pubs.contains_key(&[1, 0, 0]));
        assert!(cache.pubs.contains_key(&[2, 0, 0]));
        assert_eq!(stats.cell_publish_skips.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn bucket_upsert_indices_match_entity_buckets() {
        let a = alchemy_protocol::entity_trs(
            1,
            0.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let b = alchemy_protocol::entity_trs(
            2,
            64.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let upserts = [a, b];
        let empty = HashSet::new();
        let idxs = bucket_upsert_indices_by_cell(&upserts, &empty);
        assert_eq!(idxs.get(&[0, 0, 0]).map(Vec::as_slice), Some(&[0][..]));
        assert_eq!(idxs.get(&[1, 0, 0]).map(Vec::as_slice), Some(&[1][..]));
        assert!(bucket_upsert_indices_by_cell(&[], &empty).is_empty());
    }

    /// x00c0: center-origin cell boundaries match shared-sim `CellId`.
    #[test]
    fn bucket_upserts_by_cell_respects_boundaries() {
        let origin = alchemy_protocol::entity_trs(
            1,
            31.9,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let next = alchemy_protocol::entity_trs(
            2,
            32.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let neg = alchemy_protocol::entity_trs(
            3,
            -32.1,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let buckets = bucket_upserts_by_cell(&[origin, next, neg]);
        assert_eq!(buckets.len(), 3);
        assert_eq!(buckets.get(&[0, 0, 0]).map(|v| v.len()), Some(1));
        assert_eq!(buckets.get(&[0, 0, 0]).map(|v| v[0].id), Some(1));
        assert_eq!(buckets.get(&[1, 0, 0]).map(|v| v[0].id), Some(2));
        assert_eq!(buckets.get(&[-1, 0, 0]).map(|v| v[0].id), Some(3));
        assert!(bucket_upserts_by_cell(&[]).is_empty());
    }

    /// x00c0: Room path keeps the full upsert list; bucketing is a separate view.
    #[test]
    fn bucket_upserts_by_cell_does_not_drop_room_entities() {
        let a = alchemy_protocol::entity_trs(
            10,
            0.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let b = alchemy_protocol::entity_trs(
            11,
            100.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        );
        let room = vec![a, b];
        let buckets = bucket_upserts_by_cell(&room);
        let bucketed: usize = buckets.values().map(|v| v.len()).sum();
        assert_eq!(room.len(), 2);
        assert_eq!(bucketed, 2);
        assert_eq!(buckets.len(), 2);
    }

    fn entity_at(id: u32, x: f64, y: f64, z: f64) -> Entity {
        alchemy_protocol::entity_trs(
            id,
            x,
            y,
            z,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        )
    }

    /// x00c2: crossing 31.9 → 32.0 removes from old cell `0_0_0`.
    #[test]
    fn bucket_cell_exit_removes_on_boundary_cross() {
        let mut last = HashMap::new();
        last.insert(1, [0, 0, 0]);
        let upserts = [entity_at(1, 32.0, 0.0, 0.0)];
        let (upsert_buckets, remove_buckets) = plan_cell_frame_buckets(&upserts, &[], &last);
        assert_eq!(
            remove_buckets.get(&[0, 0, 0]).map(Vec::as_slice),
            Some(&[1][..])
        );
        assert_eq!(remove_buckets.len(), 1);
        assert_eq!(
            upsert_buckets.get(&[1, 0, 0]).map(Vec::as_slice),
            Some(&[0][..])
        );
    }

    /// x00c2: same-cell dirty upsert yields no exit remove.
    #[test]
    fn bucket_cell_exit_removes_empty_on_same_cell() {
        let mut last = HashMap::new();
        last.insert(1, [0, 0, 0]);
        let upserts = [entity_at(1, 10.0, 0.0, 0.0)];
        let (_u, r) = plan_cell_frame_buckets(&upserts, &[], &last);
        assert!(r.is_empty());
    }

    /// x00c2: first upsert (no prior cell) yields no exit remove.
    #[test]
    fn bucket_cell_exit_removes_empty_on_first_upsert() {
        let last = HashMap::new();
        let upserts = [entity_at(1, 32.0, 0.0, 0.0)];
        let (_u, r) = plan_cell_frame_buckets(&upserts, &[], &last);
        assert!(r.is_empty());
    }

    /// x00c2: Room removes / removes_only map to the last published cell.
    #[test]
    fn bucket_cell_exit_removes_on_despawn() {
        let mut last = HashMap::new();
        last.insert(7, [1, 0, 0]);
        last.insert(8, [0, 0, 0]);
        let (upsert_buckets, remove_buckets) = plan_cell_frame_buckets(&[], &[7], &last);
        assert!(upsert_buckets.is_empty());
        assert_eq!(
            remove_buckets.get(&[1, 0, 0]).map(Vec::as_slice),
            Some(&[7][..])
        );
        assert!(!remove_buckets.contains_key(&[0, 0, 0]));
    }

    /// x00c2: upserts∩removes → no cell upsert; old cell gets remove-only; map remove-wins.
    #[test]
    fn plan_cell_frame_intersection_remove_wins() {
        let mut last = HashMap::new();
        last.insert(1, [0, 0, 0]);
        // Coalesce can leave the same id in both lists (net poses + later removes_only).
        let upserts = [entity_at(1, 32.0, 0.0, 0.0)];
        let removes = [1u32];
        let (upsert_buckets, remove_buckets) = plan_cell_frame_buckets(&upserts, &removes, &last);
        assert!(
            upsert_buckets.is_empty(),
            "despawned id must not soft-put as cell upsert"
        );
        assert_eq!(
            remove_buckets.get(&[0, 0, 0]).map(Vec::as_slice),
            Some(&[1][..])
        );

        apply_last_wire_cell(&mut last, &upserts, &removes);
        assert!(
            !last.contains_key(&1),
            "last_wire_cell must match last_sent: remove wins"
        );
    }

    /// x00c2 DoD: after Room success, boundary cross materializes old remove + new upsert.
    #[test]
    fn materialize_cell_soft_puts_boundary_cross_after_room_plan() {
        let mut last = HashMap::new();
        last.insert(1, [0, 0, 0]);
        let upserts = [entity_at(1, 32.0, 0.0, 0.0)];
        let (u, r) = plan_cell_frame_buckets(&upserts, &[], &last);
        let puts = materialize_cell_soft_puts(&upserts, u, r);
        let old = puts
            .iter()
            .find(|(c, _, _)| *c == [0, 0, 0])
            .expect("old cell");
        let new = puts
            .iter()
            .find(|(c, _, _)| *c == [1, 0, 0])
            .expect("new cell");
        assert!(old.1.is_empty(), "old cell is remove-only");
        assert_eq!(old.2.as_slice(), &[1]);
        assert_eq!(new.1.len(), 1);
        assert_eq!(new.1[0].id, 1);
        assert!(new.2.is_empty());
        assert_eq!(puts.len(), 2);
    }

    /// x00c2 DoD: removes_only / despawn materializes last-cell remove-only soft-put.
    #[test]
    fn materialize_cell_soft_puts_despawn_remove_only() {
        let mut last = HashMap::new();
        last.insert(7, [1, 0, 0]);
        let (u, r) = plan_cell_frame_buckets(&[], &[7], &last);
        let puts = materialize_cell_soft_puts(&[], u, r);
        assert_eq!(puts.len(), 1);
        assert_eq!(puts[0].0, [1, 0, 0]);
        assert!(puts[0].1.is_empty());
        assert_eq!(puts[0].2.as_slice(), &[7]);
    }

    /// x00c2: apply_last_wire_cell tracks crosses and clears despawns.
    #[test]
    fn apply_last_wire_cell_tracks_cross_and_despawn() {
        let mut last = HashMap::new();
        apply_last_wire_cell(&mut last, &[entity_at(1, 31.9, 0.0, 0.0)], &[]);
        assert_eq!(last.get(&1), Some(&[0, 0, 0]));

        apply_last_wire_cell(&mut last, &[entity_at(1, 32.0, 0.0, 0.0)], &[]);
        assert_eq!(last.get(&1), Some(&[1, 0, 0]));

        apply_last_wire_cell(&mut last, &[], &[1]);
        assert!(!last.contains_key(&1));
    }

    /// x00c2: catch-up style full live upsert set + removes aligns the map.
    #[test]
    fn apply_last_wire_cell_catchup_rewrites_map() {
        let mut last = HashMap::new();
        last.insert(1, [0, 0, 0]);
        last.insert(2, [1, 0, 0]);
        last.insert(3, [-1, 0, 0]);
        // Catch-up upserts = all live; removes = departed (mirrors catchup_after_publish_gate).
        apply_last_wire_cell(
            &mut last,
            &[
                entity_at(1, 100.0, 0.0, 0.0),
                entity_at(2, 64.0, 0.0, 0.0),
                entity_at(4, 0.0, 0.0, 0.0),
            ],
            &[3],
        );
        assert_eq!(last.get(&1), Some(&[2, 0, 0])); // floor((100+32)/64) = 2
        assert_eq!(last.get(&2), Some(&[1, 0, 0]));
        assert!(!last.contains_key(&3));
        assert_eq!(last.get(&4), Some(&[0, 0, 0]));
    }

    /// x00be: Room tick authority key and origin cell dual-publish key stay distinct.
    #[test]
    fn origin_cell_frame_key_is_distinct_from_room_frame() {
        use alchemy_protocol::{
            frame_cell_key, frame_key, FRAME_CELL_KEY_LOCAL_ORIGIN, LOCAL_WIRE_CAP,
        };
        let room = frame_key("local", LOCAL_WIRE_CAP);
        let cell = frame_cell_key("local", LOCAL_WIRE_CAP, 0, 0, 0);
        assert_eq!(cell, FRAME_CELL_KEY_LOCAL_ORIGIN);
        assert_ne!(room, cell);
        assert!(cell.ends_with("/frame/cell/0_0_0"));
        assert!(!cell.contains("/frame/**"));
    }

    /// x00be: WAN ACL must list `frame/cell/*` explicitly on the four interest paths
    /// (never widen Room `…/frame` to `…/frame/**`).
    #[test]
    fn wan_acl_lists_explicit_frame_cell_keys() {
        let roots = [
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../relay-server/config.wan.json5"
            ),
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../relay-server/config.wan.e2e.json5"
            ),
        ];
        let cell = "alchemy/dev/room/*/*/frame/cell/*";
        let forbidden = "alchemy/dev/room/*/*/frame/**";
        let required_rules = [
            "host-put-sim",
            "host-egress-declare",
            "guest-sub-sim",
            "guest-egress-sim",
        ];
        for path in roots {
            let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            assert!(
                !text.contains(forbidden),
                "{path} must not widen frame to frame/**"
            );
            let cell_count = text.matches(cell).count();
            assert!(
                cell_count >= required_rules.len(),
                "{path}: expected ≥{} `{cell}` rows, got {cell_count}",
                required_rules.len()
            );
            for rule in required_rules {
                assert!(text.contains(rule), "{path}: missing ACL rule id {rule}");
            }
        }
    }

    #[test]
    fn catchup_synthesizes_removes_and_full_upserts() {
        let mut last_sent = HashMap::new();
        last_sent.insert(3, Pose::default());
        last_sent.insert(10, Pose::default());
        let live = vec![
            (
                10,
                Pose {
                    x: 1.0,
                    ..Pose::default()
                },
            ),
            (11, Pose::default()),
        ];
        let mut remove_ids = vec![];
        let upserts = catchup_after_publish_gate(&mut last_sent, &live, &mut remove_ids);
        assert_eq!(remove_ids, vec![3]);
        assert_eq!(upserts.len(), 2);
        assert!(last_sent.contains_key(&10));
        assert!(last_sent.contains_key(&11));
        assert!(!last_sent.contains_key(&3));
        assert!((last_sent[&10].x - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn submit_frame_coalesces_latest_poses() {
        let hub = OutboundHub::new();
        let mut a_poses = hub.acquire_poses();
        a_poses.push((1, Pose::default()));
        let mut b_poses = hub.acquire_poses();
        b_poses.push((
            1,
            Pose {
                x: 9.0,
                ..Pose::default()
            },
        ));
        assert!(!hub.submit_frame(FrameSample {
            poses: a_poses,
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        assert!(hub.submit_frame(FrameSample {
            poses: b_poses,
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        let mut g = hub.pending.lock().unwrap();
        let f = g.frame.take().unwrap();
        assert_eq!(f.host_time_ms, 2);
        assert!((f.poses[0].1.x - 9.0).abs() < f64::EPSILON);
        drop(g);
        hub.release_poses(f.poses);
    }

    #[test]
    fn coalesce_dirty_authored_unions_poses_and_or_masks() {
        // x00b1: delayed worker must not drop the earlier dirty pack when coalescing.
        let pool = PoseScratchPool::new(8);
        let mut mask_a = [0u64; BITMASK_WORDS];
        mask_a[0] = 1 << 1;
        let mut mask_b = [0u64; BITMASK_WORDS];
        mask_b[0] = 1 << 3;
        let prev = FrameSample {
            poses: scratch_one(
                &pool,
                11,
                Pose {
                    x: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 2,
            acked_intent_seq: vec![],
            dirty_authored: true,
            dirty_inflight_mask: Some(mask_a),
            scene_rev: 0,
        };
        let next = FrameSample {
            poses: scratch_one(
                &pool,
                33,
                Pose {
                    x: 3.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 4,
            acked_intent_seq: vec![],
            dirty_authored: true,
            dirty_inflight_mask: Some(mask_b),
            scene_rev: 0,
        };
        let merged = coalesce_frame(prev, next, &pool);
        assert!(merged.dirty_authored);
        assert_eq!(merged.poses.len(), 2);
        assert!(merged.poses.iter().any(|(id, p)| *id == 11 && p.x == 1.0));
        assert!(merged.poses.iter().any(|(id, p)| *id == 33 && p.x == 3.0));
        let mask = merged.dirty_inflight_mask.expect("mask");
        assert_eq!(mask[0] & (1 << 1), 1 << 1);
        assert_eq!(mask[0] & (1 << 3), 1 << 3);
        pool.release(merged.poses);
    }

    #[test]
    fn coalesce_dirty_same_entity_lww_next_wins() {
        let pool = PoseScratchPool::new(8);
        let prev = FrameSample {
            poses: scratch_one(
                &pool,
                7,
                Pose {
                    x: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 1,
            acked_intent_seq: vec![],
            dirty_authored: true,
            dirty_inflight_mask: Some([1u64 << 0; BITMASK_WORDS]),
            scene_rev: 0,
        };
        let next = FrameSample {
            poses: scratch_one(
                &pool,
                7,
                Pose {
                    x: 9.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 2,
            acked_intent_seq: vec![],
            dirty_authored: true,
            dirty_inflight_mask: Some([1u64 << 1; BITMASK_WORDS]),
            scene_rev: 0,
        };
        let merged = coalesce_frame(prev, next, &pool);
        assert_eq!(merged.poses.len(), 1);
        assert_eq!(merged.poses[0].0, 7);
        assert!((merged.poses[0].1.x - 9.0).abs() < f64::EPSILON);
        pool.release(merged.poses);
    }

    #[test]
    fn coalesce_dirty_into_full_keeps_prev_inflight_mask() {
        let pool = PoseScratchPool::new(8);
        let mut mask = [0u64; BITMASK_WORDS];
        mask[0] = 1 << 5;
        let prev = FrameSample {
            poses: scratch_one(&pool, 5, Pose::default()),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 1,
            acked_intent_seq: vec![],
            dirty_authored: true,
            dirty_inflight_mask: Some(mask),
            scene_rev: 0,
        };
        let next = FrameSample {
            poses: scratch_one(
                &pool,
                99,
                Pose {
                    x: 2.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: true,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 2,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let merged = coalesce_frame(prev, next, &pool);
        assert!(!merged.dirty_authored);
        assert_eq!(merged.poses.len(), 1);
        assert_eq!(merged.poses[0].0, 99);
        let kept = merged.dirty_inflight_mask.expect("prev inflight kept");
        assert_eq!(kept[0] & (1 << 5), 1 << 5);
        pool.release(merged.poses);
    }

    fn scratch_one(pool: &PoseScratchPool, id: u32, pose: Pose) -> Vec<(u32, Pose)> {
        let mut poses = pool.acquire();
        poses.push((id, pose));
        poses
    }

    #[test]
    fn coalesce_unions_removes_across_mid_net_and_net_tick() {
        let pool = PoseScratchPool::new(8);
        let mid = FrameSample {
            poses: vec![],
            removes: vec![3, 5],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let net = FrameSample {
            poses: scratch_one(
                &pool,
                10,
                Pose {
                    qw: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![5, 7],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let m = coalesce_frame(mid, net, &pool);
        assert_eq!(m.removes, vec![3, 5, 7]);
        assert!(!m.removes_only);
        assert_eq!(m.poses.len(), 1);
        assert_eq!(m.host_time_ms, 2);
        pool.release(m.poses);
    }

    #[test]
    fn coalesce_net_then_removes_only_keeps_poses_and_unions_removes() {
        let pool = PoseScratchPool::new(8);
        let net = FrameSample {
            poses: scratch_one(
                &pool,
                10,
                Pose {
                    qw: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![1],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let mid = FrameSample {
            poses: vec![],
            removes: vec![2],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let m = coalesce_frame(net, mid, &pool);
        assert!(!m.removes_only);
        assert_eq!(m.removes, vec![1, 2]);
        assert_eq!(m.poses.len(), 1);
        assert_eq!(m.poses[0].0, 10);
        assert_eq!(m.host_time_ms, 2);
        pool.release(m.poses);
    }

    #[test]
    fn gated_defer_preserves_removes_and_catchup_for_next_allowed() {
        let mut state = WorkerState {
            last_sent: HashMap::new(),
            last_wire_cell: HashMap::new(),
            net_tick: 0,
            last_published_tick: None,
            last_lod_put_at: None,
            last_lod_ids: HashMap::new(),
            last_cell_keyframe_attempt_at: None,
            last_cell_keyframe_at: None,
            last_keyframe_ids: HashMap::new(),
            deferred_removes: Vec::new(),
            deferred_catchup: false,
        };
        state.defer_until_allowed(vec![3, 5], true);
        let mut removes = vec![7];
        let mut catchup = false;
        state.take_deferred(&mut removes, &mut catchup);
        assert_eq!(removes, vec![3, 5, 7]);
        assert!(catchup);
        assert!(state.deferred_removes.is_empty());
        assert!(!state.deferred_catchup);
    }

    #[test]
    fn presence_coalesce_prefers_first_publish_log_flag() {
        let hub = OutboundHub::new();
        assert!(!hub.submit_presence(PresenceJob {
            state: PresenceState {
                revision: 1,
                ..Default::default()
            },
            republish: false,
        }));
        assert!(hub.submit_presence(PresenceJob {
            state: PresenceState {
                revision: 2,
                ..Default::default()
            },
            republish: true,
        }));
        let mut g = hub.pending.lock().unwrap();
        let p = g.presence.take().unwrap();
        assert_eq!(p.state.revision, 2);
        assert!(!p.republish);
    }

    #[test]
    fn coalesce_two_removes_only_keeps_union() {
        let pool = PoseScratchPool::new(8);
        let a = FrameSample {
            poses: vec![],
            removes: vec![1],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let b = FrameSample {
            poses: vec![],
            removes: vec![2],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let m = coalesce_frame(a, b, &pool);
        assert!(m.removes_only);
        assert_eq!(m.removes, vec![1, 2]);
        assert!(m.poses.is_empty());
        pool.release(m.poses);
    }

    #[test]
    fn coalesce_keeps_resume_catchup_sticky() {
        let pool = PoseScratchPool::new(8);
        let catchup = FrameSample {
            poses: scratch_one(
                &pool,
                10,
                Pose {
                    qw: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: true,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let later = FrameSample {
            poses: scratch_one(
                &pool,
                10,
                Pose {
                    x: 1.0,
                    qw: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let m = coalesce_frame(catchup, later, &pool);
        assert!(
            m.resume_catchup,
            "gate catch-up must survive later net tick"
        );
        assert!((m.poses[0].1.x - 1.0).abs() < f64::EPSILON);
        pool.release(m.poses);
    }

    #[test]
    fn submit_frame_coalesce_recycles_discarded_pose_scratch() {
        let hub = OutboundHub::new();
        assert_eq!(hub.pose_pool.free_len(), POSE_SCRATCH_POOLED);
        let mut a_poses = hub.acquire_poses();
        assert_eq!(hub.pose_pool.free_len(), POSE_SCRATCH_POOLED - 1);
        let a_cap = a_poses.capacity();
        assert!(a_cap >= POSE_SCRATCH_CAPACITY);
        a_poses.push((1, Pose::default()));
        assert!(!hub.submit_frame(FrameSample {
            poses: a_poses,
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        // One scratch still pending; free list keeps the other startup scratches (POOLED-1).
        assert_eq!(hub.pose_pool.free_len(), POSE_SCRATCH_POOLED - 1);

        let mut b_poses = hub.acquire_poses();
        b_poses.push((
            1,
            Pose {
                x: 9.0,
                ..Pose::default()
            },
        ));
        assert!(hub.submit_frame(FrameSample {
            poses: b_poses,
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        // Coalesce released `a` into free; pending still holds `b` → free_len == POOLED-1.
        assert_eq!(hub.pose_pool.free_len(), POSE_SCRATCH_POOLED - 1);

        let recycled = hub.acquire_poses();
        assert_eq!(
            recycled.capacity(),
            a_cap,
            "coalesce must return the discarded scratch with capacity"
        );
        assert!(recycled.is_empty());
        hub.release_poses(recycled);

        let mut g = hub.pending.lock().unwrap();
        let f = g.frame.take().unwrap();
        assert!((f.poses[0].1.x - 9.0).abs() < f64::EPSILON);
        let pending_cap = f.poses.capacity();
        drop(g);
        hub.release_poses(f.poses);
        assert_eq!(hub.pose_pool.free_len(), POSE_SCRATCH_POOLED);
        let again = hub.acquire_poses();
        assert_eq!(again.capacity(), pending_cap);
        hub.release_poses(again);
    }

    #[test]
    fn pose_scratch_release_preserves_capacity_roundtrip() {
        let pool = PoseScratchPool::new(POSE_SCRATCH_CAPACITY);
        let mut buf = pool.acquire();
        let cap = buf.capacity();
        buf.push((7, Pose::default()));
        pool.release(buf);
        let again = pool.acquire();
        assert!(again.is_empty());
        assert_eq!(again.capacity(), cap);
        pool.release(again);
    }

    #[test]
    fn pose_scratch_ignores_empty_literal_on_release() {
        let pool = PoseScratchPool::new(8);
        assert_eq!(pool.free_len(), POSE_SCRATCH_POOLED);
        pool.release(Vec::new());
        assert_eq!(pool.free_len(), POSE_SCRATCH_POOLED);
    }

    #[test]
    fn pose_scratch_miss_uses_configured_capacity() {
        let pool = PoseScratchPool::new(8);
        let mut held = Vec::new();
        for _ in 0..POSE_SCRATCH_POOLED {
            held.push(pool.acquire());
        }
        assert_eq!(pool.free_len(), 0);
        let miss = pool.acquire();
        assert_eq!(miss.capacity(), 8);
        pool.release(miss);
        for buf in held {
            pool.release(buf);
        }
    }

    #[test]
    fn mid_net_removes_only_does_not_touch_pose_pool() {
        let hub = OutboundHub::new();
        let before = hub.pose_pool.free_len();
        assert!(!hub.submit_frame(FrameSample {
            poses: vec![],
            removes: vec![3],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        assert_eq!(hub.pose_pool.free_len(), before);
        let mut g = hub.pending.lock().unwrap();
        let f = g.frame.take().unwrap();
        assert!(f.removes_only);
        assert!(f.poses.is_empty());
        assert_eq!(f.poses.capacity(), 0);
        drop(g);
        // Empty literal must still not enter the free list.
        hub.release_poses(f.poses);
        assert_eq!(hub.pose_pool.free_len(), before);
    }

    #[test]
    fn submit_frame_coalesce_preserves_removes_and_catchup() {
        let hub = OutboundHub::new();
        assert!(!hub.submit_frame(FrameSample {
            poses: vec![],
            removes: vec![3],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 1,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        let mut poses = hub.acquire_poses();
        poses.push((
            10,
            Pose {
                qw: 1.0,
                ..Pose::default()
            },
        ));
        assert!(hub.submit_frame(FrameSample {
            poses,
            removes: vec![],
            resume_catchup: true,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 0,
            acked_intent_seq: vec![],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        }));
        let mut g = hub.pending.lock().unwrap();
        let f = g.frame.take().unwrap();
        assert_eq!(f.removes, vec![3]);
        assert!(f.resume_catchup);
        assert!(!f.removes_only);
        drop(g);
        hub.release_poses(f.poses);
    }

    #[test]
    fn pose_changed_detects_translation() {
        // Identity quat — Pose::default leaves qw=0 which forces orientation change.
        let a = Pose {
            qw: 1.0,
            ..Pose::default()
        };
        let b = Pose {
            x: 1.0,
            qw: 1.0,
            ..Pose::default()
        };
        assert!(pose_changed(a, b));
        assert!(!pose_changed(a, a));
    }

    #[test]
    fn pose_changed_detects_holder() {
        let a = Pose {
            qw: 1.0,
            ..Pose::default()
        };
        let b = Pose {
            qw: 1.0,
            holder: alchemy_protocol::entity_holder_from_slot(0),
            ..Pose::default()
        };
        assert!(pose_changed(a, b));
    }

    #[test]
    fn coalesce_removes_only_keeps_prev_acked_even_if_next_nonempty() {
        let pool = PoseScratchPool::new(8);
        let net = FrameSample {
            poses: scratch_one(
                &pool,
                10,
                Pose {
                    qw: 1.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 40,
            acked_intent_seq: vec![7, 0, 3],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let mid = FrameSample {
            poses: vec![],
            removes: vec![2],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: true,
            host_time_ms: 2,
            sim_tick: 41,
            // Deliberately mismatched next ack/sim_tick: coalesce must keep prev with poses.
            acked_intent_seq: vec![9, 1, 4],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let m = coalesce_frame(net, mid, &pool);
        assert_eq!(m.sim_tick, 40, "sim_tick stays with prior pose sample");
        assert_eq!(
            m.acked_intent_seq,
            vec![7, 0, 3],
            "acked stays with prior pose sample"
        );
        assert_eq!(m.poses.len(), 1);
        pool.release(m.poses);
    }

    #[test]
    fn coalesce_net_tick_takes_next_acked_and_sim_tick() {
        let pool = PoseScratchPool::new(8);
        let a = FrameSample {
            poses: scratch_one(&pool, 1, Pose::default()),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 1,
            sim_tick: 10,
            acked_intent_seq: vec![1],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let b = FrameSample {
            poses: scratch_one(
                &pool,
                1,
                Pose {
                    x: 2.0,
                    ..Pose::default()
                },
            ),
            removes: vec![],
            resume_catchup: false,
            publish_allowed: true,
            removes_only: false,
            host_time_ms: 2,
            sim_tick: 12,
            acked_intent_seq: vec![9],
            dirty_authored: false,
            dirty_inflight_mask: None,
            scene_rev: 0,
        };
        let m = coalesce_frame(a, b, &pool);
        assert_eq!(m.sim_tick, 12);
        assert_eq!(m.acked_intent_seq, vec![9]);
        assert!((m.poses[0].1.x - 2.0).abs() < f64::EPSILON);
        pool.release(m.poses);
    }
}
