//! Epoch/XPBD world driven by SceneManifest entries (x0093; was Rapier through x008f).
//!
//! Guarantees: ground plane (y=0) + mesh ball + boxes + user_roots from Manifest;
//! Manifest initial **rotation** / **scale** seed Frame Pose; per-slot Grab; no Steal;
//! hold aim / offset capped by [`alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE`] (x0041);
//! Grab on/off syncs [`alchemy_shared_sim::SlotGraph`] held parent (x0057);
//! `release_slot` resets translation+rotation to Manifest spawn;
//! Presence capacity = contiguous Manifest user_root entries (x004d / x009b);
//! wire TRS authority is Epoch Curr after [`PhysicsWorld::step_dt`] (x0093);
//! **#404 / resting contact**: ground clamp zeros **full** `frame_delta` (xz+y) so
//! frictionless floor cannot keep a leftover Verlet slide; meshes/spawn start at rest;
//! **x00ad**: [`SimBackendKind`] switch; LBVH body-body contacts **on** (`bounds: Some`);
//! `mvcc_xpbd` is a **temporary bridge** (page steps XPBD; wire still samples Epoch Curr);
//! **x00dc**: tick barrier runs Sim Arena Carry-Over +
//! [`alchemy_shared_sim::publish_arena_then_rotate`] (publish then rotate; no live face
//! across rotate). Classification via `alchemy-shared-sim` [`EntityKind`] (x0030).
//! Non-guarantees: Grab aim **rotation** follow (translation only); throw impulse;
//! floor sliding / Coulomb friction; grounded parent-follow horizontal Verlet handoff;
//! Rapier bit-exact parity; capsule Walk extrude; PROTOCOL_PIN bump for quantized poses;
//! (shared-sim `delta_codec` is x00ae; host dirty 30Hz cutover is x00b1;
//! `…/sim_state` export/import is x00b0);
//! non-uniform collider scale; Frame parent fields / pass-place Intent wiring;
//! exact OBB box-box (sphere approx via LBVH); production default `mvcc_xpbd`;
//! `mvcc_xpbd` cell_origin always 0（近傍デモ向け；遠方は f32 量子化）;
//! sheet↔page 毎 tick 往復の zero-alloc;
//! Epoch 二重管理の完全解消（page-only 権威）; `drot` 復元（予約 0）;
//! GlobalAlloc / full-heap zero（x0106 は sheet/scratch grow カウンタ）.
//! **x0106**: 既定 Epoch 経路は `clone_columns_from` + publish Arc recycle + XPBD scratch
//! 再利用。容量安定後 **計測対象** `hot_grows` ≤ 0/tick（1k×500；LBVH nodes/radix は対象外）。
//! aspirational p95 は SceneBudget 4096 / 60 Hz / 16.6 ms（`#[ignore]` 計測・CI SLA 非保証）。
//! recycle 失敗は `publish_recycle_misses` 累積（メトリクス export 未配線）.
//! **x0116**: Sheet→Arena 写しは `last_sheet_arena_sync_*` + HostMetrics
//! `alchemy_host_sheet_arena_sync_*`（全 tick 壁時計とは別）。
//! **S26 / P2-3**: `drain_sim_patches` → `apply_sim_patches` は tick 前の
//! remap/enqueue。Arena 適用（`SimArena::apply_patches`）は Carry-Over + Sheet
//! sync の**後**（同一列は SimPatch 勝ち）。順序表は `sim/epoch.rs`。

use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[cfg(test)]
use alchemy_protocol::Message;
use alchemy_protocol::{
    entity_holder_from_slot, entity_holder_slot, scene_entry_quat_xyzw, scene_entry_scale,
    user_root_slots_from_entries, LocomotionMode, SceneEntry, SimEntity, SimState,
    DEFAULT_MOVE_SPEED, ENTITY_HOLDER_NONE, PROTOCOL_PIN,
};
use alchemy_shared_sim::delta_codec::{
    extract_dirty_records_into, unpack_quaternion_smallest_three, EntityDeltaRecord,
    WireDirtyAccumulator,
};
use alchemy_shared_sim::sim_arena::SimArena;
#[cfg(test)]
use alchemy_shared_sim::sim_pages::KinematicPoseF32;
use alchemy_shared_sim::sim_pages::{
    HotPhysicsPage, PageXpbdAdapter, ENTITIES_PER_PAGE, NO_HOLDER,
};
use alchemy_shared_sim::spatial::SceneBounds;
use alchemy_shared_sim::xpbd::{self, XpbdWorld};
use alchemy_shared_sim::{
    classify_scene_entry, publish_arena_then_rotate, publish_arena_then_rotate_recycle,
    recompute_local_from_world, resolve_hierarchy_depth_bucket, scene_entry_color_rgba,
    seed_arena_from_sheet, stamp_teleport_flags_from_arena_work, sync_dirty_sheet_to_arena_work,
    ColliderShape, EntityKind, EpochSheet, EpochSnapshotPair, FlatTopology, FrameBridge,
    NodeHandle, PendingPatch, ReadinessMask, SlotGraph, WorldTransformf64, PHYS_BALL_RADIUS,
};

use crate::network_worker::Pose;

#[cfg(test)]
mod cone_tests;
mod epoch;
mod grab;
mod lifecycle;
mod mvcc;
mod projection;
mod query;
mod resume;
mod triggers;
mod triggers_geom;
#[cfg(test)]
pub use triggers::{MAX_GAZE_DISTANCE_M, MAX_GAZE_EVAL_TARGETS};
#[cfg(test)]
mod tests;
#[cfg(test)]
mod triggers_tests;
#[cfg(test)]
mod wire_to_local_tests;

use epoch::{alloc_dynamic_sphere, entry_quat_xyzw, entry_scale_f32, user_root_slot_of, xf_at};

/// Single live page slot for host `WireDirtyAccumulator` (x00b1; no arena pool yet).
const WIRE_DIRTY_PAGE_SLOT: usize = 0;

pub use crate::sim_backend::SimBackendKind;
pub use alchemy_protocol::{USER_ROOT_ENTITY_FIRST, USER_ROOT_SLOTS_MAX};

const USER_ROOT_SENSOR_RADIUS: f32 = 0.3;
const DEMO_GRAVITY_Y: f64 = -2.2;
const DEFAULT_DT: f64 = 1.0 / 60.0;
const GROUND_Y: f64 = 0.0;

/// Page-path XPBD state for [`SimBackendKind::MvccXpbd`] (x00ad) + wire dirty (x00b1).
///
/// Large SoA faces stay behind [`Box`] so constructing this value (and nesting it
/// under [`PhysicsWorld`]) does not enlarge every stack frame that moves a world.
struct HostMvccState {
    adapter: PageXpbdAdapter,
    page: Box<HotPhysicsPage>,
    /// OR-accumulator across skipped net ticks (capacity 1 · contract A slot 0).
    wire_dirty: WireDirtyAccumulator,
    /// Wire `entity_id` per page local (filled before extract).
    entity_of: Box<[u32; ENTITIES_PER_PAGE]>,
    /// Reused extract buffer (avoid per-net-tick `Vec` alloc).
    delta_scratch: Vec<EntityDeltaRecord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocoMode {
    Noclip,
    Fly,
    Walk,
}

impl LocoMode {
    pub fn from_proto(mode: i32) -> Self {
        match LocomotionMode::try_from(mode).unwrap_or(LocomotionMode::Unspecified) {
            LocomotionMode::Fly => Self::Fly,
            LocomotionMode::Walk => Self::Walk,
            LocomotionMode::Noclip | LocomotionMode::Unspecified => Self::Noclip,
        }
    }
}

/// Cuboids from Manifest (`half_extent > 0`). Grab is per-entry via `grabbable`.
pub struct CuboidBoxes {
    pub entity_ids: Vec<u32>,
    pub grabbable: Vec<bool>,
    pub half_extents: Vec<f32>,
}

impl CuboidBoxes {
    fn empty() -> Self {
        Self {
            entity_ids: Vec::new(),
            grabbable: Vec::new(),
            half_extents: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entity_ids.len()
    }
}

/// Rest pose + last applied Dual-AST relative offsets per entity (S15).
#[derive(Clone, Copy, Debug)]
pub(super) struct LogicBasePose {
    pub base_y: f64,
    pub base_rot: [f64; 4],
    pub applied_dy: f32,
    pub applied_yaw: f32,
}

#[derive(Clone, Copy, Debug)]
struct ActiveGrab {
    index: usize,
    offset: [f32; 3],
}

/// Saved pending live queue depths for atomic rollback of a failing `ReadyLiveEdit::Batch` (S13).
#[derive(Clone, Debug)]
pub struct LivePendingCheckpoint {
    pub(super) pending_parents: Option<Vec<u32>>,
    pub(super) parents_dirty: bool,
    pub(super) frame_bridge_pending_len: usize,
    pub(super) pending_flags_len: usize,
    pub(super) pending_colors_len: usize,
    pub(super) pending_pos_len: usize,
    pub(super) pending_rot_len: usize,
    pub(super) pending_scale_len: usize,
    pub(super) pending_teleport_rows_len: usize,
}

/// Kind of physics body backed up before logical Trash delete (for `EditRestoreFromTrash` · S13).
#[derive(Clone, Copy, Debug)]
enum TrashedBodyKind {
    Mesh,
    Box {
        half_extent: f32,
        grabbable: bool,
        dynamic: bool,
        inv_mass: f64,
        gravity_scale: f32,
        linear_damping: f32,
        collider: ColliderShape,
        component_projected: bool,
        rigid_body_driven: bool,
    },
    Empty,
}

/// Physics snapshot retained while an entity sits in Trash (evicted on Trash GC · S13).
#[derive(Clone, Copy, Debug)]
struct TrashedPhysicsEntry {
    pos: [f64; 3],
    rot: [f32; 4],
    scale: [f32; 3],
    color: (f32, f32, f32, f32),
    flags: u32,
    component_authored: bool,
    kind: TrashedBodyKind,
}

#[cfg(not(feature = "rapier"))]
type ActiveRigidSolver = alchemy_shared_sim::rigid_solver::AvbdRigidSolver;
#[cfg(feature = "rapier")]
type ActiveRigidSolver = alchemy_shared_sim::rigid_solver::RapierRigidSolver;

/// Authoritative host sim: EpochSheet + XPBD (x0093 / x00ad backend switch).
pub struct PhysicsWorld {
    world: XpbdWorld,
    topo: FlatTopology,
    /// Ring 2 Step 2 rigid-body solver (Phase B pure-glam AVBD by default; optional `rapier` feature for comparison · s-790).
    rigid_solver: ActiveRigidSolver,
    /// Sheet row indices currently driven by an active dynamic `RigidBody` component (s-790).
    rigid_body_rows: HashSet<u32>,
    /// Reusable scratch storing `(row, inv_mass)` temporarily paused before `xpbd`/`mvcc` (s-790).
    paused_rigid_scratch: Vec<(u32, f64)>,
    /// Structural edits queued to the next tick boundary (x00b3).
    frame_bridge: FrameBridge,
    snapshots: EpochSnapshotPair,
    entity_rows: HashMap<u32, NodeHandle>,
    /// Authoritative 3-tier `WireSlotId ↔ LocalSlotId` table with total entry cap (s-1123).
    /// Kept in lockstep with `entity_rows` for `SimPatch` remap and 30Hz dirty wire conversion.
    wire_to_local: alchemy_shared_sim::WireToLocal,
    meshes: Vec<u32>,
    /// Empty / non-collider transform nodes created via `EditCreateNode` / `EditSpawnPrefab` (S13).
    empty_nodes: HashSet<u32>,
    /// Entities promoted empty→[`CuboidBoxes`] by `Collider`-role projection (`BoxCollider` /
    /// `SphereCollider`; demoted back to Empty on collider loss · s-715 / s-770 / s-772 / s-773).
    /// Preserved across Trash backup/restore, Duplicate, and Handover resume.
    component_projected_boxes: HashSet<u32>,
    /// Live entities carrying any spatial object-authoring component role (or acting as a
    /// component-authored ObjectRoot/Collider target · s-773). Legacy `FLAGS` writes never
    /// drive `boxes.grabbable` or leak `SCENE_FLAG_GRABBABLE` on these entities.
    component_authored_entities: HashSet<u32>,
    /// Physics backups for canonical entities moved to Trash (for Despawn Undo; S13).
    trashed_backups: HashMap<u32, TrashedPhysicsEntry>,
    user_root_rows: [Option<NodeHandle>; USER_ROOT_SLOTS_MAX],
    user_root_spawns: [(f32, f32, f32); USER_ROOT_SLOTS_MAX],
    user_root_quats: [[f32; 4]; USER_ROOT_SLOTS_MAX],
    slot_count: usize,
    scales: HashMap<u32, [f32; 3]>,
    pub boxes: CuboidBoxes,
    colors: HashMap<u32, (f32, f32, f32, f32)>,
    /// `SceneEntry.flags` mirror (x00b3 SetField FLAGS). **Not** [`ReadinessMask`].
    scene_flags: HashMap<u32, u32>,
    /// COLOR_RGBA deferred to tick barrier (tape has no color column; still next-tick).
    pending_colors: Vec<(u32, [f32; 4])>,
    /// FLAGS deferred to tick barrier (scene_flags + box grabbable mirror).
    pending_flags: Vec<(u32, u32)>,
    /// POS axis writes deferred to tick barrier (entity_id, axis 0..2, value) · x00f2.
    pending_pos: Vec<(u32, u8, f64)>,
    /// ROT_QUAT writes deferred to tick barrier (entity_id, unit quat xyzw) · S8.
    pending_rot: Vec<(u32, [f64; 4])>,
    /// SCALE axis writes deferred to tick barrier (entity_id, axis 0..2, value > 0) · S8.
    pending_scale: Vec<(u32, u8, f64)>,
    /// Rest pose + applied offsets cached per entity driven by Dual-AST door effects (S15).
    logic_base_poses: HashMap<u32, LogicBasePose>,
    /// Rows that need Arena `write_teleport` after Carry-Over (x00eb; reparent / warp).
    pending_teleport_rows: Vec<u32>,
    /// Local poses parallel to sheet rows (x00ef F0-2). Roots: `local == world`.
    /// Children: Step 3 composes world pos/scale = parent ⊕ local (translation-first).
    /// Parented Grab/XPBD/Intent write **world** then dirty→local recompute (not kinematic-only).
    local_transforms: Vec<WorldTransformf64>,
    /// Reused by [`SimArena::take_enabled_rising_edges_into`] (x00f0; avoid per-tick alloc).
    enabled_rising_scratch: Vec<u32>,
    /// Reused dirty-row snapshot + mask for Step 3 depth resolve (x00ef).
    dirty_rows_scratch: Vec<u32>,
    dirty_mask_scratch: Vec<bool>,
    hierarchy_teleport_scratch: Vec<u32>,
    loco_mode: LocoMode,
    move_speed: f32,
    grabs: [Option<ActiveGrab>; USER_ROOT_SLOTS_MAX],
    /// Last aim used while holding (world space); drives grab_targets each tick.
    grab_aims: [[f32; 3]; USER_ROOT_SLOTS_MAX],
    slots: SlotGraph,
    /// Curr mutated outside `step_dt` (Intent move / release / spawn…) — force snapshot publish.
    publish_dirty: bool,
    /// Reused by [`Self::resolve_ground_plane`] (avoid per-tick HashSet/Vec alloc).
    ground_scratch: HashSet<u32>,
    /// Rows reset by [`Self::sanitize_non_finite_dynamics`] this tick (force delta = 0).
    sanitize_scratch: HashSet<u32>,
    active_row_scratch: Vec<u32>,
    /// Tick-start Curr snapshot (x0106; replaces per-tick `curr.clone()`).
    tick_start_scratch: EpochSheet,
    /// Publish face scratches + Arc recycle targets (x0106).
    publish_prev_scratch: EpochSheet,
    publish_curr_scratch: EpochSheet,
    /// Reused Grab target list (x0106).
    grab_targets_scratch: Vec<(u32, [f64; 3])>,
    /// Reused contact row-pair scratches for Formula `OnContact*` extraction (s-1112).
    contact_pairs_scratch: Vec<(u32, u32)>,
    lbvh_pairs_scratch: Vec<(u32, u32)>,
    /// Lifetime count of publish faces that failed Arc recycle (x0106 observability).
    pub publish_recycle_misses: u64,
    /// Last tick: `sync_dirty_sheet_to_arena_work` ran on the publish path (x0116).
    /// Lifetime rows SSoT is HostMetrics `alchemy_host_sheet_arena_sync_rows_total` only.
    pub(crate) last_sheet_arena_sync_ran: bool,
    /// Last tick wall time of Sheet→Arena sync (µs); 0 when skipped (x0116).
    pub(crate) last_sheet_arena_sync_us: u64,
    /// Last tick dirty rows written by Sheet→Arena sync; 0 when skipped (x0116).
    pub(crate) last_sheet_arena_sync_rows: u32,
    backend: SimBackendKind,
    scene_bounds: SceneBounds,
    /// `Option<Box<_>>` (not `Option<HostMvccState>`): [`HotPhysicsPage`] is ~79KiB.
    ///
    /// Root cause of the Windows cold-start overflow (`0xc00000fd`):
    /// `size_of::<PhysicsWorld>()` itself was ~80KiB+ because `Option<HostMvccState>`
    /// reserves the full `Some` layout even when `epoch_xpbd` leaves this `None`.
    /// That alone, moved through `from_entries_with_backend` → `main` → `HostLoop`
    /// on the 1MiB main stack (with Zenoh already framed), was enough — sheet clones
    /// are heap `Vec`s and were not the primary driver. Box the branch so the
    /// epoch path stays thin; mvcc construct still spikes once inside
    /// [`HotPhysicsPage::zeroed_boxed`].
    mvcc: Option<Box<HostMvccState>>,
    /// Sim Arena 3-face + Carry-Over (x00dc). Boxed so [`PhysicsWorld`] stays under
    /// [`PHYSICS_WORLD_STACK_BUDGET`] (faces are heap `Vec`s, but three `SimFace`s
    /// plus dirty rings still cost hundreds of bytes on the stack).
    arena: Box<SimArena>,
    /// Ring 1 → Ring 2 SimPatch queue remapped to dense Arena row IDs (applied post-Carry-Over · S26).
    pending_sim_patches: Vec<alchemy_shared_sim::SimPatch>,
    pub barrier_ticks: u64,
    pub publishes: u64,
}

/// Compile-time budget for [`PhysicsWorld`] (canonical). By-value [`HotPhysicsPage`]
/// inside `Option<HostMvccState>` made this ~80KiB+ and overflowed Windows main.
const PHYSICS_WORLD_STACK_BUDGET: usize = 8 * 1024;
const _: () = assert!(std::mem::size_of::<PhysicsWorld>() < PHYSICS_WORLD_STACK_BUDGET);

impl PhysicsWorld {
    pub fn backend(&self) -> SimBackendKind {
        self.backend
    }

    #[allow(dead_code)]
    pub fn slot_graph(&self) -> &SlotGraph {
        &self.slots
    }

    #[allow(dead_code)]
    pub fn snapshots(&self) -> &EpochSnapshotPair {
        &self.snapshots
    }

    #[allow(dead_code)]
    pub fn entity_row(&self, entity_id: u32) -> Option<NodeHandle> {
        self.entity_rows.get(&entity_id).copied()
    }

    pub fn entity_count(&self) -> usize {
        self.entity_rows.len()
    }

    #[cfg(test)]
    pub fn wire_to_local(&self) -> &alchemy_shared_sim::WireToLocal {
        &self.wire_to_local
    }

    /// Pre-flight check that `entity_id` is neither reserved nor already bound and that
    /// `wire_to_local` has room for at least one more entry (fail-closed · s-1123).
    pub(in crate::sim) fn can_bind_wire_entity(&self, entity_id: u32) -> Result<(), &'static str> {
        if entity_id == alchemy_shared_sim::SLOT_ABSENT
            || entity_id == alchemy_shared_sim::TRASH_ENTITY_ID
        {
            return Err("reserved entity id");
        }
        let wire = alchemy_shared_sim::wire_from_entity_id(entity_id);
        if self.wire_to_local.wire_to_local(wire).is_some() {
            return Err("entity id already bound in wire_to_local");
        }
        if self.wire_to_local.len() >= self.wire_to_local.max_entries() {
            return Err("wire_to_local capacity exceeded");
        }
        Ok(())
    }

    /// Register `entity_id ↔ handle` in lockstep across `wire_to_local` and `entity_rows`.
    pub(in crate::sim) fn register_entity_row(
        &mut self,
        entity_id: u32,
        handle: NodeHandle,
    ) -> Result<(), alchemy_shared_sim::IdMapError> {
        let wire = alchemy_shared_sim::wire_from_entity_id(entity_id);
        self.wire_to_local.bind(wire, handle.row_id)?;
        self.entity_rows.insert(entity_id, handle);
        Ok(())
    }

    /// Remove `entity_id` in lockstep from `entity_rows` and `wire_to_local`.
    pub(in crate::sim) fn unregister_entity_row(&mut self, entity_id: u32) -> Option<NodeHandle> {
        let handle = self.entity_rows.remove(&entity_id)?;
        let _ = self
            .wire_to_local
            .unbind(alchemy_shared_sim::wire_from_entity_id(entity_id));
        Some(handle)
    }

    /// Resolve a wire `entity_id` to a dense Arena/Sheet local row via `wire_to_local`.
    ///
    /// Fail-closed: rejects reserved IDs, unmapped IDs, forward/reverse inconsistencies,
    /// and out-of-range row indices so malformed or over-cap IDs never resize the Arena.
    #[inline]
    pub(in crate::sim) fn resolve_wire_to_local(
        &self,
        entity_id: u32,
    ) -> Option<alchemy_shared_sim::LocalSlotId> {
        let wire = alchemy_shared_sim::wire_from_entity_id(entity_id);
        let local = self.wire_to_local.wire_to_local(wire)?;
        if self.wire_to_local.wire_of(local) != Some(wire) {
            return None;
        }
        if (local as usize) >= self.world.curr.len() {
            return None;
        }
        Some(local)
    }

    #[cfg(test)]
    pub fn rebuild_wire_to_local_with_cap_for_test(
        &mut self,
        max_entries: usize,
    ) -> Result<(), alchemy_shared_sim::IdMapError> {
        let mut table = alchemy_shared_sim::WireToLocal::with_max_entries(max_entries);
        let mut pairs: Vec<(u32, u32)> = self
            .entity_rows
            .iter()
            .map(|(&eid, &h)| (eid, h.row_id))
            .collect();
        pairs.sort_unstable_by_key(|&(eid, _)| eid);
        for (eid, row_id) in pairs {
            table.bind(alchemy_shared_sim::wire_from_entity_id(eid), row_id)?;
        }
        self.wire_to_local = table;
        Ok(())
    }

    pub fn user_root_slot_count(&self) -> usize {
        self.slot_count
    }

    pub fn mesh_entity_id(&self) -> Option<u32> {
        self.meshes.first().copied()
    }

    pub fn mesh_entity_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.meshes.iter().copied()
    }
}

/// Distinct tint per user_root slot when Manifest omits color.
pub fn user_root_color(slot: usize) -> (f32, f32, f32, f32) {
    // DemoScene ships four roots; further slots cycle (Manifest may go up to MAX).
    const PALETTE: [(f32, f32, f32); 4] = [
        (0.4, 0.7, 1.0),
        (1.0, 0.55, 0.25),
        (0.45, 0.9, 0.5),
        (0.9, 0.45, 0.85),
    ];
    let (r, g, b) = PALETTE[slot % PALETTE.len()];
    (r, g, b, 1.0)
}

/// Unit-test fixture mirroring `World.DemoScene` layout (x0079 shared vector).
#[cfg(test)]
pub fn demo_entries_for_test() -> Vec<SceneEntry> {
    alchemy_shared_sim::demo::demo_scene_entries()
}

/// Legacy Manifest box fixture (`half_extent = 0.25`, `flags = GRABBABLE` on 10..=18, without
/// s-810 Light entity 20 or s-812 QuadMesh floor entity 21) for compatibility tests that
/// specifically exercise pre-s-808 component-less Manifest boxes (s-773).
#[cfg(test)]
pub fn legacy_demo_entries_for_test() -> Vec<SceneEntry> {
    let mut entries = demo_entries_for_test();
    entries.retain(|e| {
        e.entity_id != alchemy_shared_sim::demo::DEMO_LIGHT_ENTITY_ID
            && e.entity_id != alchemy_shared_sim::demo::DEMO_FLOOR_ENTITY_ID
    });
    for e in &mut entries {
        if (10..=19).contains(&e.entity_id) {
            e.half_extent = alchemy_shared_sim::DEFAULT_BOX_HALF_EXTENT;
            e.flags = if e.entity_id <= 18 {
                alchemy_shared_sim::legacy_compat::demo_grabbable_compat_flags()
            } else {
                0
            };
        }
    }
    entries
}

/// Build a [`alchemy_shared_sim::SceneStore`] seeded with `entries` and the 10 procedural demo
/// box components (`World.DemoScene` mirror · s-808).
#[cfg(test)]
pub fn demo_store_for_entries(entries: &[SceneEntry]) -> alchemy_shared_sim::SceneStore {
    let mut store = alchemy_shared_sim::SceneStore::new();
    for e in entries {
        let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
        let _ = store.seed_node(e.entity_id, parent);
    }
    alchemy_shared_sim::demo::seed_demo_scene_components(&mut store);
    store
}

/// Project procedural demo box components onto `world` (mirrors cold boot in `main.rs` · s-808).
#[cfg(test)]
pub fn project_demo_boxes(world: &mut PhysicsWorld, entries: &[SceneEntry]) {
    let store = demo_store_for_entries(entries);
    world.sync_procedural_box_projection(&store);
}

#[cfg(test)]
fn test_world() -> PhysicsWorld {
    let entries = demo_entries_for_test();
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    project_demo_boxes(&mut world, &entries);
    world
}
