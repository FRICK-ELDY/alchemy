//! Client-side Frame → `SimArena` / `EpochSnapshotPair` kinematic mirror (x0090 / s-1122).
//!
//! Guarantees: after a verified Applied Frame, published Prev = previous Published and
//! Published reflects kinematic TRS (`inv_mass=0`, no `DYNAMIC`); membership follows the
//! full entity map; freelist row reuse is safe for GPU pack via `STATE_TELEPORT_THIS_TICK`
//! and generation/ABA gate in [`crate::sync::epoch_view::pack_aligned_gpu_faces_from_arena_into`].
//! After ingest, [`crate::sync::epoch_view::sync_topology_flat_roots`] refreshes Hierarchy
//! topology (x0094; flat parents only). Near Applied Frame also advances `ArenaSnapshotPair`
//! and sim-tick jitter. Mid-band lod / AOI prune use [`ingest_applied_world_poses`] so
//! TRS lands in `SimArena` / Epoch mirror **without** advancing the near jitter clock (x00c7).
//!
//! Non-guarantees: held/Prefab parent sync; color on tape; host ArcSwap sharing;
//! XPBD. Draw/Grab/eye display TRS is frozen from `ArenaSnapshotPair` (`begin_display_frame` / `out`; s-1122);
//! color channels remain WorldView.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_shared_sim::sim_arena::{SimArena, SimFace};
use alchemy_shared_sim::{
    ArenaSnapshotPair, EpochHotGrowCounter, EpochSheet, NodeHandle, ReadinessMask,
    WorldTransformf64,
};

use crate::sync::epoch_view::EpochViewState;

/// Wire `RenderFrame` publish period for SceneGpu α-lerp.
///
/// Host physics ticks at 60Hz; **signed Frame / snapshot on the wire is 30Hz**
/// (`x0006` 内部 60Hz / 配信 30Hz). α tracks wire Frame spacing, not Rapier tick.
pub const EPOCH_FRAME_PERIOD: Duration = Duration::from_nanos(33_333_333);

/// Thin TRS for mirror ingest (avoids `epoch_mirror → scene` module cycle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KinematicPose {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub qx: f32,
    pub qy: f32,
    pub qz: f32,
    pub qw: f32,
    pub sx: f32,
    pub sy: f32,
    pub sz: f32,
}

impl Default for KinematicPose {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
        }
    }
}

/// Working tape + `entity_id →` row map under [`EpochViewState`].
///
/// `live` is `Arc` so publish can share the Curr pointer (`publish_arcs`) and
/// keep dirty bits on the published face while clearing only the working copy.
/// Steady ingest still does **two** deep sheet clones (`make_mut` for mutate +
/// `make_mut` for `clear_dirty` while faces hold Curr) — not a clone-count win.
#[derive(Debug)]
pub struct EpochFrameMirror {
    entity_rows: HashMap<u32, NodeHandle>,
    live: Arc<EpochSheet>,
    arena: Box<SimArena>,
    arena_recycle_prev: SimFace,
    arena_recycle_published: SimFace,
    arena_grows: EpochHotGrowCounter,
    pub publishes: u64,
}

impl Default for EpochFrameMirror {
    fn default() -> Self {
        Self {
            entity_rows: HashMap::new(),
            live: Arc::new(EpochSheet::default()),
            arena: Box::new(SimArena::with_slots(0)),
            arena_recycle_prev: SimFace::default(),
            arena_recycle_published: SimFace::default(),
            arena_grows: EpochHotGrowCounter::default(),
            publishes: 0,
        }
    }
}

impl EpochFrameMirror {
    pub fn entity_count(&self) -> usize {
        self.entity_rows.len()
    }

    pub fn row_for(&self, entity_id: u32) -> Option<NodeHandle> {
        self.entity_rows.get(&entity_id).copied()
    }

    /// Reconcile `entities` into live `SimArena` + `EpochSheet` and publish both (s-1122).
    ///
    /// Returns row ids that were tombstoned or freshly allocated this ingest
    /// (callers clear Hierarchy collapse bits for both — freelist reuse safe).
    pub fn ingest_world(
        &mut self,
        snapshots: &alchemy_shared_sim::EpochSnapshotPair,
        arena_snapshots: &ArenaSnapshotPair,
        entities: &HashMap<u32, KinematicPose>,
        sim_tick: u64,
    ) -> Vec<u32> {
        let mut collapse_clear = Vec::new();
        let prev = Arc::clone(&self.live);
        self.arena.carry_over();
        {
            let sheet = Arc::make_mut(&mut self.live);

            let stale: Vec<u32> = self
                .entity_rows
                .keys()
                .copied()
                .filter(|id| !entities.contains_key(id))
                .collect();
            for id in stale {
                if let Some(handle) = self.entity_rows.remove(&id) {
                    collapse_clear.push(handle.row_id);
                    let _ = sheet.tombstone(handle);
                }
            }

            for (&entity_id, pose) in entities {
                let (handle, is_fresh) = match self.entity_rows.get(&entity_id).copied() {
                    Some(h) => (h, false),
                    None => {
                        let h = sheet.alloc_row();
                        // Freelist reuse: never inherit a prior collapse bit.
                        collapse_clear.push(h.row_id);
                        let idx = h.row_id as usize;
                        sheet.readiness[idx] =
                            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                        sheet.owner_scope[idx] = entity_id;
                        self.entity_rows.insert(entity_id, h);
                        (h, true)
                    }
                };
                if self.arena.slot_count() < sheet.len() {
                    self.arena.resize(sheet.len());
                }
                let xf = pose_to_kinematic(pose);
                if let Err(err) = sheet.set_transform(handle.row_id, xf) {
                    log::warn!("epoch mirror set_transform entity_id={entity_id}: {err:?}");
                }
                self.arena.write_world_pos_f64(handle.row_id, xf.position);
                self.arena.write_rot(
                    handle.row_id,
                    xf.rotation[0],
                    xf.rotation[1],
                    xf.rotation[2],
                    xf.rotation[3],
                );
                self.arena
                    .write_scale(handle.row_id, xf.scale[0], xf.scale[1], xf.scale[2]);
                if is_fresh {
                    // Fresh / freelist-reused slot: snap GPU interp to Curr (no ghost lerp).
                    self.arena.write_teleport(handle.row_id, true);
                }
            }
        }

        // `0` means unset on published faces; never publish a real clock as 0.
        let published_at_ns = monotonic_ns().max(1);
        // Publish SimArena Prev (prior Published) + Published (this Work) before rotate,
        // recycling the displaced SimFace buffers to avoid steady-state Vec allocations.
        self.arena_grows.begin_tick();
        self.arena_recycle_prev
            .clone_columns_from(self.arena.published(), &mut self.arena_grows);
        self.arena_recycle_published
            .clone_columns_from(self.arena.work(), &mut self.arena_grows);
        let prev_face = std::mem::take(&mut self.arena_recycle_prev);
        let curr_face = std::mem::take(&mut self.arena_recycle_published);
        let _misses = arena_snapshots.publish_recycling(
            prev_face,
            curr_face,
            sim_tick,
            published_at_ns,
            &mut self.arena_recycle_prev,
            &mut self.arena_recycle_published,
        );
        self.arena.rotate_faces();
        // Publish before clear_dirty so the Curr Arc keeps this tick's dirty bits.
        snapshots.publish_arcs(prev, Arc::clone(&self.live), published_at_ns);
        // CoW again if faces still share `live` — clear only the working copy.
        Arc::make_mut(&mut self.live).clear_dirty();
        self.publishes = self.publishes.wrapping_add(1);
        collapse_clear
    }
}

fn pose_to_kinematic(pose: &KinematicPose) -> WorldTransformf64 {
    let q = glam::Quat::from_xyzw(pose.qx, pose.qy, pose.qz, pose.qw);
    let rot = if q.length_squared() < 1e-12 {
        glam::Quat::IDENTITY
    } else {
        q.normalize()
    };
    let scale = {
        let s = glam::Vec3::new(pose.sx, pose.sy, pose.sz);
        if s.length_squared() < 1e-12 {
            glam::Vec3::ONE
        } else {
            s
        }
    };
    WorldTransformf64 {
        position: [pose.x as f64, pose.y as f64, pose.z as f64],
        inv_mass: 0.0,
        rotation: [rot.x, rot.y, rot.z, rot.w],
        scale: [scale.x, scale.y, scale.z],
        frame_delta_xyz: [0.0, 0.0, 0.0],
        flags: 0,
        _pad0: 0,
        _pad1: [0; 4],
    }
}

fn process_start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn monotonic_ns() -> u64 {
    process_start()
        .elapsed()
        .as_nanos()
        .min(u128::from(u64::MAX)) as u64
}

/// Decode `EpochFaces::published_at_ns` using the shared process-start clock.
pub fn published_instant(ns: u64) -> Option<Instant> {
    if ns == 0 {
        None
    } else {
        Some(process_start() + Duration::from_nanos(ns))
    }
}

/// α in \[0,1\] from last mirror publish vs assumed **wire** 30Hz period.
pub fn epoch_interp_alpha(published_at: Option<Instant>, now: Instant) -> f32 {
    let Some(at) = published_at else {
        return 1.0;
    };
    let elapsed = now.saturating_duration_since(at);
    let period = EPOCH_FRAME_PERIOD.as_secs_f32().max(1e-6);
    (elapsed.as_secs_f32() / period).clamp(0.0, 1.0)
}

/// Ingest after WorldView mutation (near Applied Frame).
///
/// `sim_tick` / `host_time_ms` drive x00aa jitter (pass wire `tick` / `host_time_ms`
/// until proto grows a dedicated `sim_tick`). Mid-band lod / prune must use
/// [`ingest_applied_world_poses`] instead — same tick multi-LodCell samples must
/// not collapse α to 1.0 via `prev_host_time_ms == curr_host_time_ms`.
pub fn ingest_applied_world(
    epoch: &EpochViewState,
    entities: &HashMap<u32, KinematicPose>,
    sim_tick: u64,
    host_time_ms: u64,
) {
    ingest_applied_world_inner(epoch, entities, sim_tick, Some(host_time_ms));
}

/// Mid-band / AOI prune: update Epoch + `SimArena` poses without touching sim jitter (x00c7).
///
/// Near 30Hz display clock stays owned by cell/Room Applied Frames only.
pub fn ingest_applied_world_poses(
    epoch: &EpochViewState,
    entities: &HashMap<u32, KinematicPose>,
    sim_tick: u64,
) {
    ingest_applied_world_inner(epoch, entities, sim_tick, None);
}

fn ingest_applied_world_inner(
    epoch: &EpochViewState,
    entities: &HashMap<u32, KinematicPose>,
    sim_tick: u64,
    host_time_ms: Option<u64>,
) {
    let Ok(mut mirror) = epoch.mirror.lock() else {
        log::warn!("epoch mirror lock poisoned; skip ingest");
        return;
    };
    let collapse_clear =
        mirror.ingest_world(&epoch.snapshots, &epoch.arena_snapshots, entities, sim_tick);
    drop(mirror);

    if let Some(host_time_ms) = host_time_ms {
        if let Ok(mut jitter) = epoch.jitter.lock() {
            jitter.on_publish(sim_tick, host_time_ms, Instant::now());
        } else {
            log::warn!("sim jitter lock poisoned; skip jitter publish");
        }
    }

    crate::sync::epoch_view::clear_hierarchy_collapsed_rows(epoch, &collapse_clear);
    crate::sync::epoch_view::sync_topology_flat_roots(epoch);
    crate::sync::epoch_view::scrub_hierarchy_collapsed(epoch);
    crate::sync::epoch_view::scrub_xray_row(epoch);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::epoch_view::{aligned_row_ids, pack_aligned_gpu_faces};
    use alchemy_shared_sim::ReadinessMask;

    fn pose_at(x: f32) -> KinematicPose {
        KinematicPose {
            x,
            ..Default::default()
        }
    }

    fn ingest(epoch: &EpochViewState, map: &HashMap<u32, KinematicPose>, tick: u64) {
        ingest_applied_world(epoch, map, tick, tick.saturating_mul(33));
    }

    #[test]
    fn consecutive_ingest_keeps_prev_curr_distinct() {
        let epoch = EpochViewState::new();
        let mut map = HashMap::new();
        map.insert(1, pose_at(0.0));
        ingest(&epoch, &map, 1);
        map.insert(1, pose_at(5.0));
        ingest(&epoch, &map, 2);

        let faces = epoch.snapshots.load_pair();
        assert!(faces.published_at_ns > 0);
        let row = epoch.mirror.lock().unwrap().row_for(1).unwrap().row_id as usize;
        assert_eq!(faces.prev.world_transforms[row].position[0], 0.0);
        assert_eq!(faces.curr.world_transforms[row].position[0], 5.0);
        assert_eq!(faces.curr.world_transforms[row].inv_mass, 0.0);
        assert!(!faces.curr.readiness[row].contains(ReadinessMask::DYNAMIC));
        let arena_faces = epoch.arena_snapshots.load_pair();
        assert_eq!(arena_faces.epoch, 2);
        assert_eq!(arena_faces.prev.pos(row as u32)[0], 0.0);
        assert_eq!(arena_faces.published.pos(row as u32)[0], 5.0);
        assert!(epoch.jitter.lock().unwrap().has_pair());
    }

    #[test]
    fn replace_clears_absent_entity_from_published_curr() {
        let epoch = EpochViewState::new();
        let mut map = HashMap::new();
        map.insert(1, pose_at(1.0));
        map.insert(2, pose_at(2.0));
        ingest(&epoch, &map, 1);

        map.remove(&1);
        ingest(&epoch, &map, 2);

        let curr = epoch.snapshots.load_curr();
        let mirror = epoch.mirror.lock().unwrap();
        assert!(mirror.row_for(1).is_none());
        let row2 = mirror.row_for(2).unwrap().row_id as usize;
        assert_eq!(curr.world_transforms[row2].position[0], 2.0);
        let active: Vec<u32> = curr.iter_active_rows().collect();
        assert_eq!(active, vec![row2 as u32]);
    }

    #[test]
    fn remove_tombs_and_drops_map_entry() {
        let epoch = EpochViewState::new();
        let mut map = HashMap::new();
        map.insert(7, pose_at(3.0));
        ingest(&epoch, &map, 1);
        let row = epoch.mirror.lock().unwrap().row_for(7).unwrap().row_id;

        map.clear();
        ingest(&epoch, &map, 2);

        let curr = epoch.snapshots.load_curr();
        assert!(epoch.mirror.lock().unwrap().row_for(7).is_none());
        assert!(curr.readiness[row as usize].contains(ReadinessMask::TOMBSTONE));
        assert_eq!(curr.iter_active_rows().count(), 0);
    }

    #[test]
    fn ingest_clears_hierarchy_collapse_on_tombstone_and_freelist_alloc() {
        let epoch = EpochViewState::new();
        let mut map = HashMap::new();
        map.insert(1, pose_at(1.0));
        ingest(&epoch, &map, 1);
        let row = epoch.mirror.lock().unwrap().row_for(1).unwrap().row_id;
        epoch.hierarchy_collapsed.lock().unwrap().insert(row);

        map.clear();
        ingest(&epoch, &map, 2);
        assert!(
            !epoch.hierarchy_collapsed.lock().unwrap().contains(&row),
            "tombstone ingest must clear collapse via ingest_applied_world wiring"
        );

        // Stale bit left on the freelist id (would be wrong if only live-scrub ran after reuse).
        epoch.hierarchy_collapsed.lock().unwrap().insert(row);
        map.insert(2, pose_at(2.0));
        ingest(&epoch, &map, 3);
        let row2 = epoch.mirror.lock().unwrap().row_for(2).unwrap().row_id;
        assert_eq!(row2, row, "expect freelist reuse of row_id");
        assert!(
            !epoch.hierarchy_collapsed.lock().unwrap().contains(&row2),
            "freelist alloc ingest must clear collapse on the reused row_id"
        );
    }

    #[test]
    fn freelist_reuse_pack_does_not_lerp_ghost_pose() {
        let epoch = EpochViewState::new();
        let mut map = HashMap::new();
        map.insert(1, pose_at(9.0));
        ingest(&epoch, &map, 1);
        let row_old = epoch.mirror.lock().unwrap().row_for(1).unwrap();

        map.clear();
        ingest(&epoch, &map, 2);
        map.insert(2, pose_at(1.0));
        ingest(&epoch, &map, 3);
        let row_new = epoch.mirror.lock().unwrap().row_for(2).unwrap();
        assert_eq!(row_new.row_id, row_old.row_id, "expect freelist reuse");
        assert_ne!(row_new.generation, row_old.generation);

        let faces = epoch.snapshots.load_pair();
        let ids = aligned_row_ids(&faces.prev, &faces.curr, false);
        let (p, c) = pack_aligned_gpu_faces(&faces.prev, &faces.curr, &ids);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].pos[0], 1.0);
        assert_eq!(
            p[0].pos[0], 1.0,
            "ABA reuse must not α-lerp from tombstoned ghost 9.0"
        );
    }

    /// x00c7: mid-band / prune must update TRS without collapsing near jitter α.
    #[test]
    fn mid_band_pose_ingest_does_not_advance_jitter() {
        let epoch = EpochViewState::new();
        let mut map = HashMap::new();
        map.insert(1, pose_at(0.0));
        ingest_applied_world(&epoch, &map, 10, 1000);
        map.insert(1, pose_at(1.0));
        ingest_applied_world(&epoch, &map, 11, 1033);

        {
            let j = epoch.jitter.lock().unwrap();
            assert!(j.has_pair());
            assert_eq!(j.prev_host_time_ms, 1000);
            assert_eq!(j.curr_host_time_ms, 1033);
            assert_eq!(j.curr_sim_tick, 11);
        }

        // Same-tick multi-LodCell style: pose-only ingests must not call on_publish.
        // (Full ingest with host_time_ms=1033 twice would set prev==curr → α=1.0 always.)
        map.insert(2, pose_at(192.0));
        ingest_applied_world_poses(&epoch, &map, 11);
        map.insert(3, pose_at(384.0));
        ingest_applied_world_poses(&epoch, &map, 11);

        {
            let j = epoch.jitter.lock().unwrap();
            assert_eq!(j.prev_host_time_ms, 1000);
            assert_eq!(j.curr_host_time_ms, 1033);
            assert_eq!(j.curr_sim_tick, 11);
            assert_ne!(
                j.prev_host_time_ms, j.curr_host_time_ms,
                "mid-band must not collapse near host-time span"
            );
        }

        let faces = epoch.snapshots.load_pair();
        let row2 = epoch.mirror.lock().unwrap().row_for(2).unwrap().row_id as usize;
        assert_eq!(faces.curr.world_transforms[row2].position[0], 192.0);
    }

    #[test]
    fn interp_alpha_clamps_to_unit_interval() {
        let t0 = Instant::now();
        assert!((epoch_interp_alpha(None, t0) - 1.0).abs() < f32::EPSILON);
        assert!((epoch_interp_alpha(Some(t0), t0) - 0.0).abs() < 1e-5);
        let later = t0 + EPOCH_FRAME_PERIOD + EPOCH_FRAME_PERIOD;
        assert!((epoch_interp_alpha(Some(t0), later) - 1.0).abs() < 1e-5);
    }
}
