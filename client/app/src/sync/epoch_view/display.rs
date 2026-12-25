//! Display-frame freeze, double-buffered pose snapshot, and [`EpochViewState`].

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use alchemy_shared_sim::bridge::{
    ArenaPublishedFaces, ArenaSnapshotPair, EpochFaces, EpochSnapshotPair,
};
use alchemy_shared_sim::sim_arena::SimFace;
use alchemy_shared_sim::spatial::SceneBounds;
use alchemy_shared_sim::tape::{EpochSheet, ReadinessMask};
use alchemy_shared_sim::topology::FlatTopology;

use super::gpu::{
    aligned_row_ids_into, lerp_gpu_rows, pack_aligned_gpu_faces_from_arena_into, GpuEpochRow,
};
use crate::sync::epoch_mirror::EpochFrameMirror;
use crate::sync::sim_jitter::SimJitterState;

/// One display-frame freeze: same faces + α + packed rows + dense entity pose lookup.
///
/// Grab / GPU upload / coin color must all read this — not a fresh `Instant::now()`.
/// Shared as [`Arc`] so readers (per-mesh coin color, Grab list, sync) cheaply clone the pointer.
/// Buffers are recycled in-place across frames via [`EpochViewState`] double-buffering (S17).
#[derive(Debug)]
pub struct DisplayFrame {
    pub faces: Arc<EpochFaces>,
    pub arena_faces: Arc<ArenaPublishedFaces>,
    pub alpha: f32,
    pub prev_rows: Vec<GpuEpochRow>,
    pub curr_rows: Vec<GpuEpochRow>,
    /// CPU-interpolated rows aligned 1:1 with `curr_rows`.
    pub lerped_rows: Vec<GpuEpochRow>,
    /// Sorted `(entity_id, packed_row_index)` dense lookup table (replaces per-frame `HashMap`).
    pose_index: Vec<(u32, u32)>,
}

impl DisplayFrame {
    /// Look up the lerped pose for `entity_id` via binary search on the dense sorted table.
    #[inline]
    pub fn pose_for_entity(&self, entity_id: u32) -> Option<&GpuEpochRow> {
        let idx = self
            .pose_index
            .binary_search_by_key(&entity_id, |&(eid, _)| eid)
            .ok()?;
        let row_idx = self.pose_index[idx].1 as usize;
        self.lerped_rows.get(row_idx)
    }
}

/// Populate `frame` in place from `faces` + `alpha`, reusing all internal `Vec` capacities.
///
/// Returns the number of internal buffers whose capacity grew during this call (0 in steady state).
fn fill_display_frame_into(
    frame: &mut DisplayFrame,
    faces: Arc<EpochFaces>,
    arena_faces: Arc<ArenaPublishedFaces>,
    alpha: f32,
    scratch_ids: &mut Vec<u32>,
) -> u64 {
    let alpha = alpha.clamp(0.0, 1.0);
    let cap_scratch = scratch_ids.capacity();
    let cap_prev = frame.prev_rows.capacity();
    let cap_curr = frame.curr_rows.capacity();
    let cap_lerped = frame.lerped_rows.capacity();
    let cap_index = frame.pose_index.capacity();

    aligned_row_ids_into(&faces.prev, &faces.curr, false, scratch_ids);
    pack_aligned_gpu_faces_from_arena_into(
        &faces.prev,
        &faces.curr,
        &arena_faces.prev,
        &arena_faces.published,
        scratch_ids,
        &mut frame.prev_rows,
        &mut frame.curr_rows,
    );

    frame.lerped_rows.clear();
    frame.pose_index.clear();
    for (i, (p, c)) in frame
        .prev_rows
        .iter()
        .zip(frame.curr_rows.iter())
        .enumerate()
    {
        let out = lerp_gpu_rows(p, c, alpha);
        frame.lerped_rows.push(out);
        if let Some(&eid) = faces.curr.owner_scope.get(out.row_id as usize) {
            frame.pose_index.push((eid, i as u32));
        }
    }
    frame.pose_index.sort_unstable();
    // Deterministic last-write-wins deduplication if multiple rows share an `entity_id`
    // (matches prior `HashMap::insert` semantics).
    if frame.pose_index.len() > 1 {
        let mut write = 0usize;
        for read in 1..frame.pose_index.len() {
            if frame.pose_index[read].0 == frame.pose_index[write].0 {
                frame.pose_index[write] = frame.pose_index[read];
            } else {
                write += 1;
                frame.pose_index[write] = frame.pose_index[read];
            }
        }
        frame.pose_index.truncate(write + 1);
    }
    frame.faces = faces;
    frame.arena_faces = arena_faces;
    frame.alpha = alpha;

    let mut reallocs = 0u64;
    if scratch_ids.capacity() > cap_scratch {
        reallocs += 1;
    }
    if frame.prev_rows.capacity() > cap_prev {
        reallocs += 1;
    }
    if frame.curr_rows.capacity() > cap_curr {
        reallocs += 1;
    }
    if frame.lerped_rows.capacity() > cap_lerped {
        reallocs += 1;
    }
    if frame.pose_index.capacity() > cap_index {
        reallocs += 1;
    }
    reallocs
}

fn empty_arena_faces() -> Arc<ArenaPublishedFaces> {
    Arc::new(ArenaPublishedFaces {
        prev: Arc::new(SimFace::default()),
        published: Arc::new(SimFace::default()),
        epoch: 0,
        published_at_ns: 0,
    })
}

/// Build a display-frame snap from one `load_pair` + explicit α (testable pure helper).
pub fn build_display_frame_with_alpha(faces: Arc<EpochFaces>, alpha: f32) -> Arc<DisplayFrame> {
    build_display_frame_with_arena_alpha(faces, empty_arena_faces(), alpha)
}

fn build_display_frame_with_arena_alpha(
    faces: Arc<EpochFaces>,
    arena_faces: Arc<ArenaPublishedFaces>,
    alpha: f32,
) -> Arc<DisplayFrame> {
    let mut frame = DisplayFrame {
        faces: Arc::clone(&faces),
        arena_faces: Arc::clone(&arena_faces),
        alpha: 0.0,
        prev_rows: Vec::new(),
        curr_rows: Vec::new(),
        lerped_rows: Vec::new(),
        pose_index: Vec::new(),
    };
    let mut scratch_ids = Vec::new();
    let _ = fill_display_frame_into(&mut frame, faces, arena_faces, alpha, &mut scratch_ids);
    Arc::new(frame)
}

/// Build a display-frame snap; α from wall-clock publish time (legacy / cold jitter).
#[cfg_attr(not(test), allow(dead_code))]
pub fn build_display_frame(faces: Arc<EpochFaces>, now: Instant) -> Arc<DisplayFrame> {
    let alpha = crate::sync::epoch_mirror::epoch_interp_alpha(
        crate::sync::epoch_mirror::published_instant(faces.published_at_ns),
        now,
    );
    build_display_frame_with_alpha(faces, alpha)
}

/// Double-buffered [`DisplayFrame`] pair protected by a single mutex (S17).
#[derive(Default)]
struct DisplayFrameSlots {
    current: Option<Arc<DisplayFrame>>,
    recycle: Option<Arc<DisplayFrame>>,
}

/// Owns lock-free snapshots + topology for Hierarchy / X-Ray.
pub struct EpochViewState {
    pub snapshots: Arc<EpochSnapshotPair>,
    /// Lock-free `SimArena` Prev/Published face pair (s-1122 Ring3 pose SSoT).
    pub arena_snapshots: Arc<ArenaSnapshotPair>,
    pub topology: Mutex<FlatTopology>,
    /// Selected row for X-Ray (`u32::MAX` = none).
    pub xray_row: AtomicU32,
    pub scene_bounds: Mutex<SceneBounds>,
    /// Frame → `SimArena` + tape kinematic mirror (x0090 / s-1122).
    pub mirror: Mutex<EpochFrameMirror>,
    /// `sim_tick` / `host_time_ms` jitter clock (x00aa).
    pub jitter: Mutex<SimJitterState>,
    /// Frozen display faces/α/poses + recycled double-buffer slot (x0091 / S17).
    display_frame: Mutex<DisplayFrameSlots>,
    /// Reusable scratch buffer for [`aligned_row_ids_into`] (S17).
    scratch_row_ids: Mutex<Vec<u32>>,
    /// Total buffer capacity growths observed inside `begin_display_frame` (S17 telemetry/DoD).
    display_frame_realloc_count: AtomicU64,
    /// Hierarchy collapse set. Ingest clears tombstoned + freshly allocated row ids
    /// (freelist reuse); [`super::scrub_hierarchy_collapsed`] also drops non-live ids.
    pub hierarchy_collapsed: Mutex<HashSet<u32>>,
}

impl EpochViewState {
    pub fn new() -> Self {
        Self {
            snapshots: Arc::new(EpochSnapshotPair::new(
                EpochSheet::default(),
                EpochSheet::default(),
            )),
            arena_snapshots: Arc::new(ArenaSnapshotPair::new(
                SimFace::default(),
                SimFace::default(),
                0,
            )),
            topology: Mutex::new(FlatTopology::default()),
            xray_row: AtomicU32::new(u32::MAX),
            scene_bounds: Mutex::new(SceneBounds::default()),
            mirror: Mutex::new(EpochFrameMirror::default()),
            jitter: Mutex::new(SimJitterState::default()),
            display_frame: Mutex::new(DisplayFrameSlots::default()),
            scratch_row_ids: Mutex::new(Vec::new()),
            display_frame_realloc_count: AtomicU64::new(0),
            hierarchy_collapsed: Mutex::new(HashSet::new()),
        }
    }

    /// Total internal buffer reallocations observed in [`Self::begin_display_frame`] (S17).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn display_frame_realloc_count(&self) -> u64 {
        self.display_frame_realloc_count.load(Ordering::Relaxed)
    }

    /// Prefer sim-tick jitter α when a publish pair exists; else wall-clock Frame period.
    pub fn display_alpha(&self, faces: &EpochFaces, now: Instant) -> f32 {
        if let Ok(j) = self.jitter.lock() {
            if let Some(a) = j.alpha_at(now) {
                return a;
            }
        }
        crate::sync::epoch_mirror::epoch_interp_alpha(
            crate::sync::epoch_mirror::published_instant(faces.published_at_ns),
            now,
        )
    }

    /// Freeze Prev/Curr + α + pose cache for this display frame (call once at frame start).
    ///
    /// Reuses a recycled `Arc<DisplayFrame>` in-place via [`Arc::get_mut`] when uniquely
    /// owned so steady-state frames incur zero heap allocations (S17).
    pub fn begin_display_frame(&self, now: Instant) {
        // Lock-free pair load with generation consistency check (`published_at_ns` is written
        // identically to both pairs on every ingest; retry briefly if a publish landed between).
        let mut faces = self.snapshots.load_pair();
        let mut arena_faces = self.arena_snapshots.load_pair();
        for _ in 0..4 {
            if faces.published_at_ns == arena_faces.published_at_ns
                || faces.published_at_ns == 0
                || arena_faces.published_at_ns == 0
            {
                break;
            }
            faces = self.snapshots.load_pair();
            arena_faces = self.arena_snapshots.load_pair();
        }
        let alpha = self.display_alpha(&faces, now);

        let recycled = self
            .display_frame
            .lock()
            .ok()
            .and_then(|mut slots| slots.recycle.take());
        let mut frame_arc = match recycled {
            Some(mut arc) => {
                if Arc::get_mut(&mut arc).is_some() {
                    arc
                } else {
                    Arc::new(DisplayFrame {
                        faces: Arc::clone(&faces),
                        arena_faces: Arc::clone(&arena_faces),
                        alpha: 0.0,
                        prev_rows: Vec::new(),
                        curr_rows: Vec::new(),
                        lerped_rows: Vec::new(),
                        pose_index: Vec::new(),
                    })
                }
            }
            None => Arc::new(DisplayFrame {
                faces: Arc::clone(&faces),
                arena_faces: Arc::clone(&arena_faces),
                alpha: 0.0,
                prev_rows: Vec::new(),
                curr_rows: Vec::new(),
                lerped_rows: Vec::new(),
                pose_index: Vec::new(),
            }),
        };

        let frame_mut = Arc::get_mut(&mut frame_arc).expect("fresh or uniquely owned DisplayFrame");
        let reallocs = if let Ok(mut scratch) = self.scratch_row_ids.lock() {
            fill_display_frame_into(frame_mut, faces, arena_faces, alpha, &mut scratch)
        } else {
            let mut scratch = Vec::new();
            fill_display_frame_into(frame_mut, faces, arena_faces, alpha, &mut scratch)
        };
        if reallocs > 0 {
            self.display_frame_realloc_count
                .fetch_add(reallocs, Ordering::Relaxed);
        }

        if let Ok(mut slots) = self.display_frame.lock() {
            let prev_frame = slots.current.replace(frame_arc);
            if let Some(old) = prev_frame {
                slots.recycle = Some(old);
            }
        }
    }

    /// Keep existing freeze; if none, begin with `now` (sync / mid-frame Grab fallback).
    ///
    /// Non-Redraw input that calls Grab reuses the **last painted** freeze — aligned to
    /// what the user still sees until the next `begin_display_frame` on Redraw/XR frame.
    pub fn ensure_display_frame(&self, now: Instant) {
        let _ = self.with_display_frame(now, |_| ());
    }

    /// Ensure freeze, then run `f` under a single Mutex hold.
    pub fn with_display_frame<R>(
        &self,
        now: Instant,
        f: impl FnOnce(&DisplayFrame) -> R,
    ) -> Option<R> {
        // α before display_frame lock (lock order: jitter → display_frame).
        let needs_build = self
            .display_frame
            .lock()
            .ok()
            .map(|s| s.current.is_none())
            .unwrap_or(true);
        if needs_build {
            let faces = self.snapshots.load_pair();
            let arena_faces = self.arena_snapshots.load_pair();
            let alpha = self.display_alpha(&faces, now);
            let frame = build_display_frame_with_arena_alpha(faces, arena_faces, alpha);
            if let Ok(mut slot) = self.display_frame.lock() {
                if slot.current.is_none() {
                    slot.current = Some(frame);
                }
            }
        }
        let slot = self.display_frame.lock().ok()?;
        Some(f(slot.current.as_ref()?))
    }

    /// Cheap [`Arc`] clone of the frozen frame (ensure + clone under one lock).
    pub fn display_frame_snapshot(&self) -> Option<Arc<DisplayFrame>> {
        let needs_build = self
            .display_frame
            .lock()
            .ok()
            .map(|s| s.current.is_none())
            .unwrap_or(true);
        if needs_build {
            let now = Instant::now();
            let faces = self.snapshots.load_pair();
            let arena_faces = self.arena_snapshots.load_pair();
            let alpha = self.display_alpha(&faces, now);
            let frame = build_display_frame_with_arena_alpha(faces, arena_faces, alpha);
            if let Ok(mut slot) = self.display_frame.lock() {
                if slot.current.is_none() {
                    slot.current = Some(frame);
                }
            }
        }
        self.display_frame
            .lock()
            .ok()
            .and_then(|slot| slot.current.as_ref().map(Arc::clone))
    }

    pub fn set_xray_row(&self, row: Option<u32>) {
        self.xray_row
            .store(row.unwrap_or(u32::MAX), Ordering::Relaxed);
    }

    pub fn xray_row(&self) -> Option<u32> {
        let v = self.xray_row.load(Ordering::Relaxed);
        if v == u32::MAX {
            None
        } else {
            Some(v)
        }
    }
}

impl Default for EpochViewState {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn row_is_live(sheet: &EpochSheet, row: u32) -> bool {
    let idx = row as usize;
    idx < sheet.readiness.len() && !sheet.readiness[idx].contains(ReadinessMask::TOMBSTONE)
}
