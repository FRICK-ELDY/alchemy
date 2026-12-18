//! Ring 3 epoch view — GPU interpolate, Hierarchy virtual scroll, Tape X-Ray.
//!
//! Guarantees: GPU path is appearance-only (no readback); Hierarchy walks
//! `euler_order` with O(1) collapse skips (x0094 Settings mount); X-Ray formats ReadinessMask / Prev /
//! Curr / depth / Morton for the selected `row_id`; SceneGpu binds interpolate
//! buffers from published faces (x0090) and draws mesh/box TRS from `out`
//! storage (x0091; full active pack).
//! Display α / PrevCurr / CPU pose cache are frozen once per display frame
//! ([`EpochViewState::begin_display_frame`]); Grab/GPU/color/eye share that snap (x0092).
//! Non-guarantees: WorldRoot Lens sync / Tear-Off; color on tape; topology-driven draw; TPS/Live camera.
//! Spatial Hierarchy/Inspector personal panels: see `spatial_lens` (x00ba–x00bd).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use alchemy_shared_sim::bridge::{EpochFaces, EpochSnapshotPair};
use alchemy_shared_sim::spatial::{morton_code30, SceneBounds};
use alchemy_shared_sim::tape::{EpochSheet, ReadinessMask, WorldTransformf64};
use alchemy_shared_sim::topology::FlatTopology;
use bytemuck::{Pod, Zeroable};

use crate::sync::epoch_mirror::EpochFrameMirror;
use crate::sync::mvcc_mirror::MvccFrameMirror;
use crate::sync::sim_jitter::SimJitterState;

/// GPU-side packed transform (f32) for storage-buffer interpolate — no CPU readback.
///
/// `teleport != 0` → skip Prev→Curr lerp (x00eb; sheet [`WorldTransformf64::FLAG_TELEPORT`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct GpuEpochRow {
    pub pos: [f32; 3],
    /// Non-zero: snap to Curr (maps `FLAG_TELEPORT`). Cleared on interpolate out.
    pub teleport: f32,
    pub rot: [f32; 4],
    pub scale: [f32; 3],
    pub row_id: u32,
}

impl GpuEpochRow {
    pub fn from_world(row_id: u32, xf: &WorldTransformf64) -> Self {
        Self {
            pos: [
                xf.position[0] as f32,
                xf.position[1] as f32,
                xf.position[2] as f32,
            ],
            teleport: if xf.is_teleport() { 1.0 } else { 0.0 },
            rot: xf.rotation,
            scale: xf.scale,
            row_id,
        }
    }
}

/// WGSL: appearance-only Prev/Curr lerp. Never writes back to CPU.
pub const INTERPOLATE_WGSL: &str = r#"
struct EpochRow {
    pos: vec3<f32>,
    teleport: f32,
    rot: vec4<f32>,
    scale: vec3<f32>,
    row_id: u32,
};

struct Params {
    alpha: f32,
    row_count: u32,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<storage, read> prev_rows: array<EpochRow>;
@group(0) @binding(1) var<storage, read> curr_rows: array<EpochRow>;
@group(0) @binding(2) var<storage, read_write> out_rows: array<EpochRow>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(64)
fn interpolate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= params.row_count) { return; }
    let a = params.alpha;
    let p = prev_rows[i];
    let c = curr_rows[i];
    var o: EpochRow;
    o.row_id = c.row_id;
    o.teleport = 0.0;
    // x00eb: Curr teleport → snap to Curr (Ring3 Published face; skip Lerp/Slerp).
    if (c.teleport != 0.0) {
        o.pos = c.pos;
        o.rot = c.rot;
        o.scale = c.scale;
        out_rows[i] = o;
        return;
    }
    o.pos = mix(p.pos, c.pos, a);
    // Hemisphere-aware nlerp: flip prev quat if dot < 0 so we take the short arc.
    var pr = p.rot;
    if (dot(pr, c.rot) < 0.0) {
        pr = -pr;
    }
    o.rot = normalize(mix(pr, c.rot, a));
    // Match CPU twin [`lerp_gpu_rows`]: near-zero scale → identity before consumers.
    var sc = mix(p.scale, c.scale, a);
    if (dot(sc, sc) < 1e-12) {
        sc = vec3<f32>(1.0, 1.0, 1.0);
    }
    o.scale = sc;
    out_rows[i] = o;
}
"#;

/// One display-frame freeze: same faces + α + packed rows + dense entity pose lookup.
///
/// Grab / GPU upload / coin color must all read this — not a fresh `Instant::now()`.
/// Shared as [`Arc`] so readers (per-mesh coin color, Grab list, sync) cheaply clone the pointer.
/// Buffers are recycled in-place across frames via [`EpochViewState`] double-buffering (S17).
#[derive(Debug)]
pub struct DisplayFrame {
    pub faces: Arc<EpochFaces>,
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
    pack_aligned_gpu_faces_into(
        &faces.prev,
        &faces.curr,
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

/// Build a display-frame snap from one `load_pair` + explicit α (testable pure helper).
pub fn build_display_frame_with_alpha(faces: Arc<EpochFaces>, alpha: f32) -> Arc<DisplayFrame> {
    let mut frame = DisplayFrame {
        faces: Arc::clone(&faces),
        alpha: 0.0,
        prev_rows: Vec::new(),
        curr_rows: Vec::new(),
        lerped_rows: Vec::new(),
        pose_index: Vec::new(),
    };
    let mut scratch_ids = Vec::new();
    let _ = fill_display_frame_into(&mut frame, faces, alpha, &mut scratch_ids);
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
    pub topology: Mutex<FlatTopology>,
    /// Selected row for X-Ray (`u32::MAX` = none).
    pub xray_row: AtomicU32,
    pub scene_bounds: Mutex<SceneBounds>,
    /// Frame → tape kinematic mirror (x0090).
    pub mirror: Mutex<EpochFrameMirror>,
    /// Frame → MVCC tip page publish pair (x00aa; coexists with Epoch draw).
    pub mvcc: Mutex<MvccFrameMirror>,
    /// `sim_tick` / `host_time_ms` jitter clock (x00aa).
    pub jitter: Mutex<SimJitterState>,
    /// Frozen display faces/α/poses + recycled double-buffer slot (x0091 / S17).
    display_frame: Mutex<DisplayFrameSlots>,
    /// Reusable scratch buffer for [`aligned_row_ids_into`] (S17).
    scratch_row_ids: Mutex<Vec<u32>>,
    /// Total buffer capacity growths observed inside `begin_display_frame` (S17 telemetry/DoD).
    display_frame_realloc_count: AtomicU64,
    /// Hierarchy collapse set. Ingest clears tombstoned + freshly allocated row ids
    /// (freelist reuse); [`scrub_hierarchy_collapsed`] also drops non-live ids.
    pub hierarchy_collapsed: Mutex<HashSet<u32>>,
}

impl EpochViewState {
    pub fn new() -> Self {
        Self {
            snapshots: Arc::new(EpochSnapshotPair::new(
                EpochSheet::default(),
                EpochSheet::default(),
            )),
            topology: Mutex::new(FlatTopology::default()),
            xray_row: AtomicU32::new(u32::MAX),
            scene_bounds: Mutex::new(SceneBounds::default()),
            mirror: Mutex::new(EpochFrameMirror::default()),
            mvcc: Mutex::new(MvccFrameMirror::new()),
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
        let faces = self.snapshots.load_pair();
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
                alpha: 0.0,
                prev_rows: Vec::new(),
                curr_rows: Vec::new(),
                lerped_rows: Vec::new(),
                pose_index: Vec::new(),
            }),
        };

        let frame_mut = Arc::get_mut(&mut frame_arc).expect("fresh or uniquely owned DisplayFrame");
        let reallocs = if let Ok(mut scratch) = self.scratch_row_ids.lock() {
            fill_display_frame_into(frame_mut, faces, alpha, &mut scratch)
        } else {
            let mut scratch = Vec::new();
            fill_display_frame_into(frame_mut, faces, alpha, &mut scratch)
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
            let alpha = self.display_alpha(&faces, now);
            let frame = build_display_frame_with_alpha(faces, alpha);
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
            let alpha = self.display_alpha(&faces, now);
            let frame = build_display_frame_with_alpha(faces, alpha);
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

fn row_is_live(sheet: &EpochSheet, row: u32) -> bool {
    let idx = row as usize;
    idx < sheet.readiness.len() && !sheet.readiness[idx].contains(ReadinessMask::TOMBSTONE)
}

/// Sentinel pack index: vertex shader uses `model_override` instead of `epoch_out`.
pub const PACK_INDEX_MODEL_OVERRIDE: u32 = u32::MAX;

/// Populate `out` in place with the sorted `row_id` list shared by Prev/Curr packs (S17).
///
/// Reuses `out`'s allocation (no `BTreeSet` heap churn). Tombstoned rows are dropped.
pub fn aligned_row_ids_into(
    prev: &EpochSheet,
    curr: &EpochSheet,
    dirty_only: bool,
    out: &mut Vec<u32>,
) {
    out.clear();
    if dirty_only {
        out.extend(prev.iter_dirty_rows().filter(|&r| row_is_live(curr, r)));
        out.extend(curr.iter_dirty_rows().filter(|&r| row_is_live(curr, r)));
    } else {
        out.extend(prev.iter_active_rows().filter(|&r| row_is_live(curr, r)));
        out.extend(curr.iter_active_rows().filter(|&r| row_is_live(curr, r)));
    }
    out.sort_unstable();
    out.dedup();
}

/// Sorted `row_id` list shared by Prev/Curr packs so GPU index `i` is the same entity.
///
/// `dirty_only`: union of both sheets' dirty bits (still one aligned id list).
/// Tombstoned rows are dropped. **Draw path (x0091) uses full active** (`dirty_only=false`).
pub fn aligned_row_ids(prev: &EpochSheet, curr: &EpochSheet, dirty_only: bool) -> Vec<u32> {
    let mut ids = Vec::new();
    aligned_row_ids_into(prev, curr, dirty_only, &mut ids);
    ids
}

/// Pack Prev/Curr faces in place into `prev_rows` / `curr_rows` (reusing allocations · S17).
pub fn pack_aligned_gpu_faces_into(
    prev: &EpochSheet,
    curr: &EpochSheet,
    row_ids: &[u32],
    prev_rows: &mut Vec<GpuEpochRow>,
    curr_rows: &mut Vec<GpuEpochRow>,
) {
    prev_rows.clear();
    curr_rows.clear();
    for &row in row_ids {
        if !row_is_live(curr, row) {
            continue;
        }
        let ci = row as usize;
        let cxf = curr.world_transforms[ci];
        let curr_gen = curr.generation(row);
        let prev_usable = row_is_live(prev, row)
            && prev.generation(row) == curr_gen
            && (row as usize) < prev.world_transforms.len();
        let pxf = if prev_usable {
            prev.world_transforms[row as usize]
        } else {
            // Spawn / freelist reuse / tomb→live: hold at Curr (α-lerp no-op).
            cxf
        };
        prev_rows.push(GpuEpochRow::from_world(row, &pxf));
        curr_rows.push(GpuEpochRow::from_world(row, &cxf));
    }
}

/// Pack Prev/Curr faces with identical `row_id` order (index-aligned for WGSL mix).
/// Skips ids that are TOMBSTONE on Curr.
///
/// ABA / freelist reuse: if Prev is missing, TOMBSTONE, or generation ≠ Curr,
/// Prev sample is copied from Curr (no ghost→new entity lerp). Matches x008e
/// Prev/Curr ABA contract.
pub fn pack_aligned_gpu_faces(
    prev: &EpochSheet,
    curr: &EpochSheet,
    row_ids: &[u32],
) -> (Vec<GpuEpochRow>, Vec<GpuEpochRow>) {
    let mut prev_rows = Vec::with_capacity(row_ids.len());
    let mut curr_rows = Vec::with_capacity(row_ids.len());
    pack_aligned_gpu_faces_into(prev, curr, row_ids, &mut prev_rows, &mut curr_rows);
    (prev_rows, curr_rows)
}

/// Single-sheet pack (debug / non-lerp). Prefer [`pack_aligned_gpu_faces`] for interpolate.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "unit-tested API; SceneGpu uses aligned faces")
)]
pub fn pack_gpu_rows(sheet: &EpochSheet, dirty_only: bool) -> Vec<GpuEpochRow> {
    let ids = aligned_row_ids(sheet, sheet, dirty_only);
    let (rows, _) = pack_aligned_gpu_faces(sheet, sheet, &ids);
    rows
}

/// Fill `out` in place (reuse allocation) from **packed** Curr face + `owner_scope`.
///
/// Pass rows from [`pack_aligned_gpu_faces`] only — raw `row_ids` that still contain
/// non-live entries would desync indices if enumerated directly.
pub fn fill_entity_pack_index(
    out: &mut HashMap<u32, u32>,
    curr: &EpochSheet,
    packed: &[GpuEpochRow],
) {
    out.clear();
    for (i, row) in packed.iter().enumerate() {
        let idx = row.row_id as usize;
        if let Some(&entity_id) = curr.owner_scope.get(idx) {
            out.insert(entity_id, i as u32);
        }
    }
}

/// CPU twin of [`INTERPOLATE_WGSL`] (hemisphere-aware nlerp). No GPU readback.
///
/// Curr `teleport != 0` → snap to Curr (x00eb; skip ghosting across Spawn/Reparent/warp).
pub fn lerp_gpu_rows(prev: &GpuEpochRow, curr: &GpuEpochRow, alpha: f32) -> GpuEpochRow {
    if curr.teleport != 0.0 {
        return GpuEpochRow {
            pos: curr.pos,
            teleport: 0.0,
            rot: curr.rot,
            scale: curr.scale,
            row_id: curr.row_id,
        };
    }
    let a = alpha.clamp(0.0, 1.0);
    let mut pr = prev.rot;
    let cr = curr.rot;
    let dot = pr[0] * cr[0] + pr[1] * cr[1] + pr[2] * cr[2] + pr[3] * cr[3];
    if dot < 0.0 {
        pr = [-pr[0], -pr[1], -pr[2], -pr[3]];
    }
    let mut rot = [
        pr[0] + (cr[0] - pr[0]) * a,
        pr[1] + (cr[1] - pr[1]) * a,
        pr[2] + (cr[2] - pr[2]) * a,
        pr[3] + (cr[3] - pr[3]) * a,
    ];
    let len = (rot[0] * rot[0] + rot[1] * rot[1] + rot[2] * rot[2] + rot[3] * rot[3]).sqrt();
    if len > 1e-12 {
        rot = [rot[0] / len, rot[1] / len, rot[2] / len, rot[3] / len];
    } else {
        rot = [0.0, 0.0, 0.0, 1.0];
    }
    let mut scale = [
        prev.scale[0] + (curr.scale[0] - prev.scale[0]) * a,
        prev.scale[1] + (curr.scale[1] - prev.scale[1]) * a,
        prev.scale[2] + (curr.scale[2] - prev.scale[2]) * a,
    ];
    if scale[0] * scale[0] + scale[1] * scale[1] + scale[2] * scale[2] < 1e-12 {
        scale = [1.0, 1.0, 1.0];
    }
    GpuEpochRow {
        pos: [
            prev.pos[0] + (curr.pos[0] - prev.pos[0]) * a,
            prev.pos[1] + (curr.pos[1] - prev.pos[1]) * a,
            prev.pos[2] + (curr.pos[2] - prev.pos[2]) * a,
        ],
        teleport: 0.0,
        rot,
        scale,
        row_id: curr.row_id,
    }
}

/// Create / rewrite storage buffers for Prev/Curr/Out (appearance path only).
pub struct EpochGpuBuffers {
    pub prev: wgpu::Buffer,
    pub curr: wgpu::Buffer,
    pub out: wgpu::Buffer,
    pub params: wgpu::Buffer,
    pub capacity: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InterpParams {
    alpha: f32,
    row_count: u32,
    _pad: [f32; 2],
}

impl EpochGpuBuffers {
    pub fn new(device: &wgpu::Device, capacity: u32) -> Self {
        let size = (capacity as u64) * std::mem::size_of::<GpuEpochRow>() as u64;
        let storage = |label: &str, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(std::mem::size_of::<GpuEpochRow>() as u64),
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            prev: storage(
                "epoch_prev",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            curr: storage(
                "epoch_curr",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            // STORAGE: compute write + vertex read (x0091). VERTEX kept for future MDI.
            out: storage(
                "epoch_out",
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
            ),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("epoch_interp_params"),
                size: std::mem::size_of::<InterpParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            capacity,
        }
    }

    /// Upload index-aligned Prev/Curr packs from [`pack_aligned_gpu_faces`]. No readback.
    ///
    /// Panics in debug if `prev.len() != curr.len()` (mismatched row correspondence).
    pub fn upload_faces(
        &self,
        queue: &wgpu::Queue,
        prev: &[GpuEpochRow],
        curr: &[GpuEpochRow],
        alpha: f32,
    ) {
        debug_assert_eq!(
            prev.len(),
            curr.len(),
            "Prev/Curr GPU packs must share the same aligned row_id list"
        );
        debug_assert!(
            prev.iter()
                .zip(curr.iter())
                .all(|(p, c)| p.row_id == c.row_id),
            "Prev/Curr GPU packs must match row_id at each index"
        );
        let n = prev.len().min(self.capacity as usize) as u32;
        if n > 0 {
            let end = n as usize;
            queue.write_buffer(&self.prev, 0, bytemuck::cast_slice(&prev[..end]));
            queue.write_buffer(&self.curr, 0, bytemuck::cast_slice(&curr[..end]));
        }
        let params = InterpParams {
            alpha: alpha.clamp(0.0, 1.0),
            row_count: n,
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
    }
}

/// Build compute pipeline for [`INTERPOLATE_WGSL`].
pub fn create_interpolate_pipeline(
    device: &wgpu::Device,
) -> (wgpu::ComputePipeline, wgpu::BindGroupLayout) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("epoch_interpolate"),
        source: wgpu::ShaderSource::Wgsl(INTERPOLATE_WGSL.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("epoch_interp_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("epoch_interp_pl"),
        bind_group_layouts: &[&layout],
        push_constant_ranges: &[],
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("epoch_interpolate_pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("interpolate"),
        compilation_options: Default::default(),
        cache: None,
    });
    (pipeline, layout)
}

pub fn make_interp_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: &EpochGpuBuffers,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("epoch_interp_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffers.prev.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: buffers.curr.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: buffers.out.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: buffers.params.as_entire_binding(),
            },
        ],
    })
}

/// One Hierarchy panel row for System UI (x0094).
///
/// Equality is **structure-only** (layout dirty). Live world pose belongs in
/// Tape X-Ray, not in this row — embedding `{:.2}` coords made `pull_hierarchy`
/// dirty every frame and forced LayoutTree rebuilds on the hot path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchyRowView {
    pub row_id: u32,
    pub depth: u32,
    pub entity_id: u32,
    pub collapsed: bool,
    pub has_children: bool,
}

impl HierarchyRowView {
    /// Stable label for LayoutTree (no per-frame pose). Retained for future Inspector integration.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn label(&self) -> String {
        let mark = if self.has_children {
            if self.collapsed {
                "[+]"
            } else {
                "[-]"
            }
        } else {
            " · "
        };
        let indent = "  ".repeat(self.depth as usize);
        format!("{indent}{mark} row {} eid {}", self.row_id, self.entity_id)
    }
}

/// Rebuild client topology as flat roots matching Curr sheet length (x0094).
/// No-op when length is unchanged (flat parents are the only shape this Slice writes).
pub fn sync_topology_flat_roots(state: &EpochViewState) {
    let n = state.snapshots.load_curr().len();
    let Ok(mut topo) = state.topology.lock() else {
        return;
    };
    if topo.parent_of.len() == n {
        return;
    }
    *topo = FlatTopology::flat_roots(n);
}

/// Drop collapsed ids that are no longer live.
///
/// Freelist reuse is handled separately: ingest clears row ids at **tombstone**
/// and at **alloc** time via [`clear_hierarchy_collapsed_rows`] so a revived
/// `row_id` cannot keep a stale collapse bit.
pub fn scrub_hierarchy_collapsed(state: &EpochViewState) {
    let curr = state.snapshots.load_curr();
    if let Ok(mut collapsed) = state.hierarchy_collapsed.lock() {
        collapsed.retain(|&row| row_is_live(&curr, row));
    }
}

/// Remove specific row ids from the collapse set (tombstone / freelist alloc).
pub fn clear_hierarchy_collapsed_rows(state: &EpochViewState, rows: &[u32]) {
    if rows.is_empty() {
        return;
    }
    if let Ok(mut collapsed) = state.hierarchy_collapsed.lock() {
        for &row in rows {
            collapsed.remove(&row);
        }
    }
}

/// Clear X-Ray selection when the row is no longer live.
pub fn scrub_xray_row(state: &EpochViewState) {
    let Some(row) = state.xray_row() else {
        return;
    };
    if !row_is_live(&state.snapshots.load_curr(), row) {
        state.set_xray_row(None);
    }
}

/// Virtual-scroll Hierarchy: emit only the window slice (O(window + skipped), not full list).
///
/// Production UI uses [`hierarchy_panel_rows`] → [`hierarchy_visible_rows_filtered`];
/// this unfiltered entry stays as the Slice / unit-test contract surface.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "x0094 public walk API; UI uses _filtered")
)]
pub fn hierarchy_visible_rows(
    topo: &FlatTopology,
    collapsed: &HashSet<u32>,
    window_start: usize,
    window_len: usize,
) -> Vec<u32> {
    hierarchy_visible_rows_filtered(topo, collapsed, window_start, window_len, |_| true)
}

/// Same walk as [`hierarchy_visible_rows`], with an include predicate (e.g. skip tombstones).
pub fn hierarchy_visible_rows_filtered(
    topo: &FlatTopology,
    collapsed: &HashSet<u32>,
    window_start: usize,
    window_len: usize,
    mut include: impl FnMut(u32) -> bool,
) -> Vec<u32> {
    if window_len == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(window_len);
    let mut visible_idx = 0usize;
    let mut i = 0usize;
    let order = &topo.euler_order;
    while i < order.len() && out.len() < window_len {
        let row = order[i];
        if !include(row) {
            i += 1;
            continue;
        }
        if visible_idx >= window_start {
            out.push(row);
        }
        visible_idx += 1;
        if collapsed.contains(&row) {
            if let Some(skip) = topo.collapsed_skip_order_index(row) {
                let tin = topo.euler_tin.get(row as usize).copied().unwrap_or(0) as usize;
                let jump = (skip as usize).saturating_sub(tin);
                i = i.saturating_add(jump.max(1));
                continue;
            }
        }
        i += 1;
    }
    out
}

#[allow(dead_code)]
fn row_has_children(topo: &FlatTopology, row: u32) -> bool {
    let idx = row as usize;
    let Some(&tin) = topo.euler_tin.get(idx) else {
        return false;
    };
    let Some(&tout) = topo.euler_tout.get(idx) else {
        return false;
    };
    tout > tin
}

/// Active-only Hierarchy window for Settings (skips tombstones via shared walk).
///
/// Locks `hierarchy_collapsed` then `topology` briefly — no HashSet clone.
#[allow(dead_code)] // P2-2: 未結線 — Lens Hierarchy uses SceneStore flatten
pub fn hierarchy_panel_rows(
    state: &EpochViewState,
    window_start: usize,
    window_len: usize,
) -> Vec<HierarchyRowView> {
    let faces = state.snapshots.load_pair();
    let Ok(collapsed) = state.hierarchy_collapsed.lock() else {
        return Vec::new();
    };
    let Ok(topo) = state.topology.lock() else {
        return Vec::new();
    };
    let ids = hierarchy_visible_rows_filtered(&topo, &collapsed, window_start, window_len, |row| {
        row_is_live(&faces.curr, row)
    });
    ids.into_iter()
        .map(|row| {
            let depth = depth_via_parents(&topo, row);
            let entity_id = faces
                .curr
                .owner_scope
                .get(row as usize)
                .copied()
                .unwrap_or(0);
            HierarchyRowView {
                row_id: row,
                depth,
                entity_id,
                collapsed: collapsed.contains(&row),
                has_children: row_has_children(&topo, row),
            }
        })
        .collect()
}

/// Layout-dirty key for X-Ray (row / mask / depth only — no pose, no morton).
/// Retained for future Inspector integration (removed from Dash Settings in #574).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XrayStructureKey {
    pub row_id: u32,
    pub mask: u64,
    pub depth: u32,
    pub valid: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn xray_structure_key(row_id: u32, curr: &EpochSheet, topo: &FlatTopology) -> XrayStructureKey {
    let idx = row_id as usize;
    if idx >= curr.readiness.len() {
        return XrayStructureKey {
            row_id,
            ..XrayStructureKey::default()
        };
    }
    XrayStructureKey {
        row_id,
        mask: curr.readiness[idx].0,
        depth: depth_via_parents(topo, row_id),
        valid: true,
    }
}

/// Format Bitmask / Tape X-Ray panel text for Inspector (includes live pose + morton).
#[cfg_attr(not(test), allow(dead_code))]
pub fn format_xray_panel(
    row_id: u32,
    prev: &EpochSheet,
    curr: &EpochSheet,
    topo: &FlatTopology,
    bounds: SceneBounds,
) -> String {
    let key = xray_structure_key(row_id, curr, topo);
    if !key.valid {
        return format!("row {row_id}: out of range");
    }
    let idx = row_id as usize;
    let curr_xf = &curr.world_transforms[idx];
    let prev_xf = prev
        .world_transforms
        .get(idx)
        .copied()
        .unwrap_or_else(|| WorldTransformf64::identity_at([0.0, 0.0, 0.0]));
    let center = [
        curr_xf.position[0] as f32,
        curr_xf.position[1] as f32,
        curr_xf.position[2] as f32,
    ];
    let morton = morton_code30(center, bounds);
    format!(
        "X-Ray row {}\n\
         mask {:064b}\n\
         depth {}  morton 0x{morton:08x}\n\
         prev ({:.3},{:.3},{:.3})\n\
         curr ({:.3},{:.3},{:.3})",
        key.row_id,
        key.mask,
        key.depth,
        prev_xf.position[0],
        prev_xf.position[1],
        prev_xf.position[2],
        curr_xf.position[0],
        curr_xf.position[1],
        curr_xf.position[2],
    )
}

fn depth_via_parents(topo: &FlatTopology, row_id: u32) -> u32 {
    let mut depth = 0u32;
    let mut cur = row_id;
    let mut guard = 0usize;
    while let Some(&parent) = topo.parent_of.get(cur as usize) {
        if parent == u32::MAX {
            break;
        }
        cur = parent;
        depth = depth.saturating_add(1);
        guard += 1;
        if guard > topo.parent_of.len() {
            break;
        }
    }
    depth
}

/// If no X-Ray row is selected (or selection is dead), pick the first active Curr row.
#[allow(dead_code)] // retained for future Inspector integration
pub fn ensure_xray_row(state: &EpochViewState) -> Option<u32> {
    scrub_xray_row(state);
    if let Some(r) = state.xray_row() {
        return Some(r);
    }
    let first = state.snapshots.load_curr().iter_active_rows().next()?;
    state.set_xray_row(Some(first));
    Some(first)
}

/// Full X-Ray panel text (structure + pose). Prefer [`xray_structure_key_from_state`] for dirty.
#[allow(dead_code)] // retained for future Inspector integration
pub fn xray_text_from_state(state: &EpochViewState) -> Option<String> {
    let row = state.xray_row()?;
    let faces = state.snapshots.load_pair();
    let topo = state.topology.lock().ok()?;
    let bounds = state.scene_bounds.lock().map(|g| *g).unwrap_or_default();
    Some(format_xray_panel(
        row,
        &faces.prev,
        &faces.curr,
        &topo,
        bounds,
    ))
}

/// Structure-only X-Ray key for Layout dirty (excludes live pose / morton).
#[allow(dead_code)] // retained for future Inspector integration
pub fn xray_structure_key_from_state(state: &EpochViewState) -> Option<XrayStructureKey> {
    let row = state.xray_row()?;
    let faces = state.snapshots.load_pair();
    let topo = state.topology.lock().ok()?;
    Some(xray_structure_key(row, &faces.curr, &topo))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_shared_sim::tape::WorldTransformf64;
    use alchemy_shared_sim::topology::FlatTopology;

    #[test]
    fn hierarchy_collapse_skips_subtree() {
        let topo = FlatTopology::from_parents(vec![u32::MAX, 0, 1, 0]).unwrap();
        let mut collapsed = HashSet::new();
        collapsed.insert(1);
        let vis = hierarchy_visible_rows(&topo, &collapsed, 0, 16);
        // 0, then 1 (collapsed → skip 2), then 3
        assert_eq!(vis, vec![0, 1, 3]);
    }

    #[test]
    fn sync_topology_flat_roots_matches_sheet_len() {
        let state = EpochViewState::new();
        {
            let mut mirror = state.mirror.lock().unwrap();
            let mut entities = HashMap::new();
            entities.insert(10, crate::sync::epoch_mirror::KinematicPose::default());
            entities.insert(11, crate::sync::epoch_mirror::KinematicPose::default());
            mirror.ingest_world(&state.snapshots, &entities);
        }
        sync_topology_flat_roots(&state);
        let topo = state.topology.lock().unwrap();
        let curr = state.snapshots.load_curr();
        assert_eq!(topo.parent_of.len(), curr.len());
        assert!(topo.parent_of.iter().all(|&p| p == u32::MAX));
        assert_eq!(topo.euler_order.len(), curr.len());
    }

    #[test]
    fn hierarchy_panel_skips_tombstone_and_formats() {
        let state = EpochViewState::new();
        {
            let mut live = EpochSheet::with_capacity(2);
            let a = live.alloc_row();
            let b = live.alloc_row();
            live.owner_scope[a.row_id as usize] = 42;
            live.set_transform(a.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
                .unwrap();
            live.tombstone(b).unwrap();
            state
                .snapshots
                .publish_arcs(Arc::new(live.clone()), Arc::new(live), 1);
        }
        sync_topology_flat_roots(&state);
        let rows = hierarchy_panel_rows(&state, 0, 8);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].row_id, 0);
        assert_eq!(rows[0].entity_id, 42);
        let label = rows[0].label();
        assert!(label.contains("eid 42"));
        assert!(
            !label.contains("1.00"),
            "pose must stay out of hierarchy label"
        );
    }

    #[test]
    fn hierarchy_row_eq_is_structure_fields_only() {
        let a = HierarchyRowView {
            row_id: 1,
            depth: 0,
            entity_id: 9,
            collapsed: false,
            has_children: false,
        };
        let mut b = a.clone();
        assert_eq!(a, b);
        b.collapsed = true;
        assert_ne!(a, b);
        b.collapsed = false;
        b.entity_id = 10;
        assert_ne!(a, b);
        // label() is derived — not a stored field that could sneak into Eq
        assert!(!a.label().contains('('));
    }

    #[test]
    fn scrub_hierarchy_collapsed_drops_tombstoned_rows() {
        let state = EpochViewState::new();
        {
            let mut live = EpochSheet::with_capacity(2);
            let a = live.alloc_row();
            let b = live.alloc_row();
            live.tombstone(b).unwrap();
            state
                .snapshots
                .publish_arcs(Arc::new(live.clone()), Arc::new(live), 1);
            let _ = a;
        }
        {
            let mut c = state.hierarchy_collapsed.lock().unwrap();
            c.insert(0);
            c.insert(1);
        }
        scrub_hierarchy_collapsed(&state);
        let c = state.hierarchy_collapsed.lock().unwrap();
        assert!(c.contains(&0));
        assert!(!c.contains(&1));
    }

    #[test]
    fn clear_hierarchy_collapsed_on_freelist_reuse_path() {
        let state = EpochViewState::new();
        state.hierarchy_collapsed.lock().unwrap().insert(0);
        // Simulate tombstone then alloc reuse of row 0.
        clear_hierarchy_collapsed_rows(&state, &[0]);
        assert!(state.hierarchy_collapsed.lock().unwrap().is_empty());
        state.hierarchy_collapsed.lock().unwrap().insert(0);
        // Fresh alloc of same id must also clear.
        clear_hierarchy_collapsed_rows(&state, &[0]);
        assert!(
            !state.hierarchy_collapsed.lock().unwrap().contains(&0),
            "freelist reuse must not revive stale collapse"
        );
    }

    #[test]
    fn xray_structure_key_ignores_pose_motion() {
        let mut curr = EpochSheet::with_capacity(1);
        let h = curr.alloc_row();
        curr.set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
            .unwrap();
        curr.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
        let topo = FlatTopology::from_parents(vec![u32::MAX]).unwrap();
        let key_a = xray_structure_key(0, &curr, &topo);
        curr.set_transform(h.row_id, WorldTransformf64::identity_at([9.0, 8.0, 7.0]))
            .unwrap();
        let key_b = xray_structure_key(0, &curr, &topo);
        assert_eq!(key_a, key_b);
        assert!(key_a.valid);
    }

    #[test]
    fn xray_formats_mask_and_morton() {
        let mut curr = EpochSheet::with_capacity(1);
        let h = curr.alloc_row();
        curr.set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
            .unwrap();
        curr.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
        let prev = curr.clone();
        let topo = FlatTopology::from_parents(vec![u32::MAX]).unwrap();
        let text = format_xray_panel(0, &prev, &curr, &topo, SceneBounds::default());
        assert!(text.contains("X-Ray row 0"));
        assert!(text.contains("morton"));
        assert!(text.contains("curr (1.000,2.000,3.000)"));
    }

    #[test]
    fn pack_gpu_rows_skips_tombstone() {
        let mut sheet = EpochSheet::with_capacity(2);
        let a = sheet.alloc_row();
        let b = sheet.alloc_row();
        sheet.tombstone(b).unwrap();
        let rows = pack_gpu_rows(&sheet, false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].row_id, a.row_id);
    }

    #[test]
    fn aligned_faces_share_row_ids_even_if_dirty_sets_differ() {
        let mut prev = EpochSheet::with_capacity(3);
        let mut curr = EpochSheet::with_capacity(3);
        let a = prev.alloc_row();
        let b = prev.alloc_row();
        let _ = curr.alloc_row();
        let _ = curr.alloc_row();
        prev.clear_dirty();
        curr.clear_dirty();
        prev.mark_dirty(a.row_id);
        curr.mark_dirty(b.row_id);
        let ids = aligned_row_ids(&prev, &curr, true);
        assert_eq!(ids, vec![a.row_id, b.row_id]);
        let (p, c) = pack_aligned_gpu_faces(&prev, &curr, &ids);
        assert_eq!(p.len(), c.len());
        assert!(p.iter().zip(c.iter()).all(|(x, y)| x.row_id == y.row_id));
    }

    #[test]
    fn interpolate_wgsl_is_compute_entry() {
        assert!(INTERPOLATE_WGSL.contains("@compute"));
        assert!(INTERPOLATE_WGSL.contains("fn interpolate"));
        assert!(INTERPOLATE_WGSL.contains("dot(pr, c.rot)"));
        assert!(
            INTERPOLATE_WGSL.contains("c.teleport != 0.0"),
            "x00eb snap gate must stay in WGSL twin"
        );
        assert_eq!(std::mem::size_of::<GpuEpochRow>() % 16, 0);
    }

    #[test]
    fn pack_index_override_sentinel_is_max() {
        assert_eq!(PACK_INDEX_MODEL_OVERRIDE, u32::MAX);
    }

    #[test]
    fn fill_entity_pack_index_maps_owner_scope() {
        let mut sheet = EpochSheet::with_capacity(2);
        let a = sheet.alloc_row();
        let b = sheet.alloc_row();
        sheet.owner_scope[a.row_id as usize] = 10;
        sheet.owner_scope[b.row_id as usize] = 20;
        let ids = vec![a.row_id, b.row_id];
        let (_p, c) = pack_aligned_gpu_faces(&sheet, &sheet, &ids);
        let mut map = HashMap::new();
        fill_entity_pack_index(&mut map, &sheet, &c);
        assert_eq!(map.get(&10), Some(&0));
        assert_eq!(map.get(&20), Some(&1));
    }

    #[test]
    fn fill_entity_pack_index_ignores_non_live_skipped_by_pack() {
        let mut sheet = EpochSheet::with_capacity(2);
        let a = sheet.alloc_row();
        let b = sheet.alloc_row();
        sheet.owner_scope[a.row_id as usize] = 10;
        sheet.owner_scope[b.row_id as usize] = 20;
        sheet.tombstone(b).unwrap();
        // Caller mistakenly passes tombstoned id; pack skips it — map must not shift.
        let ids = vec![a.row_id, b.row_id];
        let (_p, c) = pack_aligned_gpu_faces(&sheet, &sheet, &ids);
        assert_eq!(c.len(), 1);
        let mut map = HashMap::new();
        fill_entity_pack_index(&mut map, &sheet, &c);
        assert_eq!(map.get(&10), Some(&0));
        assert!(!map.contains_key(&20));
    }

    #[test]
    fn lerp_gpu_rows_matches_midpoint_translation() {
        let prev = GpuEpochRow {
            pos: [0.0, 0.0, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            row_id: 1,
            ..Default::default()
        };
        let curr = GpuEpochRow {
            pos: [2.0, 4.0, 6.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            row_id: 1,
            ..Default::default()
        };
        let mid = lerp_gpu_rows(&prev, &curr, 0.5);
        assert!((mid.pos[0] - 1.0).abs() < 1e-5);
        assert!((mid.pos[1] - 2.0).abs() < 1e-5);
        assert!((mid.pos[2] - 3.0).abs() < 1e-5);
    }

    #[test]
    fn lerp_gpu_rows_teleport_snaps_to_curr_at_mid_alpha() {
        // Ghosting regression (x00eb): Spawn/Reparent jump must not mix Prev→Curr.
        let prev = GpuEpochRow {
            pos: [0.0, 0.0, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            row_id: 1,
            ..Default::default()
        };
        let curr = GpuEpochRow {
            pos: [10.0, 20.0, 30.0],
            teleport: 1.0,
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [2.0, 2.0, 2.0],
            row_id: 1,
        };
        let out = lerp_gpu_rows(&prev, &curr, 0.5);
        assert_eq!(out.pos, [10.0, 20.0, 30.0]);
        assert_eq!(out.scale, [2.0, 2.0, 2.0]);
        assert_eq!(out.teleport, 0.0);
    }

    #[test]
    fn display_frame_teleport_pose_ignores_alpha() {
        let mut prev = EpochSheet::with_capacity(1);
        let mut curr = EpochSheet::with_capacity(1);
        let hp = prev.alloc_row();
        let hc = curr.alloc_row();
        assert_eq!(hp.row_id, hc.row_id);
        prev.owner_scope[hp.row_id as usize] = 7;
        curr.owner_scope[hc.row_id as usize] = 7;
        prev.set_transform(hp.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
            .unwrap();
        let mut xf = WorldTransformf64::identity_at([5.0, 0.0, 0.0]);
        xf.set_teleport(true);
        curr.set_transform(hc.row_id, xf).unwrap();
        let faces = Arc::new(EpochFaces {
            prev: Arc::new(prev),
            curr: Arc::new(curr),
            published_at_ns: 0,
        });
        let frame = build_display_frame_with_alpha(faces, 0.25);
        let pose = frame.pose_for_entity(7).expect("entity 7");
        assert!(
            (pose.pos[0] - 5.0).abs() < 1e-5,
            "teleport must snap to Curr even at α=0.25; got {:?}",
            pose.pos
        );
    }

    #[test]
    fn lerp_gpu_rows_hemisphere_flip_takes_short_arc() {
        // 180° apart on w axis with opposite signs → without flip, mix goes through zero.
        let prev = GpuEpochRow {
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            row_id: 1,
            ..Default::default()
        };
        let curr = GpuEpochRow {
            rot: [0.0, 0.0, 0.0, -1.0],
            scale: [1.0, 1.0, 1.0],
            row_id: 1,
            ..Default::default()
        };
        let mid = lerp_gpu_rows(&prev, &curr, 0.5);
        let len = (mid.rot[0] * mid.rot[0]
            + mid.rot[1] * mid.rot[1]
            + mid.rot[2] * mid.rot[2]
            + mid.rot[3] * mid.rot[3])
            .sqrt();
        assert!((len - 1.0).abs() < 1e-4, "len={len}");
        // After flip, curr ≈ +identity → mid stays near identity (not zero quat).
        assert!(mid.rot[3].abs() > 0.9, "rot={:?}", mid.rot);
    }

    #[test]
    fn build_display_frame_uses_faces_published_at_for_alpha() {
        let mut curr = EpochSheet::with_capacity(1);
        let h = curr.alloc_row();
        curr.owner_scope[h.row_id as usize] = 42;
        curr.set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
            .unwrap();
        let prev = curr.clone();
        let start = Instant::now();
        let faces = Arc::new(EpochFaces {
            prev: Arc::new(prev),
            curr: Arc::new(curr),
            published_at_ns: 1, // published_instant(1) ≈ process_start + 1ns
        });
        let frame = build_display_frame(faces, start);
        assert!(frame.pose_for_entity(42).is_some());
        assert_eq!(frame.prev_rows.len(), frame.curr_rows.len());
        // α from faces.published_at_ns, not a second load_pair.
        assert!((0.0..=1.0).contains(&frame.alpha));
    }

    #[test]
    fn pack_aba_reuse_copies_curr_into_prev_face() {
        // Prev: live ghost at row 0. Curr: tombstone then freelist-reuse same row_id.
        let mut prev = EpochSheet::with_capacity(1);
        let old = prev.alloc_row();
        prev.set_transform(old.row_id, WorldTransformf64::identity_at([9.0, 0.0, 0.0]))
            .unwrap();
        let mut curr = prev.clone();
        curr.tombstone(old).unwrap();
        let neu = curr.alloc_row();
        assert_eq!(neu.row_id, old.row_id, "freelist must reuse row_id");
        assert_ne!(neu.generation, old.generation);
        curr.set_transform(neu.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
            .unwrap();
        let ids = aligned_row_ids(&prev, &curr, false);
        let (p, c) = pack_aligned_gpu_faces(&prev, &curr, &ids);
        assert_eq!(p.len(), 1);
        assert_eq!(c[0].pos[0], 1.0);
        // Must not lerp from ghost 9.0 → 1.0.
        assert_eq!(p[0].pos[0], 1.0);
    }

    #[test]
    fn s17_begin_display_frame_300_steady_frames_zero_reallocs() {
        let state = EpochViewState::new();
        {
            let mut sheet = EpochSheet::with_capacity(64);
            for i in 0..64u32 {
                let h = sheet.alloc_row();
                sheet.owner_scope[h.row_id as usize] = 100 + i;
                sheet
                    .set_transform(
                        h.row_id,
                        WorldTransformf64::identity_at([i as f64, 0.0, 0.0]),
                    )
                    .unwrap();
            }
            state
                .snapshots
                .publish_arcs(Arc::new(sheet.clone()), Arc::new(sheet), 1);
        }

        let now = Instant::now();
        // Warm up both double-buffered DisplayFrame slots (frames 0 and 1).
        state.begin_display_frame(now);
        state.begin_display_frame(now);

        let before = state.display_frame_realloc_count();
        for _ in 0..300 {
            state.begin_display_frame(now);
            let snap = state
                .display_frame_snapshot()
                .expect("display frame present");
            assert_eq!(snap.curr_rows.len(), 64);
            assert!(snap.pose_for_entity(100).is_some());
            assert!(snap.pose_for_entity(163).is_some());
            drop(snap);
        }
        let after = state.display_frame_realloc_count();
        assert_eq!(
            after - before,
            0,
            "S17 DoD: 300 steady-state begin_display_frame calls must incur 0 reallocations"
        );
    }
}
