//! Epoch/XPBD world driven by SceneManifest entries (x0093; was Rapier through x008f).
//!
//! Guarantees: ground plane (y=0) + mesh ball + boxes + user_roots from Manifest;
//! Manifest initial **rotation** / **scale** seed Frame Pose; per-slot Grab; no Steal;
//! hold aim / offset capped by [`alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE`] (x0041);
//! Grab on/off syncs [`alchemy_shared_sim::SlotGraph`] held parent (x0057);
//! `release_slot` resets translation+rotation to Manifest spawn;
//! Presence capacity = contiguous Manifest user_root entries (x004d / x009b);
//! wire TRS authority is Epoch Curr after [`Self::step`] (x0093);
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
    entity_holder_from_slot, entity_holder_slot, scene_entry_grabbable, scene_entry_quat_xyzw,
    scene_entry_scale, user_root_slots_from_entries, LocomotionMode, SceneEntry, SimEntity,
    SimState, DEFAULT_MOVE_SPEED, ENTITY_HOLDER_NONE, PROTOCOL_PIN,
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

mod epoch;
mod grab;
mod mvcc;
mod resume;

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
        is_sphere: bool,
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
    kind: TrashedBodyKind,
}

/// Authoritative host sim: EpochSheet + XPBD (x0093 / x00ad backend switch).
pub struct PhysicsWorld {
    world: XpbdWorld,
    topo: FlatTopology,
    /// Structural edits queued to the next tick boundary (x00b3).
    frame_bridge: FrameBridge,
    snapshots: EpochSnapshotPair,
    entity_rows: HashMap<u32, NodeHandle>,
    meshes: Vec<u32>,
    /// Empty / non-collider transform nodes created via `EditCreateNode` / `EditSpawnPrefab` (S13).
    empty_nodes: HashSet<u32>,
    /// Entities promoted empty→[`CuboidBoxes`] solely by s-715 BoxCollider projection (demote on loss).
    /// Session-local only (not restored across PhysicsWorld rebuild / resume · S12 adjacent).
    component_projected_boxes: HashSet<u32>,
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

    pub fn user_root_slot_count(&self) -> usize {
        self.slot_count
    }

    pub fn mesh_entity_id(&self) -> Option<u32> {
        self.meshes.first().copied()
    }

    pub fn mesh_entity_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.meshes.iter().copied()
    }

    /// Snapshot physics state into `trashed_backups` and remove `entity_id` for Trash delete (S13).
    pub fn despawn_entity_to_trash(&mut self, entity_id: u32) -> bool {
        let backup = self.capture_trashed_backup(entity_id);
        let removed = self.despawn_mesh_entity(entity_id);
        if removed {
            if let Some(entry) = backup {
                self.trashed_backups.insert(entity_id, entry);
            }
        }
        removed
    }

    fn capture_trashed_backup(&self, entity_id: u32) -> Option<TrashedPhysicsEntry> {
        let handle = self.entity_rows.get(&entity_id)?;
        let idx = handle.row_id as usize;
        if idx >= self.world.curr.world_transforms.len() {
            return None;
        }
        let xf = self.world.curr.world_transforms[idx];
        let kind = if self.meshes.contains(&entity_id) {
            TrashedBodyKind::Mesh
        } else if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
            let is_sphere = self.world.curr.colliders[idx].shape_type == ColliderShape::SPHERE;
            TrashedBodyKind::Box {
                half_extent: self.boxes.half_extents[pos],
                grabbable: self.boxes.grabbable[pos],
                is_sphere,
            }
        } else if self.empty_nodes.contains(&entity_id) {
            TrashedBodyKind::Empty
        } else {
            return None;
        };
        Some(TrashedPhysicsEntry {
            pos: xf.position,
            rot: xf.rotation,
            scale: self.scale_for(entity_id),
            color: self.color_for(entity_id),
            flags: self.scene_flags.get(&entity_id).copied().unwrap_or(0),
            kind,
        })
    }

    /// Evict Trash physics backup when Trash GC hard-removes `entity_id` (S13).
    pub fn drop_trashed_backup(&mut self, entity_id: u32) {
        self.trashed_backups.remove(&entity_id);
    }

    /// Restore a logically trashed entity's physics body and parent link (Despawn Undo · S13).
    pub fn restore_trashed_entity(
        &mut self,
        entity_id: u32,
        restore_parent: u32,
    ) -> Result<(), &'static str> {
        if self.entity_rows.contains_key(&entity_id)
            || self.meshes.contains(&entity_id)
            || self.boxes.entity_ids.contains(&entity_id)
            || self.empty_nodes.contains(&entity_id)
        {
            return Err("restore target already live in physics");
        }
        if restore_parent != 0 && !self.entity_rows.contains_key(&restore_parent) {
            return Err("restore parent missing in physics");
        }
        let Some(backup) = self.trashed_backups.remove(&entity_id) else {
            return Err("trashed physics backup missing");
        };
        let handle = match backup.kind {
            TrashedBodyKind::Mesh => {
                let h = alloc_dynamic_sphere(
                    &mut self.world,
                    backup.pos,
                    backup.rot,
                    backup.scale,
                    entity_id,
                    PHYS_BALL_RADIUS,
                    true,
                );
                self.meshes.push(entity_id);
                h
            }
            TrashedBodyKind::Box {
                half_extent,
                grabbable,
                is_sphere,
            } => {
                let h = self.world.curr.alloc_row();
                let inv_mass = if grabbable { 1.0 } else { 0.0 };
                let xf = xf_at(backup.pos, backup.rot, backup.scale, inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape {
                    shape_type: if is_sphere {
                        ColliderShape::SPHERE
                    } else {
                        ColliderShape::BOX
                    },
                    extents: [half_extent, half_extent, half_extent],
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if grabbable {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.boxes.entity_ids.push(entity_id);
                self.boxes.grabbable.push(grabbable);
                self.boxes.half_extents.push(half_extent);
                h
            }
            TrashedBodyKind::Empty => {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(backup.pos, backup.rot, backup.scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.empty_nodes.insert(entity_id);
                h
            }
        };
        xpbd::sync_prev_capacity(&mut self.world);
        let row = handle.row_id as usize;
        if row < self.world.prev.len() {
            self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
        }
        self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        self.colors.insert(entity_id, backup.color);
        self.scene_flags.insert(entity_id, backup.flags);
        self.scales.insert(entity_id, backup.scale);
        self.entity_rows.insert(entity_id, handle);
        self.ensure_topo_len();
        if row < self.local_transforms.len() {
            self.local_transforms[row] = self.world.curr.world_transforms[row];
        }
        if restore_parent != 0 {
            if let Err(err) = self.queue_live_reparent(entity_id, restore_parent) {
                let _ = self.despawn_mesh_entity(entity_id);
                self.trashed_backups.insert(entity_id, backup);
                return Err(err);
            }
        }
        self.publish_dirty = true;
        Ok(())
    }

    /// Spawn a live Empty / Box / Sphere node created via `EditCreateNode` (S13).
    pub fn spawn_created_node(
        &mut self,
        entity_id: u32,
        parent_entity_id: u32,
        pose: [f64; 10],
        flags: u32,
        half_extent: f32,
        primitive_kind: u32,
    ) -> Result<(), &'static str> {
        if entity_id == 0 || alchemy_protocol::scene_entry_is_user_root(entity_id) {
            return Err("invalid created entity id");
        }
        if self.entity_rows.contains_key(&entity_id)
            || self.meshes.contains(&entity_id)
            || self.boxes.entity_ids.contains(&entity_id)
            || self.empty_nodes.contains(&entity_id)
        {
            return Err("created entity id already exists in physics");
        }
        if parent_entity_id != 0 && !self.entity_rows.contains_key(&parent_entity_id) {
            return Err("parent entity missing in physics");
        }
        if !pose.iter().all(|v| v.is_finite()) || pose[7] <= 0.0 || pose[8] <= 0.0 || pose[9] <= 0.0
        {
            return Err("invalid created node pose");
        }
        let pos = [pose[0], pose[1], pose[2]];
        let rot = [
            pose[3] as f32,
            pose[4] as f32,
            pose[5] as f32,
            pose[6] as f32,
        ];
        let scale = [pose[7] as f32, pose[8] as f32, pose[9] as f32];
        let can_grab = alchemy_protocol::scene_entry_grabbable(flags);

        let handle =
            if primitive_kind == alchemy_protocol::primitive_kind::EMPTY || half_extent <= 0.0 {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(pos, rot, scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.empty_nodes.insert(entity_id);
                h
            } else {
                let h = self.world.curr.alloc_row();
                let inv_mass = if can_grab { 1.0 } else { 0.0 };
                let xf = xf_at(pos, rot, scale, inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                let shape_type = if primitive_kind == alchemy_protocol::primitive_kind::SPHERE {
                    ColliderShape::SPHERE
                } else {
                    ColliderShape::BOX
                };
                self.world.curr.colliders[h.row_id as usize] = ColliderShape {
                    shape_type,
                    extents: [half_extent, half_extent, half_extent],
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if can_grab {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.boxes.entity_ids.push(entity_id);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(half_extent);
                h
            };

        xpbd::sync_prev_capacity(&mut self.world);
        let row = handle.row_id as usize;
        if row < self.world.prev.len() {
            self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
        }
        self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        self.colors.insert(entity_id, (0.85, 0.85, 0.9, 1.0));
        self.scene_flags.insert(entity_id, flags);
        self.scales.insert(entity_id, scale);
        self.entity_rows.insert(entity_id, handle);
        self.ensure_topo_len();
        if row < self.local_transforms.len() {
            self.local_transforms[row] = self.world.curr.world_transforms[row];
        }
        if parent_entity_id != 0 {
            if let Err(err) = self.queue_live_reparent(entity_id, parent_entity_id) {
                let _ = self.despawn_mesh_entity(entity_id);
                return Err(err);
            }
        }
        // Empty hierarchy slots must hit the dirty wire (s-736 ObjectRoot Frame gap).
        self.world.curr.mark_dirty(handle.row_id);
        self.publish_dirty = true;
        Ok(())
    }

    /// Compensating rollback for a created node if the tick barrier fails (S13).
    pub fn rollback_created_node(&mut self, entity_id: u32) {
        let _ = self.despawn_mesh_entity(entity_id);
    }

    /// Sorted entity IDs of live Empty nodes (used for deterministic `RenderFrame` emission; S13).
    pub fn empty_node_entity_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.empty_nodes.iter().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// True when any Empty node is registered (cheap gate before store-backed pending poll).
    #[inline]
    pub fn has_empty_nodes(&self) -> bool {
        !self.empty_nodes.is_empty()
    }

    /// True when some Empty still needs Collider→Cuboid / ObjectRoot promote polling (s-728 / s-735).
    ///
    /// Empties under an **already projected** ObjectRoot are idle (transform-only / asset
    /// slots) and must **not** keep `sync_procedural_box_projection` on every tick.
    pub fn has_pending_procedural_box_empties(
        &self,
        store: &alchemy_shared_sim::SceneStore,
    ) -> bool {
        for &eid in &self.empty_nodes {
            if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) || !store.is_live(eid) {
                continue;
            }
            if let Some(root) = alchemy_shared_sim::entity_enclosing_object_root(store, eid) {
                if self.component_projected_boxes.contains(&root) {
                    continue;
                }
                // ObjectRoot scope exists but Cuboid not projected yet — keep polling.
                return true;
            }
            // Phase1 (no ObjectRoot): any Empty may still receive Attach → promote.
            return true;
        }
        false
    }

    /// Spawn a full subtree Prefab (Empty / Primitive / Mesh nodes + hierarchy) atomically (S13).
    pub fn spawn_prefab_subtree(
        &mut self,
        plan: &alchemy_shared_sim::DuplicatePlan,
        poses: &[(u32, alchemy_shared_sim::PrefabNodeTrs)],
        offset: [f64; 3],
        metas: &[crate::live_edit::PrefabSpawnPhysicsMeta],
    ) -> Result<(), &'static str> {
        if !offset.iter().all(|v| v.is_finite()) {
            return Err("non-finite prefab offset");
        }
        if plan.nodes.is_empty()
            || plan.nodes.len() != poses.len()
            || plan.nodes.len() != metas.len()
        {
            return Err("mismatched prefab plan lengths");
        }
        let mut new_ids: HashSet<u32> = HashSet::with_capacity(plan.nodes.len());
        for node in &plan.nodes {
            if node.entity_id == 0
                || alchemy_protocol::scene_entry_is_user_root(node.entity_id)
                || !new_ids.insert(node.entity_id)
                || self.entity_rows.contains_key(&node.entity_id)
                || self.meshes.contains(&node.entity_id)
                || self.boxes.entity_ids.contains(&node.entity_id)
                || self.empty_nodes.contains(&node.entity_id)
            {
                return Err("invalid or colliding prefab entity id");
            }
        }
        for node in &plan.nodes {
            if let Some(p) = node.parent {
                if !self.entity_rows.contains_key(&p) && !new_ids.contains(&p) {
                    return Err("prefab parent missing in physics");
                }
            }
        }
        let pose_by_new: HashMap<u32, alchemy_shared_sim::PrefabNodeTrs> =
            poses.iter().copied().collect();
        let meta_by_new: HashMap<u32, crate::live_edit::PrefabSpawnPhysicsMeta> =
            metas.iter().map(|&m| (m.entity_id, m)).collect();

        let mut spawned: Vec<u32> = Vec::with_capacity(plan.nodes.len());
        for node in &plan.nodes {
            let Some(&trs) = pose_by_new.get(&node.entity_id) else {
                for id in spawned.into_iter().rev() {
                    let _ = self.despawn_mesh_entity(id);
                }
                return Err("missing prefab node pose");
            };
            let Some(&crate::live_edit::PrefabSpawnPhysicsMeta {
                flags,
                half_extent,
                primitive_kind,
                is_mesh,
                color,
                ..
            }) = meta_by_new.get(&node.entity_id)
            else {
                for id in spawned.into_iter().rev() {
                    let _ = self.despawn_mesh_entity(id);
                }
                return Err("missing prefab node metadata");
            };
            let world_pos = [
                trs.translation[0] + offset[0],
                trs.translation[1] + offset[1],
                trs.translation[2] + offset[2],
            ];
            if !world_pos.iter().all(|v| v.is_finite()) {
                for id in spawned.into_iter().rev() {
                    let _ = self.despawn_mesh_entity(id);
                }
                return Err("non-finite prefab world position");
            }
            if is_mesh {
                let entry = SceneEntry {
                    entity_id: node.entity_id,
                    blake3: "0".repeat(64),
                    x: world_pos[0],
                    y: world_pos[1],
                    z: world_pos[2],
                    half_extent: 0.0,
                    flags,
                    r: color[0],
                    g: color[1],
                    b: color[2],
                    a: color[3],
                    qx: trs.rotation[0],
                    qy: trs.rotation[1],
                    qz: trs.rotation[2],
                    qw: trs.rotation[3],
                    sx: trs.scale[0],
                    sy: trs.scale[1],
                    sz: trs.scale[2],
                    parent_entity_id: 0,
                };
                if !self.spawn_mesh_entry(&entry) {
                    for id in spawned.into_iter().rev() {
                        let _ = self.despawn_mesh_entity(id);
                    }
                    return Err("failed to spawn prefab mesh node");
                }
            } else {
                let pose = [
                    world_pos[0],
                    world_pos[1],
                    world_pos[2],
                    trs.rotation[0],
                    trs.rotation[1],
                    trs.rotation[2],
                    trs.rotation[3],
                    trs.scale[0],
                    trs.scale[1],
                    trs.scale[2],
                ];
                if let Err(err) = self.spawn_created_node(
                    node.entity_id,
                    0,
                    pose,
                    flags,
                    half_extent,
                    primitive_kind,
                ) {
                    for id in spawned.into_iter().rev() {
                        let _ = self.despawn_mesh_entity(id);
                    }
                    return Err(err);
                }
                self.colors
                    .insert(node.entity_id, (color[0], color[1], color[2], color[3]));
            }
            spawned.push(node.entity_id);
        }

        let saved_parents_dirty = self.frame_bridge.parents_dirty;
        let saved_pending_parents = self.frame_bridge.pending_parents.clone();
        let saved_teleports = self.pending_teleport_rows.clone();
        for node in &plan.nodes {
            if let Some(parent_id) = node.parent {
                if let Err(err) = self.queue_live_reparent(node.entity_id, parent_id) {
                    self.frame_bridge.parents_dirty = saved_parents_dirty;
                    self.frame_bridge.pending_parents = saved_pending_parents;
                    self.pending_teleport_rows = saved_teleports;
                    for id in spawned.into_iter().rev() {
                        let _ = self.despawn_mesh_entity(id);
                    }
                    return Err(err);
                }
            }
        }
        self.publish_dirty = true;
        Ok(())
    }

    pub fn despawn_mesh_entity(&mut self, entity_id: u32) -> bool {
        let removed = self.despawn_mesh_entity_inner(entity_id);
        if removed {
            self.logic_base_poses.remove(&entity_id);
        }
        removed
    }

    fn despawn_mesh_entity_inner(&mut self, entity_id: u32) -> bool {
        if let Some(pos) = self.meshes.iter().position(|&id| id == entity_id) {
            let Some(handle) = self.entity_rows.remove(&entity_id) else {
                self.meshes.remove(pos);
                self.colors.remove(&entity_id);
                self.scales.remove(&entity_id);
                return false;
            };
            if self.world.curr.tombstone(handle).is_err() {
                self.entity_rows.insert(entity_id, handle);
                return false;
            }
            self.meshes.remove(pos);
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            xpbd::sync_prev_capacity(&mut self.world);
            self.publish_dirty = true;
            return true;
        }
        // S12: also allow despawning cuboid entities (e.g., unsaved Box duplicates).
        if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
            let Some(handle) = self.entity_rows.remove(&entity_id) else {
                return false;
            };
            if self.world.curr.tombstone(handle).is_err() {
                self.entity_rows.insert(entity_id, handle);
                return false;
            }
            // Detach any active grab referencing this box and shift higher indices down.
            for slot in 0..self.slot_count {
                if let Some(g) = self.grabs[slot] {
                    if g.index == pos {
                        self.release_grab(slot);
                    }
                }
            }
            self.boxes.entity_ids.remove(pos);
            self.boxes.grabbable.remove(pos);
            self.boxes.half_extents.remove(pos);
            self.component_projected_boxes.remove(&entity_id);
            for slot_grab in &mut self.grabs {
                if let Some(g) = slot_grab.as_mut() {
                    if g.index > pos {
                        g.index -= 1;
                    }
                }
            }
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            xpbd::sync_prev_capacity(&mut self.world);
            self.publish_dirty = true;
            return true;
        }
        // S13: also allow despawning empty transform nodes.
        if self.empty_nodes.remove(&entity_id) {
            if let Some(handle) = self.entity_rows.remove(&entity_id) {
                let _ = self.world.curr.tombstone(handle);
            }
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            xpbd::sync_prev_capacity(&mut self.world);
            self.publish_dirty = true;
            return true;
        }
        false
    }

    /// Promote empty transform nodes / refresh cuboid grab+size from SceneStore components (s-715 / s-735).
    ///
    /// When an enabled `BoxCollider` appears under a live ObjectRoot (or on the collider
    /// entity itself when no ObjectRoot), promote the **ObjectRoot / promote target** into
    /// [`CuboidBoxes`] so Grab moves the whole object. Size comes from the first sized
    /// BoxCollider in the ObjectRoot **exclusive** scope
    /// ([`alchemy_shared_sim::entity_object_root_collider_half_extent`]; nested child
    /// ObjectRoots are cut). Grab requires exclusive-scope (or Phase1 same-entity)
    /// `Grabbable` + `BoxCollider`. Losing all sized colliders that promote to this
    /// target demotes entities tracked in [`Self::component_projected_boxes`] back to empty.
    pub fn sync_procedural_box_projection(&mut self, store: &alchemy_shared_sim::SceneStore) {
        let mut ids: Vec<u32> = store.entity_ids().to_vec();
        ids.sort_unstable();

        // Pass 1: demote before index-based updates so remove() cannot stale a map.
        // Keep a projected eid only while some sized BoxCollider still promotes to it
        // (late ObjectRoot attach / ObjectRoot detach must not leave dual Cuboids).
        let mut valid_promote: HashSet<u32> = HashSet::new();
        for &eid in &ids {
            if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) || !store.is_live(eid) {
                continue;
            }
            if !alchemy_shared_sim::entity_has_enabled_kind(
                store,
                eid,
                alchemy_shared_sim::ComponentKind::BoxCollider,
            ) {
                continue;
            }
            let Some(half_extents) =
                alchemy_shared_sim::entity_procedural_box_half_extents(store, eid)
            else {
                continue;
            };
            let he = alchemy_shared_sim::uniform_half_extent(half_extents);
            if !(he.is_finite() && he > 0.0) {
                continue;
            }
            valid_promote.insert(alchemy_shared_sim::entity_procedural_box_promote_target(
                store, eid,
            ));
        }
        let mut demote: Vec<u32> = Vec::new();
        for &eid in &ids {
            if !self.component_projected_boxes.contains(&eid) {
                continue;
            }
            if !valid_promote.contains(&eid) {
                demote.push(eid);
            }
        }
        for eid in demote {
            self.demote_component_projected_box(eid);
        }

        // Pass 2: promote / refresh with a fresh index after demotions.
        // Mutated when a new promote lands so later colliders under the same
        // ObjectRoot can refresh size/grab in the same pass (s-735).
        let mut box_index: HashMap<u32, usize> = self
            .boxes
            .entity_ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        for eid in ids {
            if eid == 0
                || alchemy_protocol::scene_entry_is_user_root(eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
            {
                // Collider owner must be physics-mapped; promote target is checked below.
                continue;
            }
            if self.meshes.contains(&eid) {
                // Collider owner that is already a mesh asset cannot drive promote.
                continue;
            }
            let has_collider = alchemy_shared_sim::entity_has_enabled_kind(
                store,
                eid,
                alchemy_shared_sim::ComponentKind::BoxCollider,
            );
            if !has_collider {
                continue;
            }
            // Collider owner must itself have a readable Size (gate before promote).
            let Some(owner_half) =
                alchemy_shared_sim::entity_procedural_box_half_extents(store, eid)
            else {
                continue;
            };
            let owner_he = alchemy_shared_sim::uniform_half_extent(owner_half);
            if !(owner_he.is_finite() && owner_he > 0.0) {
                continue;
            }
            // s-735: Cuboid / Grab move target is ObjectRoot when present.
            // Cuboid Size uses exclusive-scope BFS (same helper as client hit).
            let promote_eid = alchemy_shared_sim::entity_procedural_box_promote_target(store, eid);
            if !store.is_live(promote_eid)
                || !self.entity_rows.contains_key(&promote_eid)
                || self.meshes.contains(&promote_eid)
            {
                continue;
            }
            let Some(he) =
                alchemy_shared_sim::entity_object_root_collider_half_extent(store, promote_eid)
            else {
                continue;
            };
            let can_grab = alchemy_shared_sim::entity_component_grabbable(store, promote_eid);

            if self.empty_nodes.contains(&promote_eid) {
                let Some(&handle) = self.entity_rows.get(&promote_eid) else {
                    continue;
                };
                let row = handle.row_id as usize;
                if row >= self.world.curr.len() {
                    continue;
                }
                self.empty_nodes.remove(&promote_eid);
                self.world.curr.colliders[row] = ColliderShape {
                    shape_type: ColliderShape::BOX,
                    extents: [he, he, he],
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if can_grab {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                    self.world.curr.world_transforms[row].inv_mass = 1.0;
                } else {
                    self.world.curr.world_transforms[row].inv_mass = 0.0;
                }
                self.world.curr.readiness[row] = mask;
                // Ensure ObjectRoot Cuboid is re-emitted on the wire even if the client
                // missed the earlier Empty upsert (s-736 Grab needs move-target Frame pose).
                self.world.curr.mark_dirty(handle.row_id);
                let new_idx = self.boxes.entity_ids.len();
                self.boxes.entity_ids.push(promote_eid);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(he);
                self.component_projected_boxes.insert(promote_eid);
                box_index.insert(promote_eid, new_idx);
                self.write_component_grab_flags(promote_eid, can_grab);
                self.publish_dirty = true;
                continue;
            }

            if let Some(&idx) = box_index.get(&promote_eid) {
                self.boxes.half_extents[idx] = he;
                self.boxes.grabbable[idx] = can_grab;
                if let Some(&handle) = self.entity_rows.get(&promote_eid) {
                    let row = handle.row_id as usize;
                    if row < self.world.curr.len() {
                        self.world.curr.colliders[row].extents = [he, he, he];
                        if can_grab {
                            self.world.curr.readiness[row] =
                                self.world.curr.readiness[row].with_bits(ReadinessMask::DYNAMIC);
                            if self.world.curr.world_transforms[row].inv_mass <= 0.0 {
                                self.world.curr.world_transforms[row].inv_mass = 1.0;
                            }
                        } else {
                            self.world.curr.readiness[row] =
                                self.world.curr.readiness[row].without_bits(ReadinessMask::DYNAMIC);
                            self.world.curr.world_transforms[row].inv_mass = 0.0;
                        }
                    }
                }
                self.write_component_grab_flags(promote_eid, can_grab);
                self.publish_dirty = true;
            }
        }
    }

    fn write_component_grab_flags(&mut self, eid: u32, can_grab: bool) {
        let mut flags = self.scene_flags.get(&eid).copied().unwrap_or(0);
        if can_grab {
            flags |= alchemy_protocol::SCENE_FLAG_GRABBABLE;
        } else {
            flags &= !alchemy_protocol::SCENE_FLAG_GRABBABLE;
        }
        self.scene_flags.insert(eid, flags);
    }

    /// Undo empty→box promote when no sized BoxCollider still promotes to this eid (s-715 / s-735).
    fn demote_component_projected_box(&mut self, entity_id: u32) {
        if !self.component_projected_boxes.remove(&entity_id) {
            return;
        }
        let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) else {
            return;
        };
        for slot in 0..self.slot_count {
            if let Some(g) = self.grabs[slot] {
                if g.index == pos {
                    self.release_grab(slot);
                }
            }
        }
        self.boxes.entity_ids.remove(pos);
        self.boxes.grabbable.remove(pos);
        self.boxes.half_extents.remove(pos);
        for slot_grab in &mut self.grabs {
            if let Some(g) = slot_grab.as_mut() {
                if g.index > pos {
                    g.index -= 1;
                }
            }
        }
        if let Some(&handle) = self.entity_rows.get(&entity_id) {
            let row = handle.row_id as usize;
            if row < self.world.curr.len() {
                self.world.curr.colliders[row] = ColliderShape::default();
                self.world.curr.readiness[row] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.world_transforms[row].inv_mass = 0.0;
            }
        }
        self.empty_nodes.insert(entity_id);
        let mut flags = self.scene_flags.get(&entity_id).copied().unwrap_or(0);
        flags &= !alchemy_protocol::SCENE_FLAG_GRABBABLE;
        self.scene_flags.insert(entity_id, flags);
        self.publish_dirty = true;
    }

    /// Snapshot current wire-format pose for `entity_id` (used at Duplicate barrier Ok; S12).
    pub fn wire_entity_pose(&self, entity_id: u32) -> Option<alchemy_protocol::Entity> {
        let handle = self.entity_rows.get(&entity_id)?;
        let idx = handle.row_id as usize;
        if idx >= self.world.curr.len() {
            return None;
        }
        let xf = &self.world.curr.world_transforms[idx];
        let (r, g, b, a) = self.color_for(entity_id);
        Some(alchemy_protocol::Entity {
            id: entity_id,
            x: xf.position[0],
            y: xf.position[1],
            z: xf.position[2],
            r,
            g,
            b,
            a,
            qx: f64::from(xf.rotation[0]),
            qy: f64::from(xf.rotation[1]),
            qz: f64::from(xf.rotation[2]),
            qw: f64::from(xf.rotation[3]),
            sx: f64::from(xf.scale[0]),
            sy: f64::from(xf.scale[1]),
            sz: f64::from(xf.scale[2]),
            holder: ENTITY_HOLDER_NONE,
        })
    }

    pub fn spawn_mesh_entry(&mut self, entry: &SceneEntry) -> bool {
        if classify_scene_entry(entry) != EntityKind::Mesh {
            return false;
        }
        if self.meshes.contains(&entry.entity_id)
            || self.boxes.entity_ids.contains(&entry.entity_id)
            || self.entity_rows.contains_key(&entry.entity_id)
        {
            return false;
        }
        let handle = alloc_dynamic_sphere(
            &mut self.world,
            [entry.x, entry.y, entry.z],
            entry_quat_xyzw(entry),
            entry_scale_f32(entry),
            entry.entity_id,
            PHYS_BALL_RADIUS,
            true,
        );
        xpbd::sync_prev_capacity(&mut self.world);
        let i = handle.row_id as usize;
        if i < self.world.prev.len() {
            self.world.prev.world_transforms[i] = self.world.curr.world_transforms[i];
        }
        // Spawn at rest — no demo kick (#404; take-out must not inherit host drift).
        self.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
        self.colors
            .insert(entry.entity_id, scene_entry_color_rgba(entry));
        self.scene_flags.insert(entry.entity_id, entry.flags);
        self.scales.insert(entry.entity_id, entry_scale_f32(entry));
        self.entity_rows.insert(entry.entity_id, handle);
        self.meshes.push(entry.entity_id);
        // Grow topo with new roots; do not wipe existing creative parents.
        self.ensure_topo_len();
        // x00eb: no pending_teleport — fresh rows rely on pack ABA (Prev←Curr).
        // Reparent/warp on an existing row still goes through `queue_teleport_row`.
        self.publish_dirty = true;
        true
    }

    /// Clone physics bodies + hierarchy for a live [`alchemy_shared_sim::DuplicatePlan`] (S11).
    ///
    /// Validates every source/target ID and offset up front so failures are fail-closed
    /// without mutating physics state.
    pub fn spawn_duplicate_subtree(
        &mut self,
        plan: &alchemy_shared_sim::DuplicatePlan,
        offset: [f64; 3],
    ) -> Result<(), &'static str> {
        if !offset.iter().all(|v| v.is_finite()) {
            return Err("non-finite duplicate offset");
        }
        if plan.remap.entity_map.is_empty() || plan.nodes.len() != plan.remap.entity_map.len() {
            return Err("empty or mismatched duplicate plan");
        }

        let mut new_ids: HashSet<u32> = HashSet::with_capacity(plan.remap.entity_map.len());
        let mut sources: Vec<(u32, u32, bool, Option<usize>)> =
            Vec::with_capacity(plan.remap.entity_map.len());

        for &(old_id, new_id) in &plan.remap.entity_map {
            if old_id == 0
                || new_id == 0
                || alchemy_protocol::scene_entry_is_user_root(old_id)
                || alchemy_protocol::scene_entry_is_user_root(new_id)
            {
                return Err("invalid duplicate entity id");
            }
            if !new_ids.insert(new_id) {
                return Err("duplicate target entity id");
            }
            if self.entity_rows.contains_key(&new_id)
                || self.meshes.contains(&new_id)
                || self.boxes.entity_ids.contains(&new_id)
            {
                return Err("target entity already exists");
            }
            let Some(&old_handle) = self.entity_rows.get(&old_id) else {
                return Err("source entity missing in physics");
            };
            let old_idx = old_handle.row_id as usize;
            if old_idx >= self.world.curr.world_transforms.len() {
                return Err("source row oob");
            }
            let p = self.world.curr.world_transforms[old_idx].position;
            if !(p[0] + offset[0]).is_finite()
                || !(p[1] + offset[1]).is_finite()
                || !(p[2] + offset[2]).is_finite()
            {
                return Err("non-finite duplicate position");
            }
            let is_mesh = self.meshes.contains(&old_id);
            let is_empty = !is_mesh && self.empty_nodes.contains(&old_id);
            let box_idx = if is_mesh || is_empty {
                None
            } else {
                self.boxes.entity_ids.iter().position(|&id| id == old_id)
            };
            if !is_mesh && !is_empty && box_idx.is_none() {
                return Err("source entity is neither mesh, box, nor empty");
            }
            sources.push((old_id, new_id, is_mesh, box_idx));
        }

        for node in &plan.nodes {
            if let Some(parent_id) = node.parent {
                if !self.entity_rows.contains_key(&parent_id) && !new_ids.contains(&parent_id) {
                    return Err("duplicate parent missing in physics");
                }
            }
        }

        // All preconditions verified — materialize rows in deterministic topological order.
        for &(old_id, new_id, is_mesh, box_idx) in &sources {
            let old_handle = self.entity_rows[&old_id];
            let old_xf = self.world.curr.world_transforms[old_handle.row_id as usize];
            let new_pos = [
                old_xf.position[0] + offset[0],
                old_xf.position[1] + offset[1],
                old_xf.position[2] + offset[2],
            ];
            let rot = old_xf.rotation;
            let scale = self.scale_for(old_id);
            let color = self.color_for(old_id);
            let flags = self.scene_flags.get(&old_id).copied().unwrap_or(0);

            let handle = if is_mesh {
                let h = alloc_dynamic_sphere(
                    &mut self.world,
                    new_pos,
                    rot,
                    scale,
                    new_id,
                    PHYS_BALL_RADIUS,
                    true,
                );
                self.meshes.push(new_id);
                h
            } else if let Some(b_idx) = box_idx {
                let he = self.boxes.half_extents[b_idx];
                let can_grab = self.boxes.grabbable[b_idx];
                let h = self.world.curr.alloc_row();
                let inv_mass = if can_grab { 1.0 } else { 0.0 };
                let xf = xf_at(new_pos, rot, scale, inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape {
                    shape_type: ColliderShape::BOX,
                    extents: [he, he, he],
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if can_grab {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = new_id;
                self.boxes.entity_ids.push(new_id);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(he);
                h
            } else {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(new_pos, rot, scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = new_id;
                self.empty_nodes.insert(new_id);
                h
            };

            xpbd::sync_prev_capacity(&mut self.world);
            let row = handle.row_id as usize;
            if row < self.world.prev.len() {
                self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
            }
            self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
            self.colors.insert(new_id, color);
            self.scene_flags.insert(new_id, flags);
            self.scales.insert(new_id, scale);
            self.entity_rows.insert(new_id, handle);
            self.ensure_topo_len();
            if row < self.local_transforms.len() {
                self.local_transforms[row] = self.world.curr.world_transforms[row];
            }
        }

        let saved_parents_dirty = self.frame_bridge.parents_dirty;
        let saved_pending_parents = self.frame_bridge.pending_parents.clone();
        let saved_teleports = self.pending_teleport_rows.clone();
        for node in &plan.nodes {
            if let Some(parent_id) = node.parent {
                if let Err(err) = self.queue_live_reparent(node.entity_id, parent_id) {
                    self.frame_bridge.parents_dirty = saved_parents_dirty;
                    self.frame_bridge.pending_parents = saved_pending_parents;
                    self.pending_teleport_rows = saved_teleports;
                    self.rollback_duplicate_entities(&plan.remap.entity_map);
                    return Err(err);
                }
            }
        }

        self.publish_dirty = true;
        Ok(())
    }

    /// Compensating rollback for duplicated physics entities if the tick barrier fails (S11).
    pub fn rollback_duplicate_entities(&mut self, entity_map: &[(u32, u32)]) {
        for &(_, new_id) in entity_map.iter().rev() {
            if let Some(pos) = self.meshes.iter().position(|&id| id == new_id) {
                self.meshes.remove(pos);
            }
            if self.boxes.entity_ids.last().copied() == Some(new_id) {
                self.boxes.entity_ids.pop();
                self.boxes.grabbable.pop();
                self.boxes.half_extents.pop();
            } else if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == new_id) {
                self.boxes.entity_ids.remove(pos);
                self.boxes.grabbable.remove(pos);
                self.boxes.half_extents.remove(pos);
                // Keep active grab indices valid if an interior box was ever removed.
                for slot_grab in &mut self.grabs {
                    if let Some(g) = slot_grab.as_mut() {
                        if g.index == pos {
                            *slot_grab = None;
                        } else if g.index > pos {
                            g.index -= 1;
                        }
                    }
                }
            }
            self.empty_nodes.remove(&new_id);
            if let Some(handle) = self.entity_rows.remove(&new_id) {
                let _ = self.world.curr.tombstone(handle);
            }
            self.colors.remove(&new_id);
            self.scene_flags.remove(&new_id);
            self.scales.remove(&new_id);
        }
        xpbd::sync_prev_capacity(&mut self.world);
        self.publish_dirty = true;
    }

    pub fn mesh_pose_for(&self, entity_id: u32) -> Option<((f32, f32, f32), [f32; 4])> {
        if !self.meshes.contains(&entity_id) {
            return None;
        }
        let handle = self.entity_rows.get(&entity_id)?;
        Some(self.pose_from_row(handle.row_id))
    }

    /// World pose for an Empty / transform-only node (s-736 hierarchy slots).
    ///
    /// Full-scan Frame publish must not reuse [`Self::mesh_pose_for`] — that gate requires
    /// `meshes` membership and silently drops every Empty (ObjectRoot before Cuboid promote,
    /// `view`/`render` slots, etc.).
    pub fn empty_pose_for(&self, entity_id: u32) -> Option<((f32, f32, f32), [f32; 4])> {
        if !self.empty_nodes.contains(&entity_id) {
            return None;
        }
        let handle = self.entity_rows.get(&entity_id)?;
        Some(self.pose_from_row(handle.row_id))
    }

    pub fn color_for(&self, entity_id: u32) -> (f32, f32, f32, f32) {
        self.colors
            .get(&entity_id)
            .copied()
            .unwrap_or((1.0, 1.0, 1.0, 1.0))
    }

    pub fn scale_for(&self, entity_id: u32) -> [f32; 3] {
        self.scales
            .get(&entity_id)
            .copied()
            .unwrap_or([1.0, 1.0, 1.0])
    }

    pub fn user_root_entity_id(slot: usize) -> u32 {
        USER_ROOT_ENTITY_FIRST + slot as u32
    }

    fn entity_index(&self, entity_id: u32) -> Option<usize> {
        self.entity_index_for_grab_diag(entity_id)
    }

    /// Public for host_loop pre-grab promote (s-736); same filter as Grab start.
    pub fn entity_index_for_grab_diag(&self, entity_id: u32) -> Option<usize> {
        self.boxes
            .entity_ids
            .iter()
            .position(|&id| id == entity_id)
            .filter(|&i| self.boxes.grabbable.get(i).copied().unwrap_or(false))
    }

    pub fn loco_mode(&self) -> LocoMode {
        self.loco_mode
    }

    /// One fixed 60Hz XPBD tick + Prev/Curr publish (unit tests; production uses [`Self::step_dt`]).
    #[cfg(test)]
    pub fn step(&mut self) {
        let _ = self.step_dt(DEFAULT_DT as f32);
    }

    pub fn apply_user_intent(&mut self, slot: usize, mx: f32, my: f32, mz: f32, dt: f32) {
        if slot >= self.user_root_slot_count() {
            return;
        }
        let (mx, my, mz) = crate::finite::clamp_move_vector(mx, my, mz);
        let speed = self.move_speed;
        let Some(handle) = self.user_root_rows[slot] else {
            return;
        };
        let idx = handle.row_id as usize;
        let mut xf = self.world.curr.world_transforms[idx];
        let t = xf.position;
        match self.loco_mode {
            LocoMode::Noclip | LocoMode::Fly => {
                xf.position = [
                    t[0] + (mx * speed * dt) as f64,
                    t[1] + (my * speed * dt) as f64,
                    t[2] + (mz * speed * dt) as f64,
                ];
            }
            LocoMode::Walk => {
                xf.position = [
                    t[0] + (mx * speed * dt) as f64,
                    t[1],
                    t[2] + (mz * speed * dt) as f64,
                ];
            }
        }
        // Neutral stick (`overlay.active` stays true) must not defeat idle publish skip.
        let moved = xf.position != t;
        if moved && xf.is_finite() {
            let _ = self.world.curr.set_transform(handle.row_id, xf);
            if idx < self.world.prev.len() {
                self.world.prev.world_transforms[idx] = xf;
            }
            self.publish_dirty = true;
        }
    }

    /// Test helper: teleport a user_root without Intent (pass_held distance setup).
    #[cfg(test)]
    pub fn teleport_user_root(&mut self, slot: usize, t: (f32, f32, f32)) {
        if slot >= self.slot_count {
            return;
        }
        let Some(handle) = self.user_root_rows[slot] else {
            return;
        };
        let idx = handle.row_id as usize;
        let mut xf = self.world.curr.world_transforms[idx];
        xf.position = [t.0 as f64, t.1 as f64, t.2 as f64];
        let _ = self.world.curr.set_transform(handle.row_id, xf);
        if idx < self.world.prev.len() {
            self.world.prev.world_transforms[idx] = xf;
        }
        self.queue_teleport_row(handle.row_id);
        self.publish_dirty = true;
    }

    pub fn moving_pose(&self) -> ((f32, f32, f32), [f32; 4]) {
        let Some(id) = self.meshes.first().copied() else {
            return ((0.0, 5.0, 0.0), [0.0, 0.0, 0.0, 1.0]);
        };
        self.mesh_pose_for(id)
            .unwrap_or(((0.0, 5.0, 0.0), [0.0, 0.0, 0.0, 1.0]))
    }

    pub fn user_root_pose(&self, slot: usize) -> ((f32, f32, f32), [f32; 4]) {
        let fallback = (
            if slot < USER_ROOT_SLOTS_MAX {
                self.user_root_spawns[slot]
            } else {
                (0.0, 1.6, 6.0)
            },
            [0.0, 0.0, 0.0, 1.0],
        );
        if slot >= self.slot_count {
            return fallback;
        }
        self.user_root_rows[slot]
            .map(|h| self.pose_from_row(h.row_id))
            .unwrap_or(fallback)
    }

    pub fn box_pose(&self, index: usize) -> ((f32, f32, f32), [f32; 4]) {
        let he = self.boxes.half_extents.get(index).copied().unwrap_or(0.25);
        let Some(&id) = self.boxes.entity_ids.get(index) else {
            return ((0.0, he, 0.0), [0.0, 0.0, 0.0, 1.0]);
        };
        self.entity_rows
            .get(&id)
            .map(|h| self.pose_from_row(h.row_id))
            .unwrap_or(((0.0, he, 0.0), [0.0, 0.0, 0.0, 1.0]))
    }

    fn pose_from_row(&self, row_id: u32) -> ((f32, f32, f32), [f32; 4]) {
        let idx = row_id as usize;
        let xf = &self.world.curr.world_transforms[idx];
        (
            (
                xf.position[0] as f32,
                xf.position[1] as f32,
                xf.position[2] as f32,
            ),
            xf.rotation,
        )
    }

    pub fn moving_translation(&self) -> (f32, f32, f32) {
        self.moving_pose().0
    }

    pub fn user_root_translation(&self, slot: usize) -> (f32, f32, f32) {
        self.user_root_pose(slot).0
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

#[cfg(test)]
fn test_world() -> PhysicsWorld {
    PhysicsWorld::from_entries(
        &demo_entries_for_test(),
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_state::SimStateImportKind;

    #[test]
    fn physics_world_stays_stack_thin() {
        // Size ceiling is compile-time (`PHYSICS_WORLD_STACK_BUDGET`); this only
        // checks the niche and prints the live size if that regresses.
        assert_eq!(
            std::mem::size_of::<Option<Box<HostMvccState>>>(),
            std::mem::size_of::<usize>(),
            "mvcc must stay niche-optimized Option<Box<_>> (PhysicsWorld is {} bytes, budget {})",
            std::mem::size_of::<PhysicsWorld>(),
            PHYSICS_WORLD_STACK_BUDGET,
        );
    }

    #[test]
    fn epoch_step_dt_hot_grow_bounded_after_warmup() {
        // x0106: host EpochXpbd `step_dt` (publish + commit) records 0 counted Vec grows/tick
        // after capacity warmup. Do not retain Ring3 Arc faces across ticks so recycle works.
        let mut world = test_world();
        assert_eq!(world.backend, SimBackendKind::EpochXpbd);
        for _ in 0..32 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        let misses_before = world.publish_recycle_misses;
        for tick in 1u32..=500 {
            let _ = world.step_dt(DEFAULT_DT as f32);
            assert_eq!(
                world.world.hot_grows.tick_grows(),
                0,
                "tick {tick} hot grows {}",
                world.world.hot_grows.tick_grows()
            );
        }
        // No external Ring3 holders in this fixture → recycle should succeed after warmup.
        assert_eq!(
            world.publish_recycle_misses, misses_before,
            "unexpected recycle misses under non-holding test"
        );
    }

    #[test]
    fn publish_recycle_misses_when_ring3_holds_curr() {
        // Positive: retaining `load_curr()` keeps the Curr Arc alive → recycle miss ≥1.
        // Force `publish_dirty` each tick so idle `moved==false` cannot skip publish.
        let mut world = test_world();
        for _ in 0..8 {
            world.publish_dirty = true;
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        let held = world.snapshots().load_curr();
        let misses_before = world.publish_recycle_misses;
        let publishes_before = world.publishes;
        for _ in 0..5 {
            world.publish_dirty = true;
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        assert!(
            world.publishes > publishes_before,
            "forced publish_dirty must advance publishes: before={publishes_before} after={}",
            world.publishes
        );
        assert!(
            world.publish_recycle_misses > misses_before,
            "holding load_curr must increase recycle misses: before={misses_before} after={}",
            world.publish_recycle_misses
        );
        drop(held);
    }

    #[test]
    fn sheet_arena_sync_observability_updates_on_publish() {
        // x0116: publish path records sync ran; idle skip (moved==false) clears ran/us/rows.
        let mut world = test_world();
        world.publish_dirty = true;
        let _ = world.step_dt(DEFAULT_DT as f32);
        assert!(
            world.last_sheet_arena_sync_ran,
            "forced publish must run Sheet→Arena sync"
        );
        // Empty active set → poses cannot differ / no grab / no ground → idle skip.
        world.world.curr.clear_dirty();
        world.world.curr.readiness.fill(ReadinessMask(0));
        world.publish_dirty = false;
        let _ = world.step_dt(DEFAULT_DT as f32);
        assert!(
            !world.last_sheet_arena_sync_ran,
            "idle tick must not mark Sheet→Arena sync as ran"
        );
        assert_eq!(world.last_sheet_arena_sync_us, 0);
        assert_eq!(world.last_sheet_arena_sync_rows, 0);
        // Positive path again: force publish and expect ran.
        world.publish_dirty = true;
        let _ = world.step_dt(DEFAULT_DT as f32);
        assert!(world.last_sheet_arena_sync_ran);
    }

    #[test]
    fn sim_patch_wins_over_same_tick_sheet_arena_sync() {
        // P2-3: Carry-Over → Sheet sync → SimPatch. Same-column conflict → SimPatch wins.
        use alchemy_shared_sim::SimPatch;

        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        world.world.gravity = [0.0, 0.0, 0.0];
        for _ in 0..8 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }

        let mesh_id = world.mesh_entity_id().expect("demo mesh");
        let row = world.entity_row(mesh_id).unwrap().row_id;
        let sheet_pos = [11.0_f64, 22.0, 33.0];
        let patch_pos = [77.0_f32, 88.0, 99.0];

        {
            let xf = &mut world.world.curr.world_transforms[row as usize];
            xf.position = sheet_pos;
            xf.rotation = [0.0, 0.0, 0.0, 1.0];
            xf.frame_delta_xyz = [0.0, 0.0, 0.0];
            let mask = world.world.curr.readiness[row as usize];
            world.world.curr.readiness[row as usize] = mask.with_bits(ReadinessMask::SLEEPING);
        }
        // Align Verlet prev so XPBD does not invent velocity before Sheet sync.
        world.world.prev.world_transforms[row as usize] =
            world.world.curr.world_transforms[row as usize];
        world.world.curr.mark_dirty(row);

        let queued = world.apply_sim_patches(&[SimPatch::SetLocalTransform {
            slot: mesh_id,
            pos: patch_pos,
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            teleport: false,
        }]);
        assert_eq!(queued, 1, "known entity must remap and queue");

        let _ = world.step_dt(DEFAULT_DT as f32);
        assert!(
            world.last_sheet_arena_sync_ran,
            "pending SimPatch must force publish/sync path"
        );
        assert!(
            world.last_sheet_arena_sync_rows >= 1,
            "Sheet sync must write at least the planted dirty row (rows={})",
            world.last_sheet_arena_sync_rows
        );

        // After rotate, the face that received Sheet sync + SimPatch is Published.
        let published = world.arena.published().pos(row);
        assert!(
            (published[0] - patch_pos[0]).abs() < 1e-5
                && (published[1] - patch_pos[1]).abs() < 1e-5
                && (published[2] - patch_pos[2]).abs() < 1e-5,
            "SimPatch must beat Sheet sync on Arena Work/Published; got {published:?} want {patch_pos:?}"
        );
        assert!(
            (published[0] - sheet_pos[0] as f32).abs() > 1.0
                || (published[1] - sheet_pos[1] as f32).abs() > 1.0
                || (published[2] - sheet_pos[2] as f32).abs() > 1.0,
            "published pose must not remain at the Sheet-synced value near {sheet_pos:?}; got {published:?}"
        );
    }

    #[test]
    fn apply_sim_patches_skips_unmapped_high_wire_ids() {
        // S26 fail-closed: IDs absent from entity_rows never resize Arena.
        use alchemy_shared_sim::SimPatch;

        let mut world = test_world();
        let orphan = 0x0FFF_FFFE_u32;
        assert!(
            world.entity_row(orphan).is_none(),
            "fixture must not map the orphan wire id"
        );
        let before = world.arena.slot_count();
        let queued = world.apply_sim_patches(&[
            SimPatch::SetLocalTransform {
                slot: orphan,
                pos: [1.0, 2.0, 3.0],
                rot: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                teleport: false,
            },
            SimPatch::AllocateSlot {
                slot: 0xDEAD_BEEF,
                parent: None,
            },
        ]);
        assert_eq!(queued, 0);
        assert_eq!(world.arena.slot_count(), before);
        assert!(world.pending_sim_patches.is_empty());
    }

    #[test]
    fn ball_falls_onto_floor() {
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Walk,
            DEFAULT_MOVE_SPEED,
        );
        let (x0, y0, z0) = world.moving_translation();
        assert!(y0 > 4.5, "spawn above floor");
        for _ in 0..600 {
            world.step();
        }
        let (x, y, z) = world.moving_translation();
        assert!(
            x.is_finite() && y.is_finite() && z.is_finite(),
            "mesh must stay finite, got ({x},{y},{z}) from ({x0},{y0},{z0})"
        );
        assert!(y > 0.1 && y < 1.0, "expected resting on floor, got y={y}");
        // #404: no demo kick + grounded delta kill → stay near spawn xz.
        assert!(
            x.abs() < 0.05 && z.abs() < 0.05,
            "horizontal must stay near spawn, got ({x},{z})"
        );
    }

    #[test]
    fn mesh_stays_near_spawn_idle_long_run() {
        // #404 regression: ~0.1 m/s demo kick would drift ~6 m in 60 s.
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Walk,
            DEFAULT_MOVE_SPEED,
        );
        for _ in 0..(60 * 60) {
            world.step();
        }
        let (x, y, z) = world.moving_translation();
        assert!(
            x.is_finite() && y.is_finite() && z.is_finite(),
            "mesh must stay finite after 60s idle, got ({x},{y},{z})"
        );
        assert!(y > 0.1 && y < 1.0, "expected resting on floor, got y={y}");
        assert!(
            x.abs() < 0.05 && z.abs() < 0.05,
            "idle mesh must not slide (#404), got ({x},{z})"
        );
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let d = world.world.curr.world_transforms[row].frame_delta_xyz;
        assert!(
            d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
            "resting frame_delta must be ~0, got {d:?}"
        );
    }

    #[test]
    fn airborne_horizontal_delta_stops_after_landing() {
        // #404: leftover horizontal Verlet must not persist once grounded.
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Walk,
            DEFAULT_MOVE_SPEED,
        );
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let min_y = GROUND_Y + PHYS_BALL_RADIUS as f64;
        {
            let xf = &mut world.world.curr.world_transforms[row];
            xf.position = [0.0, min_y + 1.0, 0.0];
            xf.frame_delta_xyz = [0.1 * DEFAULT_DT as f32, 0.0, 0.05 * DEFAULT_DT as f32];
            let mask = world.world.curr.readiness[row];
            world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
        }
        world.world.prev.world_transforms[row] = world.world.curr.world_transforms[row];
        for _ in 0..180 {
            world.step();
        }
        let (x, y, z) = world.moving_translation();
        let d = world.world.curr.world_transforms[row].frame_delta_xyz;
        assert!(y > 0.1 && y < 1.0, "expected resting on floor, got y={y}");
        assert!(
            d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
            "post-landing frame_delta must be ~0, got {d:?}"
        );
        // 180 ticks × ~0.1 m/s ≈ 0.3 m if slide persisted; allow brief airborne travel only.
        assert!(
            x.abs() < 0.2 && z.abs() < 0.15,
            "horizontal must stop after landing, got ({x},{z})"
        );
    }

    #[test]
    fn ground_contact_tick_zeros_frame_delta() {
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Walk,
            DEFAULT_MOVE_SPEED,
        );
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let min_y = GROUND_Y + PHYS_BALL_RADIUS as f64;
        // Place just above floor with residual horizontal + downward Verlet (#404).
        {
            let xf = &mut world.world.curr.world_transforms[row];
            xf.position = [0.0, min_y + 0.02, 0.0];
            xf.frame_delta_xyz = [0.1 * DEFAULT_DT as f32, -1.0, 0.05 * DEFAULT_DT as f32];
            let mask = world.world.curr.readiness[row];
            world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
        }
        let y_before = world.world.curr.world_transforms[row].position[1];
        assert!(y_before > min_y, "fixture must start above ground");
        world.step();
        let y_after = world.world.curr.world_transforms[row].position[1];
        let d = world.world.curr.world_transforms[row].frame_delta_xyz;
        assert!(
            (y_after - min_y).abs() < 1e-9,
            "contact tick must clamp to ground, y_after={y_after} min_y={min_y}"
        );
        assert!(
            world.ground_scratch.contains(&(row as u32)),
            "contact tick must mark row grounded"
        );
        assert!(
            d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
            "contact tick frame_delta must be 0 (±eps), got {d:?}"
        );
    }

    #[test]
    fn intent_forces_snapshot_publish_when_poses_unchanged_by_xpbd() {
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        // Settle so idle ticks would skip publish.
        for _ in 0..30 {
            world.step();
        }
        let pubs = world.publishes;
        world.publish_dirty = false;
        world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
        world.step();
        assert!(
            world.publishes > pubs,
            "Intent kinematic move must publish snapshots for consumers"
        );
        let snap = world.snapshots().load_curr();
        let id = PhysicsWorld::user_root_entity_id(0);
        let row = world.entity_row(id).unwrap().row_id as usize;
        let live = world.world.curr.world_transforms[row].position;
        let published = snap.world_transforms[row].position;
        assert_eq!(
            live, published,
            "snapshot Curr must match live after Intent"
        );
    }

    #[test]
    fn arena_host_barrier_no_ancestor_regression_after_idle_publishes() {
        // x00dc DoD: host publish path goes through Carry-Over + publish→rotate.
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        for _ in 0..20 {
            world.step();
        }
        world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
        world.step();
        world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
        world.step();
        let id = PhysicsWorld::user_root_entity_id(0);
        let row = world.entity_row(id).unwrap().row_id as usize;
        let frozen = world.snapshots().load_curr().world_transforms[row].position;
        let pubs_before = world.publishes;
        for tick in 0..3 {
            // Force Ring3 + Arena barrier even when XPBD would skip publish.
            world.publish_dirty = true;
            world.step();
            let curr = world.snapshots().load_curr().world_transforms[row].position;
            assert_eq!(
                curr, frozen,
                "idle host barrier tick {tick}: Ring3 curr must not ancestor-regress"
            );
        }
        assert!(
            world.publishes >= pubs_before + 3,
            "forced idle publishes must advance Ring3 via Arena barrier"
        );
        assert!(
            world.arena.epoch() > 0,
            "Arena rotate must run on the host publish path"
        );
    }

    #[test]
    fn mvcc_ring3_curr_matches_live_sheet_not_stale_arena() {
        // Integration smoke: MvccXpbd publish path keeps Ring3 curr == live sheet.
        // Overlay-regression itself is pinned by shared-sim
        // `publish_arena_keeps_caller_sheet_over_stale_arena_work` (this test's
        // `write_pos(42,…)` is overwritten by `sync_dirty_sheet_to_arena_work`
        // before publish, so it alone would not catch an overlay revival).
        let mut world = test_world_mvcc();
        world.world.gravity = [0.0, -9.8, 0.0];
        let mesh_id = world.mesh_entity_id().expect("demo mesh");
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        world.arena.write_pos(row as u32, 42.0, 42.0, 42.0);
        for _ in 0..5 {
            world.step();
        }
        let live = world.world.curr.world_transforms[row].position;
        let published = world.snapshots().load_curr().world_transforms[row].position;
        assert_eq!(live, published, "MvccXpbd Ring3 curr must track live sheet");
        assert!(
            (published[0] - 42.0).abs() > 1.0 || (published[1] - 42.0).abs() > 1.0,
            "published pose must have left the planted stale seed (got {published:?})"
        );
    }

    #[test]
    fn neutral_intent_does_not_set_publish_dirty() {
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        for _ in 0..10 {
            world.step();
        }
        world.publish_dirty = false;
        world.apply_user_intent(0, 0.0, 0.0, 0.0, 1.0 / 60.0);
        assert!(
            !world.publish_dirty,
            "zero-displacement Intent must leave idle publish skip intact"
        );
    }

    #[test]
    fn release_grab_and_place_held_set_publish_dirty() {
        let mut world = test_world();
        for _ in 0..60 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        world.apply_grab(0, true, id, (bx, by, bz));
        assert_eq!(world.grab_entity_id(0), Some(id));
        world.publish_dirty = false;
        world.apply_grab(0, false, 0, (bx, by, bz));
        assert!(world.publish_dirty, "release_grab must set publish_dirty");

        world.apply_grab(0, true, id, (bx, by, bz));
        world.publish_dirty = false;
        assert!(world.place_held(0));
        assert!(
            world.publish_dirty,
            "place_held → release_grab must set publish_dirty"
        );
    }

    #[test]
    fn noclip_passes_through_floor() {
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        let dt = 1.0 / 60.0;
        for _ in 0..120 {
            world.apply_user_intent(0, 0.0, -1.0, 0.0, dt);
            world.step();
        }
        let (_, y, _) = world.user_root_translation(0);
        assert!(y < 0.0, "noclip should pass below floor, got y={y}");
    }

    #[test]
    fn two_slots_move_independently() {
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        let dt = 1.0 / 60.0;
        for _ in 0..60 {
            world.apply_user_intent(0, 1.0, 0.0, 0.0, dt);
            world.apply_user_intent(1, -1.0, 0.0, 0.0, dt);
            world.step();
        }
        let (x0, _, _) = world.user_root_translation(0);
        let (x1, _, _) = world.user_root_translation(1);
        assert!(x0 > 0.5, "slot0 should move +X, got {x0}");
        assert!(x1 < 1.0, "slot1 should move -X from 1.5, got {x1}");
        assert!(x0 > x1, "slot0 ahead of slot1 on X");
    }

    #[test]
    fn four_slots_have_distinct_spawns() {
        let world = test_world();
        assert_eq!(world.user_root_slot_count(), 4);
        const { assert!(USER_ROOT_SLOTS_MAX >= 5) };
        assert_eq!(
            PhysicsWorld::user_root_entity_id(3),
            USER_ROOT_ENTITY_FIRST + 3
        );
        let n = world.user_root_slot_count();
        let mut xs = Vec::with_capacity(n);
        for slot in 0..n {
            let (x, y, z) = world.user_root_translation(slot);
            assert!((y - 1.6).abs() < 0.01 && (z - 6.0).abs() < 0.01);
            xs.push(x);
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for w in xs.windows(2) {
            assert!(
                (w[1] - w[0]).abs() > 0.5,
                "spawns should differ on X: {xs:?}"
            );
        }
    }

    #[test]
    fn slots_follow_manifest_entry_count() {
        let mut entries = demo_entries_for_test();
        entries.retain(|e| {
            !alchemy_protocol::scene_entry_is_user_root(e.entity_id)
                || e.entity_id <= USER_ROOT_ENTITY_FIRST + 1
        });
        let world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
        assert_eq!(world.user_root_slot_count(), 2);
        assert_eq!(
            PhysicsWorld::user_root_entity_id(1),
            USER_ROOT_ENTITY_FIRST + 1
        );
    }

    #[test]
    fn five_manifest_roots_within_band_ceiling() {
        let mut entries = demo_entries_for_test();
        entries.push(SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST + 4,
            x: 4.5,
            y: 1.6,
            z: 6.0,
            r: 0.8,
            g: 0.8,
            b: 0.2,
            a: 1.0,
            ..Default::default()
        });
        let world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
        assert_eq!(world.user_root_slot_count(), 5);
        assert_eq!(
            PhysicsWorld::user_root_entity_id(4),
            USER_ROOT_ENTITY_FIRST + 4
        );
    }

    #[test]
    fn unspecified_maps_to_noclip() {
        assert_eq!(LocoMode::from_proto(0), LocoMode::Noclip);
        assert_eq!(LocoMode::from_proto(1), LocoMode::Noclip);
    }

    #[test]
    fn boxes_spawn_as_3x3_grabbable() {
        let world = test_world();
        assert_eq!(world.boxes.len(), 10);
        assert_eq!(world.boxes.entity_ids[0], 10);
        assert_eq!(world.boxes.entity_ids[8], 18);
        assert_eq!(world.boxes.entity_ids[9], 19);
        assert!(world.boxes.grabbable[..9].iter().all(|&g| g));
        assert!(!world.boxes.grabbable[9]);
        let (x4, y4, z4) = world.box_pose(4).0;
        assert!((y4 - 0.25).abs() < 0.01);
        assert!(
            x4.abs() < 0.01 && (z4 - 3.5).abs() < 0.01,
            "center=({x4},{z4})"
        );
    }

    #[test]
    fn s715_sync_promotes_empty_node_to_grabbable_box() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let eid = 9001u32;
        world
            .spawn_created_node(
                eid,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty");
        assert!(world.empty_node_entity_ids().contains(&eid));

        let mut store = SceneStore::new();
        assert!(store.seed_node(eid, None));
        for (cid, kind) in [
            (1u64, ComponentKind::BoxCollider),
            (2, ComponentKind::Grabbable),
            (3, ComponentKind::BoxMesh),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid, 0),
                    component_id: cid,
                    owner: eid,
                    kind,
                })
                .is_success());
        }

        world.sync_procedural_box_projection(&store);
        assert!(!world.empty_node_entity_ids().contains(&eid));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("promoted into boxes");
        assert!(world.boxes.grabbable[idx]);
        assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);

        // Detach BoxCollider → demote back to empty (hit/grab must not linger).
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: OpTimestamp::new(10, 0),
                component_id: 1,
            })
            .is_success());
        world.sync_procedural_box_projection(&store);
        assert!(world.empty_node_entity_ids().contains(&eid));
        assert!(!world.boxes.entity_ids.contains(&eid));
    }

    /// s-728: Attach SimPatches drained while physics unmapped, then Create spawn — resync promotes.
    #[test]
    fn s728_attach_patches_before_spawn_then_resync_promotes() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let eid = 8728u32;
        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: eid,
                parent: None,
            })
            .is_success());
        for (cid, kind) in [
            (1u64, ComponentKind::BoxCollider),
            (2, ComponentKind::Grabbable),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 1, 0),
                    component_id: cid,
                    owner: eid,
                    kind,
                })
                .is_success());
        }
        let patches = store.drain_patches();
        assert!(!patches.is_empty());
        // Live race: patches apply while entity_rows missing → discarded.
        let _ = world.apply_sim_patches(&patches);
        world.sync_procedural_box_projection(&store);
        assert!(!world.has_empty_nodes(), "physics not spawned yet");
        assert!(!world.boxes.entity_ids.contains(&eid));

        world
            .spawn_created_node(
                eid,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty");
        assert!(world.empty_node_entity_ids().contains(&eid));

        // host_loop s-728: resync after Create (and while empties remain).
        world.sync_procedural_box_projection(&store);
        assert!(!world.empty_node_entity_ids().contains(&eid));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("promoted into boxes");
        assert!(world.boxes.grabbable[idx]);
        assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
    }

    /// s-735: ObjectRoot + Grabbable on root, BoxCollider on child → Cuboid/Grab is ObjectRoot.
    #[test]
    fn s735_sync_promotes_object_root_not_collider_child() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let root = 8735u32;
        let child = 8736u32;
        world
            .spawn_created_node(
                root,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn root empty");
        world
            .spawn_created_node(
                child,
                root,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn child empty");
        assert!(world.empty_node_entity_ids().contains(&root));
        assert!(world.empty_node_entity_ids().contains(&child));

        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: root,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(2, 0),
                node: child,
                parent: Some(root),
            })
            .is_success());
        for (cid, owner, kind) in [
            (1u64, root, ComponentKind::ObjectRoot),
            (2, root, ComponentKind::Grabbable),
            (3, child, ComponentKind::BoxCollider),
            (4, child, ComponentKind::BoxMesh),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 2, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }

        world.sync_procedural_box_projection(&store);
        assert!(
            !world.empty_node_entity_ids().contains(&root),
            "ObjectRoot must leave empty set"
        );
        assert!(
            world.empty_node_entity_ids().contains(&child),
            "collider child must stay empty (not Grab move target)"
        );
        assert!(!world.boxes.entity_ids.contains(&child));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == root)
            .expect("ObjectRoot promoted into boxes");
        assert!(world.boxes.grabbable[idx]);
        assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
        assert!(
            world.empty_node_entity_ids().contains(&child),
            "collider child may remain empty for transform"
        );
        assert!(
            !world.has_pending_procedural_box_empties(&store),
            "projected ObjectRoot must stop empty-poll forever (s-735)"
        );

        // Detach child collider → demote ObjectRoot back to empty.
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: OpTimestamp::new(20, 0),
                component_id: 3,
            })
            .is_success());
        world.sync_procedural_box_projection(&store);
        assert!(world.empty_node_entity_ids().contains(&root));
        assert!(!world.boxes.entity_ids.contains(&root));
        assert!(
            world.has_pending_procedural_box_empties(&store),
            "demoted ObjectRoot Empty resumes promote polling"
        );
    }

    /// s-736: box→view→render の深い階層でも ObjectRoot が Cuboid/Grab になる。
    #[test]
    fn s736_sync_promotes_object_root_across_view_render_slots() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let (box_e, view, render) = (8836u32, 8837u32, 8838u32);
        for (eid, parent) in [(box_e, 0u32), (view, box_e), (render, view)] {
            world
                .spawn_created_node(
                    eid,
                    parent,
                    [0.0, 1.2, -1.5, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                    0,
                    0.0,
                    alchemy_protocol::primitive_kind::EMPTY,
                )
                .expect("spawn hierarchy empty");
        }

        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: box_e,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(2, 0),
                node: view,
                parent: Some(box_e),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(3, 0),
                node: render,
                parent: Some(view),
            })
            .is_success());
        for (cid, owner, kind) in [
            (1u64, box_e, ComponentKind::ObjectRoot),
            (2, box_e, ComponentKind::Grabbable),
            (3, render, ComponentKind::BoxCollider),
            (4, render, ComponentKind::MeshRenderer),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 3, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }

        world.sync_procedural_box_projection(&store);
        assert!(
            !world.empty_node_entity_ids().contains(&box_e),
            "ObjectRoot must leave empty set"
        );
        assert!(world.empty_node_entity_ids().contains(&render));
        assert!(!world.boxes.entity_ids.contains(&render));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == box_e)
            .expect("ObjectRoot promoted");
        assert!(world.boxes.grabbable[idx]);
        assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
        // Remaining Empty slots must be readable for full-scan Frame (not mesh_pose_for).
        assert!(
            world.empty_pose_for(render).is_some(),
            "Empty render pose must publish"
        );
        assert!(
            world.mesh_pose_for(render).is_none(),
            "mesh_pose_for must not pretend Empties are meshes"
        );
    }

    /// s-736: Empty ワイヤは mesh_pose_for ではなく empty_pose_for（full-scan 欠落回帰止め）。
    #[test]
    fn s736_empty_pose_for_works_without_mesh_membership() {
        let mut world = test_world();
        let eid = 8901u32;
        world
            .spawn_created_node(
                eid,
                0,
                [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty");
        assert!(world.empty_nodes.contains(&eid));
        let (t, _) = world.empty_pose_for(eid).expect("empty_pose_for");
        assert!((t.0 - 1.0).abs() < 1e-5 && (t.1 - 2.0).abs() < 1e-5 && (t.2 - 3.0).abs() < 1e-5);
        assert!(world.mesh_pose_for(eid).is_none());
    }

    /// s-735: Phase1 昇格後に祖先へ ObjectRoot を付けても Cuboid は二重化せず ObjectRoot へ移る。
    #[test]
    fn s735_late_object_root_reattaches_without_dual_cuboid() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let root = 8740u32;
        let child = 8741u32;
        world
            .spawn_created_node(
                root,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn root empty");
        world
            .spawn_created_node(
                child,
                root,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn child empty");

        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: root,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(2, 0),
                node: child,
                parent: Some(root),
            })
            .is_success());
        // Phase1: collider+grabbable on child only (no ObjectRoot yet).
        for (cid, kind) in [
            (1u64, ComponentKind::BoxCollider),
            (2, ComponentKind::Grabbable),
            (3, ComponentKind::BoxMesh),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 2, 0),
                    component_id: cid,
                    owner: child,
                    kind,
                })
                .is_success());
        }
        world.sync_procedural_box_projection(&store);
        assert!(world.boxes.entity_ids.contains(&child));
        assert!(!world.boxes.entity_ids.contains(&root));

        // Late ObjectRoot + move Grabbable to root → child demotes, root promotes.
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(10, 0),
                component_id: 10,
                owner: root,
                kind: ComponentKind::ObjectRoot,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: OpTimestamp::new(11, 0),
                component_id: 2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(12, 0),
                component_id: 11,
                owner: root,
                kind: ComponentKind::Grabbable,
            })
            .is_success());
        world.sync_procedural_box_projection(&store);
        assert!(
            !world.boxes.entity_ids.contains(&child),
            "Phase1 child Cuboid must demote after ObjectRoot appears"
        );
        assert!(world.empty_node_entity_ids().contains(&child));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == root)
            .expect("ObjectRoot becomes sole Cuboid");
        assert!(world.boxes.grabbable[idx]);
        assert_eq!(
            world
                .boxes
                .entity_ids
                .iter()
                .filter(|&&id| id == root || id == child)
                .count(),
            1,
            "no dual Cuboid"
        );
    }

    /// s-735: ObjectRoot 除去後は Collider 載体へ再ターゲットし、旧 ObjectRoot Cuboid を残さない。
    #[test]
    fn s735_object_root_detach_falls_back_to_collider_owner() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let root = 8742u32;
        let child = 8743u32;
        world
            .spawn_created_node(
                root,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn root empty");
        world
            .spawn_created_node(
                child,
                root,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn child empty");

        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: root,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(2, 0),
                node: child,
                parent: Some(root),
            })
            .is_success());
        for (cid, owner, kind) in [
            (1u64, root, ComponentKind::ObjectRoot),
            (2, root, ComponentKind::Grabbable),
            (3, child, ComponentKind::BoxCollider),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 2, 0),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }

        world.sync_procedural_box_projection(&store);
        assert!(world.boxes.entity_ids.contains(&root));
        assert!(!world.boxes.entity_ids.contains(&child));

        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: OpTimestamp::new(20, 0),
                component_id: 1,
            })
            .is_success());
        // Phase1 grab needs same-entity collider+grabbable on the promote target.
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(21, 0),
                component_id: 4,
                owner: child,
                kind: ComponentKind::Grabbable,
            })
            .is_success());
        world.sync_procedural_box_projection(&store);
        assert!(
            !world.boxes.entity_ids.contains(&root),
            "former ObjectRoot Cuboid must demote"
        );
        assert!(world.empty_node_entity_ids().contains(&root));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == child)
            .expect("collider owner becomes Phase1 promote target");
        assert!(world.boxes.grabbable[idx]);
    }

    /// s-718: Create Empty → Attach 6 種フル積み上げで CuboidBoxes へ昇格し掴める。
    #[test]
    fn s718_sync_full_six_component_procedural_box() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut world = test_world();
        let eid = 8718u32;
        world
            .spawn_created_node(
                eid,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty");
        assert!(world.empty_node_entity_ids().contains(&eid));

        let mut store = SceneStore::new();
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: eid,
                parent: None,
            })
            .is_success());
        for (cid, kind) in [
            (1u64, ComponentKind::ObjectRoot),
            (2, ComponentKind::Grabbable),
            (3, ComponentKind::BoxMesh),
            (4, ComponentKind::Material),
            (5, ComponentKind::MeshRenderer),
            (6, ComponentKind::BoxCollider),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: OpTimestamp::new(cid + 1, 0),
                    component_id: cid,
                    owner: eid,
                    kind,
                })
                .is_success());
        }

        world.sync_procedural_box_projection(&store);
        assert!(!world.empty_node_entity_ids().contains(&eid));
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("promoted into boxes");
        assert!(world.boxes.grabbable[idx]);
        assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn center_box_spawns_with_manifest_trs() {
        let world = test_world();
        let id = world.boxes.entity_ids[4];
        let scale = world.scale_for(id);
        assert!((scale[0] - 1.5).abs() < 1e-5);
        assert!((scale[1] - 1.0).abs() < 1e-5);
        assert!((scale[2] - 1.0).abs() < 1e-5);
        let (_, q) = world.box_pose(4);
        assert!((q[0]).abs() < 1e-4);
        assert!((q[1] - 0.38268343).abs() < 1e-4);
        assert!((q[2]).abs() < 1e-4);
        assert!((q[3] - 0.9238795).abs() < 1e-4);
        assert!((world.boxes.half_extents[4] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn non_grabbable_box_is_fixed() {
        let entries = vec![
            SceneEntry {
                entity_id: USER_ROOT_ENTITY_FIRST,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 20,
                blake3: String::new(),
                x: 0.0,
                y: 0.25,
                z: 0.0,
                half_extent: 0.25,
                flags: 0,
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                ..Default::default()
            },
        ];
        let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
        assert_eq!(world.boxes.len(), 1);
        assert!(!world.boxes.grabbable[0]);
        let (_, y0, _) = world.box_pose(0).0;
        for _ in 0..120 {
            world.step();
        }
        let (_, y1, _) = world.box_pose(0).0;
        assert!(
            (y1 - y0).abs() < 1e-4,
            "Fixed non-Grab box must not settle under gravity: {y0} → {y1}"
        );
    }

    #[test]
    fn boxes_rest_on_floor_after_settle() {
        let mut world = test_world();
        for _ in 0..300 {
            world.step();
        }
        for i in 0..world.boxes.len() {
            let (_, y, _) = world.box_pose(i).0;
            assert!(y > 0.15 && y < 0.6, "box {i} expected on floor, y={y}");
        }
    }

    #[test]
    fn grab_hold_follows_aim_then_drops() {
        let mut world = test_world();
        for _ in 0..120 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let aim0 = (bx - 0.1, by, bz - 0.2);
        world.apply_grab(0, true, id, aim0);
        assert_eq!(world.grab_entity_id(0), Some(id));
        let holder = PhysicsWorld::user_root_entity_id(0);
        assert_eq!(world.slot_graph().parent(id), Some(holder));
        let aim1 = (aim0.0 + 3.0, aim0.1 + 2.5, aim0.2);
        for _ in 0..10 {
            world.apply_grab(0, true, id, aim1);
            world.step();
        }
        let (x, y, z) = world.box_pose(4).0;
        assert!(
            (x - (bx + 3.0)).abs() < 0.05 && (y - (by + 2.5)).abs() < 0.05 && (z - bz).abs() < 0.05,
            "expected follow, got ({x},{y},{z})"
        );
        world.apply_grab(0, false, 0, aim1);
        assert!(world.grab_entity_id(0).is_none());
        assert_eq!(world.slot_graph().parent(id), None);
        for _ in 0..300 {
            world.step();
        }
        let (_, y_after, _) = world.box_pose(4).0;
        assert!(y_after < 1.0 && y_after < y - 1.0);
    }

    #[test]
    fn grab_syncs_slot_graph_held_parent() {
        let mut world = test_world();
        for _ in 0..60 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let holder = PhysicsWorld::user_root_entity_id(0);
        world.apply_grab(0, true, id, (bx, by, bz));
        assert!(world.slot_graph().is_held_by(id, holder));
        world.release_slot(0);
        assert_eq!(world.slot_graph().parent(id), None);
    }

    #[test]
    fn reparent_stamps_teleport_flag_on_published_curr() {
        // x00eb: live reparent → sync → write_teleport → flags stamp on publish clone.
        let mut world = test_world();
        world.ensure_topo_len();
        let child = *world.meshes.first().expect("mesh");
        let parent = world.boxes.entity_ids[0];
        let child_row = world.entity_rows.get(&child).unwrap().row_id;
        world
            .queue_live_reparent(child, parent)
            .expect("queue reparent");
        world.step();
        let curr = world.snapshots.load_curr();
        assert!(
            curr.world_transforms[child_row as usize].is_teleport(),
            "published Curr must carry FLAG_TELEPORT for GPU snap"
        );
        assert!(
            !world.world.curr.world_transforms[child_row as usize].is_teleport(),
            "live world.curr must not sticky-carry FLAG_TELEPORT"
        );
        // Next publish without reparent clears the stamp on Curr.
        world.publish_dirty = true;
        world.step();
        let curr2 = world.snapshots.load_curr();
        assert!(
            !curr2.world_transforms[child_row as usize].is_teleport(),
            "teleport lifetime is one publish epoch"
        );
    }

    #[test]
    fn reparent_preserves_world_and_parent_move_follows_child() {
        // x00ef F0-2: contract A + Step 3 depth-bucket follow.
        let mut world = test_world();
        world.ensure_topo_len();
        let child = *world.meshes.first().expect("mesh");
        let parent = world.boxes.entity_ids[0];
        let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
        let parent_row = world.entity_rows.get(&parent).unwrap().row_id as usize;
        // Kinematic so XPBD does not fight hierarchy this tick.
        world.world.curr.world_transforms[child_row].inv_mass = 0.0;
        world.world.curr.world_transforms[parent_row].inv_mass = 0.0;
        let child_before = world.world.curr.world_transforms[child_row].position;
        world
            .queue_live_reparent(child, parent)
            .expect("queue reparent");
        world.step();
        let child_after_reparent = world.world.curr.world_transforms[child_row].position;
        assert!(
            (child_after_reparent[0] - child_before[0]).abs() < 1e-5
                && (child_after_reparent[1] - child_before[1]).abs() < 1e-5
                && (child_after_reparent[2] - child_before[2]).abs() < 1e-5,
            "contract A: world pose preserved on reparent; before={child_before:?} after={child_after_reparent:?}"
        );
        assert_ne!(
            world.topo.parent_of[child_row],
            u32::MAX,
            "child must be parented"
        );
        let parent_pos = world.world.curr.world_transforms[parent_row].position;
        world.world.curr.world_transforms[parent_row].position =
            [parent_pos[0] + 3.0, parent_pos[1], parent_pos[2]];
        world.publish_dirty = true;
        world.step();
        let child_after_move = world.world.curr.world_transforms[child_row].position;
        assert!(
            (child_after_move[0] - (child_after_reparent[0] + 3.0)).abs() < 1e-4
                && (child_after_move[1] - child_after_reparent[1]).abs() < 1e-4
                && (child_after_move[2] - child_after_reparent[2]).abs() < 1e-4,
            "parent +3x must drag child; before={child_after_reparent:?} after={child_after_move:?}"
        );
    }

    #[test]
    fn parented_dirty_world_write_survives_step3() {
        // x00ef review: Grab/Intent-like world write on a parented row must not be
        // overwritten by stale local; dirty → local recompute then propagate.
        let mut world = test_world();
        world.ensure_topo_len();
        let child = *world.meshes.first().expect("mesh");
        let parent = world.boxes.entity_ids[0];
        let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
        let parent_row = world.entity_rows.get(&parent).unwrap().row_id as usize;
        world.world.curr.world_transforms[child_row].inv_mass = 0.0;
        world.world.curr.world_transforms[parent_row].inv_mass = 0.0;
        world
            .queue_live_reparent(child, parent)
            .expect("queue reparent");
        world.step();
        let aim = [7.5, 3.25, -1.0];
        world.world.curr.world_transforms[child_row].position = aim;
        world.world.curr.mark_dirty(child_row as u32);
        world.publish_dirty = true;
        world.step();
        let got = world.world.curr.world_transforms[child_row].position;
        assert!(
            (got[0] - aim[0]).abs() < 1e-4
                && (got[1] - aim[1]).abs() < 1e-4
                && (got[2] - aim[2]).abs() < 1e-4,
            "parented world write must survive Step 3; got={got:?} aim={aim:?}"
        );
        assert_eq!(
            world.world.curr.world_transforms[child_row].inv_mass, 0.0,
            "propagate must not clobber inv_mass from local"
        );
    }

    #[test]
    fn dirty_child_keeps_world_when_grandparent_moves() {
        // x00ef review: G dirty + P idle + C dirty absolute — invert must use P_new.
        let mut world = test_world();
        world.ensure_topo_len();
        assert!(world.boxes.len() >= 2, "need two boxes as G/P");
        let g = world.boxes.entity_ids[0];
        let p = world.boxes.entity_ids[1];
        let c = *world.meshes.first().expect("mesh");
        let g_row = world.entity_rows.get(&g).unwrap().row_id as usize;
        let p_row = world.entity_rows.get(&p).unwrap().row_id as usize;
        let c_row = world.entity_rows.get(&c).unwrap().row_id as usize;
        for row in [g_row, p_row, c_row] {
            world.world.curr.world_transforms[row].inv_mass = 0.0;
        }
        world.queue_live_reparent(p, g).expect("P under G");
        world.step();
        world.queue_live_reparent(c, p).expect("C under P");
        world.step();
        world.world.curr.world_transforms[g_row].position = [0.0, 0.0, 0.0];
        world.world.curr.world_transforms[p_row].position = [1.0, 0.0, 0.0];
        world.world.curr.world_transforms[c_row].position = [5.0, 0.0, 0.0];
        world.refresh_locals_preserve_world();
        // Same tick: G → 10, C insists on world 5; P not dirty.
        world.world.curr.world_transforms[g_row].position = [10.0, 0.0, 0.0];
        world.world.curr.mark_dirty(g_row as u32);
        world.world.curr.world_transforms[c_row].position = [5.0, 0.0, 0.0];
        world.world.curr.mark_dirty(c_row as u32);
        world.step3_hierarchy_resolve();
        let p_got = world.world.curr.world_transforms[p_row].position;
        let c_got = world.world.curr.world_transforms[c_row].position;
        assert!(
            (p_got[0] - 11.0).abs() < 1e-5,
            "idle P must follow G; got={p_got:?}"
        );
        assert!(
            (c_got[0] - 5.0).abs() < 1e-5
                && (c_got[1] - 0.0).abs() < 1e-5
                && (c_got[2] - 0.0).abs() < 1e-5,
            "dirty C absolute must not pick up ancestor delta; got={c_got:?}"
        );
    }

    #[test]
    fn spawn_then_reparent_same_tick_stamps_teleport_after_arena_grow() {
        // x00eb review: write_teleport must run after sync_dirty (arena.resize).
        use alchemy_protocol::SceneEntry;
        let mut world = test_world();
        world.ensure_topo_len();
        let arena_before = world.arena.slot_count();
        let parent = world.boxes.entity_ids[0];
        let new_id = 9_001u32;
        let entry = SceneEntry {
            entity_id: new_id,
            blake3: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            half_extent: 0.0,
            flags: 0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            parent_entity_id: 0,
        };
        assert!(world.spawn_mesh_entry(&entry), "spawn must grow sheet");
        let child_row = world.entity_rows.get(&new_id).unwrap().row_id;
        assert!(
            world.world.curr.len() > arena_before,
            "fixture should stress grow: arena_before={arena_before} sheet={}",
            world.world.curr.len()
        );
        world
            .queue_live_reparent(new_id, parent)
            .expect("queue reparent on freshly spawned row");
        world.step();
        let curr = world.snapshots.load_curr();
        assert!(
            (child_row as usize) < curr.world_transforms.len(),
            "child row must be on published sheet"
        );
        assert!(
            curr.world_transforms[child_row as usize].is_teleport(),
            "grow-path reparent must not drop pending_teleport_rows before sync resize"
        );
    }

    #[test]
    fn edit_applies_at_tick_boundary() {
        let mut world = test_world();
        world.ensure_topo_len();
        let child = *world.meshes.first().expect("mesh");
        let parent = world.boxes.entity_ids[0];
        world
            .queue_live_reparent(child, parent)
            .expect("queue reparent");
        // Queued but not yet applied until step barrier.
        assert!(
            world.topo.parent_of.is_empty()
                || world.entity_rows.get(&child).and_then(|h| world
                    .topo
                    .parent_of
                    .get(h.row_id as usize)
                    .copied())
                    != Some(
                        world
                            .entity_rows
                            .get(&parent)
                            .map(|h| h.row_id)
                            .unwrap_or(u32::MAX)
                    )
        );
        world.step();
        let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
        let parent_row = world.entity_rows.get(&parent).unwrap().row_id;
        assert_eq!(world.topo.parent_of[child_row], parent_row);
    }

    #[test]
    fn set_field_pos_x_updates_world_and_teleports() {
        use alchemy_protocol::{encode_f64, hash_f64};
        let mut world = test_world();
        world.ensure_topo_len();
        let id = world.boxes.entity_ids[0];
        let row = world.entity_rows.get(&id).unwrap().row_id as usize;
        let before = world.world.curr.world_transforms[row].position[0];
        let next = before + 1.25;
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::POS_X,
                &encode_f64(next),
                &hash_f64(before),
            )
            .expect("queue POS_X");
        world.step();
        let after = world.world.curr.world_transforms[row].position[0];
        assert!((after - next).abs() < 1e-9, "pos x={after} want={next}");
        let curr = world.snapshots.load_curr();
        assert!(
            curr.world_transforms[row].is_teleport(),
            "POS SetField should stamp TELEPORT for GPU snap"
        );
    }

    #[test]
    fn set_field_pos_stale_hash_rejects_queue() {
        use alchemy_protocol::{encode_f64, hash_f64};
        let mut world = test_world();
        let id = world.boxes.entity_ids[0];
        let row = world.entity_rows.get(&id).unwrap().row_id as usize;
        let before = world.world.curr.world_transforms[row].position[0];
        let err = world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::POS_X,
                &encode_f64(before + 1.0),
                &hash_f64(before + 9.0),
            )
            .expect_err("stale expected_hash");
        assert_eq!(err, "stale pose");
    }

    #[test]
    fn set_field_pos_batch_stale_second_axis_leaves_pending_clean() {
        // x00f4: verify-all-then-queue — second-axis stale must not leave first axis queued.
        use alchemy_protocol::{encode_f64, hash_f64, EditSetField};
        let mut world = test_world();
        let id = world.boxes.entity_ids[0];
        let row = world.entity_rows.get(&id).unwrap().row_id as usize;
        let px = world.world.curr.world_transforms[row].position[0];
        let py = world.world.curr.world_transforms[row].position[1];
        let ops = [
            EditSetField {
                entity_id: id,
                field_id: alchemy_protocol::edit_field_id::POS_X,
                value: encode_f64(px + 1.0).to_vec(),
                expected_value_hash: hash_f64(px).to_vec(),
                component_id: 0,
            },
            EditSetField {
                entity_id: id,
                field_id: alchemy_protocol::edit_field_id::POS_Y,
                value: encode_f64(py + 1.0).to_vec(),
                expected_value_hash: hash_f64(py + 9.0).to_vec(), // stale
                component_id: 0,
            },
        ];
        let err = world
            .queue_live_set_field_ops(&ops)
            .expect_err("second axis stale");
        assert_eq!(err, "stale pose");
        assert!(
            world.pending_pos.is_empty(),
            "failed multi-axis batch must not contaminate pending_pos"
        );
        world.step();
        let after = world.world.curr.world_transforms[row].position;
        assert!(
            (after[0] - px).abs() < 1e-9 && (after[1] - py).abs() < 1e-9,
            "reject must not apply any axis of the batch"
        );
    }

    #[test]
    fn inspector_rot_and_scale_commit_persists_across_ticks() {
        use alchemy_protocol::{encode_f64, encode_quat_f64};
        let mut world = test_world();
        let id = world.boxes.entity_ids[0];
        let row = world.entity_rows.get(&id).unwrap().row_id as usize;

        let s = std::f64::consts::FRAC_1_SQRT_2;
        let target_q = [0.0, s, 0.0, s];
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::ROT_QUAT,
                &encode_quat_f64(target_q),
                &[],
            )
            .expect("queue ROT_QUAT");
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::SCALE_X,
                &encode_f64(2.5),
                &[],
            )
            .expect("queue SCALE_X");
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::SCALE_Y,
                &encode_f64(1.5),
                &[],
            )
            .expect("queue SCALE_Y");
        world.step();
        for _ in 0..10 {
            world.step();
        }
        let xf = world.world.curr.world_transforms[row];
        assert!((f64::from(xf.rotation[1]) - s).abs() < 1e-5);
        assert!((f64::from(xf.rotation[3]) - s).abs() < 1e-5);
        assert!((xf.scale[0] - 2.5).abs() < 1e-5);
        assert!((xf.scale[1] - 1.5).abs() < 1e-5);
    }

    #[test]
    fn set_field_pos_batch_both_axes_apply() {
        use alchemy_protocol::{encode_f64, hash_f64, EditSetField};
        let mut world = test_world();
        let id = world.boxes.entity_ids[0];
        let row = world.entity_rows.get(&id).unwrap().row_id as usize;
        let px = world.world.curr.world_transforms[row].position[0];
        let py = world.world.curr.world_transforms[row].position[1];
        let ops = [
            EditSetField {
                entity_id: id,
                field_id: alchemy_protocol::edit_field_id::POS_X,
                value: encode_f64(px + 0.5).to_vec(),
                expected_value_hash: hash_f64(px).to_vec(),
                component_id: 0,
            },
            EditSetField {
                entity_id: id,
                field_id: alchemy_protocol::edit_field_id::POS_Y,
                value: encode_f64(py + 0.75).to_vec(),
                expected_value_hash: hash_f64(py).to_vec(),
                component_id: 0,
            },
        ];
        world.queue_live_set_field_ops(&ops).expect("batch ok");
        world.step();
        let after = world.world.curr.world_transforms[row].position;
        assert!((after[0] - (px + 0.5)).abs() < 1e-9);
        assert!((after[1] - (py + 0.75)).abs() < 1e-9);
    }

    #[test]
    fn set_field_flags_does_not_clobber_readiness() {
        use alchemy_protocol::{encode_flags, SCENE_FLAG_GRABBABLE};
        let mut world = test_world();
        let id = world.boxes.entity_ids[0];
        let row = world.entity_rows.get(&id).unwrap().row_id as usize;
        let before = world.world.curr.readiness[row];
        assert!(before.0 & ReadinessMask::ALLOCATED != 0);
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::FLAGS,
                &encode_flags(0),
                &[],
            )
            .unwrap();
        world.step();
        let after = world.world.curr.readiness[row];
        assert_eq!(
            after.0 & ReadinessMask::ALLOCATED,
            before.0 & ReadinessMask::ALLOCATED
        );
        assert_eq!(world.scene_flags.get(&id).copied(), Some(0));
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::FLAGS,
                &encode_flags(SCENE_FLAG_GRABBABLE),
                &[],
            )
            .unwrap();
        world.step();
        assert_eq!(
            world.scene_flags.get(&id).copied(),
            Some(SCENE_FLAG_GRABBABLE)
        );
        assert!(world.boxes.grabbable[0]);
    }

    #[test]
    fn barrier_patch_fail_restores_atoms_dirty_epoch() {
        use alchemy_protocol::encode_flags;
        let mut world = test_world();
        world.ensure_topo_len();
        world.publish_dirty = false;
        let id = *world.meshes.first().expect("mesh");
        let row = world.entity_rows.get(&id).unwrap().row_id;
        let atom_before = world.world.curr.asset_atoms[row as usize];
        let epoch_before = world.world.curr.epoch_id;
        world
            .queue_live_set_field(
                id,
                alchemy_protocol::edit_field_id::FLAGS,
                &encode_flags(1),
                &[],
            )
            .unwrap();
        // First patch would succeed; second is OOB → barrier Err + compensate first.
        world.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
            row_id: row,
            blake3: [0xab; 32],
        });
        world.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
            row_id: 999_999,
            blake3: [0xcd; 32],
        });
        assert_eq!(
            world.apply_frame_bridge_barrier().unwrap_err(),
            "patch apply failed"
        );
        assert_eq!(world.world.curr.asset_atoms[row as usize], atom_before);
        assert_eq!(world.world.curr.epoch_id, epoch_before);
        assert!(!world.publish_dirty);
        assert!(world.pending_flags.is_empty());
        // FLAGS pending abandoned — must not apply the queued value `1`.
        assert_ne!(world.scene_flags.get(&id).copied(), Some(1));
        assert!(!world.world.curr.iter_dirty_rows().any(|r| r == row));
    }

    #[test]
    fn barrier_reparent_fail_restores_atoms_and_topo() {
        let mut world = test_world();
        world.ensure_topo_len();
        world.publish_dirty = false;
        let child = *world.meshes.first().expect("mesh");
        let parent = world.boxes.entity_ids[0];
        let child_row = world.entity_rows.get(&child).unwrap().row_id;
        let parent_row = world.entity_rows.get(&parent).unwrap().row_id;
        let atom_before = world.world.curr.asset_atoms[child_row as usize];
        let epoch_before = world.world.curr.epoch_id;
        let topo_before = world.topo.parent_of.clone();

        // Patch applies first; then cyclic reparent fails → atoms+topo restored.
        world.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
            row_id: child_row,
            blake3: [0x11; 32],
        });
        world.queue_live_reparent(child, parent).unwrap();
        let mut parents = world
            .frame_bridge
            .pending_parents
            .clone()
            .unwrap_or_else(|| world.topo.parent_of.clone());
        parents[child_row as usize] = parent_row;
        parents[parent_row as usize] = child_row;
        world.frame_bridge.queue_reparent(parents);

        assert_eq!(
            world.apply_frame_bridge_barrier().unwrap_err(),
            "reparent bake failed"
        );
        assert_eq!(
            world.world.curr.asset_atoms[child_row as usize],
            atom_before
        );
        assert_eq!(world.world.curr.epoch_id, epoch_before);
        assert_eq!(world.topo.parent_of, topo_before);
        assert!(!world.publish_dirty);
        assert!(!world.frame_bridge.parents_dirty);
        assert!(world.frame_bridge.pending_parents.is_none());
    }

    #[test]
    fn spawn_then_reparent_preserves_topo_across_grow() {
        use alchemy_protocol::SceneEntry;
        let mut world = test_world();
        world.ensure_topo_len();
        let parent = world.boxes.entity_ids[0];
        let child = *world.meshes.first().unwrap();
        world.queue_live_reparent(child, parent).unwrap();
        world.step();
        let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
        let parent_row = world.entity_rows.get(&parent).unwrap().row_id;
        assert_eq!(world.topo.parent_of[child_row], parent_row);

        let entry = SceneEntry {
            entity_id: 100,
            blake3: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            x: 0.0,
            y: 2.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            parent_entity_id: 0,
        };
        assert!(world.spawn_mesh_entry(&entry));
        world.step();
        // Creative parent must survive sheet grow + ensure_topo_len.
        let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
        assert_eq!(world.topo.parent_of[child_row], parent_row);
    }

    #[test]
    fn pass_held_moves_to_other_slot_place_clears() {
        let mut world = test_world();
        for _ in 0..60 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let (x0, y0, z0) = world.user_root_translation(0);
        world.teleport_user_root(1, (x0 + 0.5, y0, z0));
        world.apply_grab(0, true, id, (bx, by, bz));
        assert_eq!(world.grab_entity_id(0), Some(id));
        assert!(world.pass_held(0, 1));
        assert!(world.grab_entity_id(0).is_none());
        assert_eq!(world.grab_entity_id(1), Some(id));
        let holder1 = PhysicsWorld::user_root_entity_id(1);
        assert!(world.slot_graph().is_held_by(id, holder1));
        assert!(world.place_held(1));
        assert!(world.grab_entity_id(1).is_none());
        assert_eq!(world.slot_graph().parent(id), None);
    }

    #[test]
    fn grab_ignores_non_box_entity() {
        let mut world = test_world();
        world.apply_grab(0, true, 1, (0.0, 1.0, 0.0));
        assert!(world.grab_entity_id(0).is_none());
    }

    #[test]
    fn release_slot_clears_grab_and_resets_spawn() {
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        for _ in 0..30 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        world.apply_grab(0, true, id, (bx, by, bz));
        assert_eq!(world.grab_entity_id(0), Some(id));
        let dt = 1.0 / 60.0;
        for _ in 0..60 {
            world.apply_user_intent(0, 1.0, 0.0, 0.0, dt);
            world.apply_grab(0, true, id, (bx + 1.0, by, bz));
            world.step();
        }
        world.release_slot(0);
        assert!(world.grab_entity_id(0).is_none());
        let (x, y, z) = world.user_root_translation(0);
        let (sx, sy, sz) = world.user_root_spawns[0];
        assert!((x - sx).abs() < 0.01 && (y - sy).abs() < 0.01 && (z - sz).abs() < 0.01);
    }

    #[test]
    fn grab_no_steal_from_other_slot() {
        let mut world = test_world();
        for _ in 0..60 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        world.apply_grab(0, true, id, (bx, by, bz));
        world.apply_grab(1, true, id, (bx + 1.0, by, bz));
        assert!(world.grab_entity_id(1).is_none());
        assert_eq!(world.grab_entity_id(0), Some(id));
    }

    #[test]
    fn grab_start_rejects_when_player_far() {
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Noclip,
            crate::finite::MAX_GRAB_START_DISTANCE * 0.6,
        );
        let dt = 1.0 / 60.0;
        for _ in 0..120 {
            world.apply_user_intent(0, 1.0, 0.0, 0.0, dt);
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let (ux, uy, uz) = world.user_root_translation(0);
        assert!(!crate::finite::within_grab_start_distance(
            (ux, uy, uz),
            (bx, by, bz)
        ));
        world.apply_grab(0, true, id, (bx, by, bz));
        assert!(world.grab_entity_id(0).is_none());
    }

    #[test]
    fn grab_with_rot_applies_and_persists_across_both_backends() {
        for backend in [SimBackendKind::EpochXpbd, SimBackendKind::MvccXpbd] {
            let mut world = PhysicsWorld::from_entries_with_backend(
                &demo_entries_for_test(),
                LocoMode::Noclip,
                DEFAULT_MOVE_SPEED,
                backend,
            )
            .expect("from_entries_with_backend");
            for _ in 0..10 {
                world.step();
            }
            let id = 14u32;
            let (bx, by, bz) = world.box_pose(4).0;
            let half_angle = std::f32::consts::FRAC_PI_4;
            let target_rot = [0.0, half_angle.sin(), 0.0, half_angle.cos()];
            world.apply_grab_with_rot(0, true, id, (bx, by, bz), target_rot);
            world.step();
            let got = world.box_pose(4).1;
            for i in 0..4 {
                assert!(
                    (got[i] - target_rot[i]).abs() < 1e-4,
                    "backend={backend:?} rot[{i}] got={got:?} expected={target_rot:?}"
                );
            }
            // Releasing preserves the rotated orientation.
            world.apply_grab_with_rot(0, false, 0, (0.0, 0.0, 0.0), [0.0; 4]);
            world.step();
            let after_release = world.box_pose(4).1;
            for i in 0..4 {
                assert!(
                    (after_release[i] - target_rot[i]).abs() < 1e-4,
                    "backend={backend:?} after release rot[{i}] got={after_release:?}"
                );
            }
        }
    }

    #[test]
    fn spawn_mesh_entry_adds_second_mesh() {
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
        );
        let before = world.mesh_entity_ids().count();
        let entry = SceneEntry {
            entity_id: 100,
            blake3: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            half_extent: 0.0,
            flags: 0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            parent_entity_id: 0,
        };
        assert!(world.spawn_mesh_entry(&entry));
        assert_eq!(world.mesh_entity_ids().count(), before + 1);
        assert!(world.mesh_pose_for(100).is_some());
        assert!(!world.spawn_mesh_entry(&entry));
        assert_eq!(world.mesh_entity_ids().count(), before + 1);
        assert!(world.despawn_mesh_entity(100));
        assert_eq!(world.mesh_entity_ids().count(), before);
        assert!(world.mesh_pose_for(100).is_none());
        assert!(!world.despawn_mesh_entity(100));
    }

    /// x0110: overlay Failed 補償 — XPBD 除去後に sparse が live のままなら mesh を戻し、
    /// SceneStore live 集合と EpochSheet（mesh ids）の存在が一致する。
    #[test]
    fn despawn_failed_physics_restore_aligns_store_and_sheet_existence() {
        use crate::live_edit::LiveEditLedger;
        use std::collections::HashSet;

        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));

        let entry = SceneEntry {
            entity_id: 100,
            blake3: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            half_extent: 0.0,
            flags: 0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            parent_entity_id: 0,
        };
        let mut world = PhysicsWorld::from_entries(
            &demo_entries_for_test(),
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
        );
        assert!(world.spawn_mesh_entry(&entry));
        // prepare snapshots compensate_entry before overlay DELETE; shared then drops the row.
        let compensate_entry = entry.clone();
        assert!(world.despawn_mesh_entity(100), "simulate apply XPBD remove");
        assert!(!world.mesh_entity_ids().any(|id| id == 100));

        // Sparse still live (Failed race) → restore from snapshot (not shared).
        assert!(led.contains_entity(100));
        assert!(LiveEditLedger::despawn_failed_needs_physics_restore(
            true,
            led.contains_entity(100)
        ));
        assert!(world.spawn_mesh_entry(&compensate_entry));

        let store_live: HashSet<u32> = led
            .entity_ids()
            .iter()
            .copied()
            .filter(|&id| led.contains_entity(id))
            .collect();
        let sheet_ids: HashSet<u32> = world.mesh_entity_ids().collect();
        assert!(
            store_live.contains(&100) && sheet_ids.contains(&100),
            "after Failed compensate, entity must exist in both SceneStore and EpochSheet meshes"
        );
        assert_eq!(
            store_live.contains(&100),
            sheet_ids.contains(&100),
            "existence bit for entity 100 must match"
        );
    }

    #[test]
    fn grab_hold_far_aim_does_not_teleport_beyond_budget() {
        let mut world = test_world();
        for _ in 0..120 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let (ux0, uy0, uz0) = world.user_root_translation(0);
        world.apply_grab(0, true, id, (bx, by, bz));
        assert_eq!(world.grab_entity_id(0), Some(id));
        let far = (ux0 + 1e6, uy0, uz0);
        for _ in 0..10 {
            world.apply_grab(0, true, id, far);
            world.step();
        }
        let (x, y, z) = world.box_pose(4).0;
        let (ux, uy, uz) = world.user_root_translation(0);
        let dx = x - ux;
        let dy = y - uy;
        let dz = z - uz;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        let max = crate::finite::MAX_GRAB_START_DISTANCE;
        assert!(
            dist <= 2.0 * max + 0.05,
            "box teleported too far: dist={dist} pos=({x},{y},{z}) root=({ux},{uy},{uz})"
        );
        assert!(x.is_finite() && y.is_finite() && z.is_finite());
        assert!(
            dx > 0.0,
            "far +X aim should keep box on +X side of root, dx={dx}"
        );
    }

    #[test]
    fn grab_hold_opposite_aim_offset_clamp_keeps_two_max_budget() {
        let mut world = test_world();
        for _ in 0..120 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let (ux, uy, uz) = world.user_root_translation(0);
        let vx = bx - ux;
        let vy = by - uy;
        let vz = bz - uz;
        let vlen = (vx * vx + vy * vy + vz * vz).sqrt();
        assert!(
            vlen > 0.05 && vlen < crate::finite::MAX_GRAB_START_DISTANCE,
            "need box inside start gate but not on root, vlen={vlen}"
        );
        let max = crate::finite::MAX_GRAB_START_DISTANCE;
        let inv = max / vlen;
        let aim0 = (ux - vx * inv, uy - vy * inv, uz - vz * inv);
        let raw_ox = bx - aim0.0;
        let raw_oy = by - aim0.1;
        let raw_oz = bz - aim0.2;
        let raw_olen = (raw_ox * raw_ox + raw_oy * raw_oy + raw_oz * raw_oz).sqrt();
        assert!(
            raw_olen > max + 0.05,
            "fixture must exercise offset clamp: raw_olen={raw_olen} max={max}"
        );
        world.apply_grab(0, true, id, aim0);
        assert_eq!(world.grab_entity_id(0), Some(id));
        let far = (ux + vx * 1e6, uy + vy * 1e6, uz + vz * 1e6);
        for _ in 0..10 {
            world.apply_grab(0, true, id, far);
            world.step();
        }
        let (x, y, z) = world.box_pose(4).0;
        let (ux1, uy1, uz1) = world.user_root_translation(0);
        let dx = x - ux1;
        let dy = y - uy1;
        let dz = z - uz1;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        assert!(x.is_finite() && y.is_finite() && z.is_finite());
        assert!(
            dist <= 2.0 * max + 0.05,
            "offset clamp regression? dist={dist} (>2·MAX) pos=({x},{y},{z}) root=({ux1},{uy1},{uz1})"
        );
        assert!(
            dist > max,
            "expected stacked aim+offset near outer shell, dist={dist}"
        );
        let along = dx * vx + dy * vy + dz * vz;
        assert!(along > 0.0, "box should remain on the box side of root");
    }

    #[test]
    fn huge_move_magnitude_does_not_teleport() {
        let mut world = test_world();
        let (x0, y0, z0) = world.user_root_translation(0);
        let dt = 1.0 / 60.0;
        world.apply_user_intent(0, 1e30, 0.0, 0.0, dt);
        world.step();
        let (x1, y1, z1) = world.user_root_translation(0);
        let dx = (x1 - x0).abs();
        // s-694: host clamps move_* to MAX_MOVE_MAGNITUDE (2.0), then * move_speed * dt.
        let max_step = DEFAULT_MOVE_SPEED * crate::finite::MAX_MOVE_MAGNITUDE * dt;
        assert!(
            dx < max_step * 1.1,
            "expected clamped step, dx={dx} max≈{max_step} from ({x0},{y0},{z0}) to ({x1},{y1},{z1})"
        );
        assert!(
            dx > max_step * 0.9,
            "huge intent should still apply full clamped speed, dx={dx} max≈{max_step}"
        );
    }

    #[test]
    fn xpbd_rows_are_dynamic_for_mesh() {
        let world = test_world();
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let sheet = world.snapshots().load_curr();
        assert!(sheet.readiness[row].contains(ReadinessMask::DYNAMIC));
        assert!(sheet.world_transforms[row].inv_mass > 0.0);
    }

    #[test]
    fn tick_keeps_prev_curr_distinct_while_falling() {
        let mut world = test_world();
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        for _ in 0..30 {
            world.step();
        }
        let prev = world.snapshots().load_prev().world_transforms[row].position;
        let curr = world.snapshots().load_curr().world_transforms[row].position;
        assert_ne!(prev, curr, "falling mesh should publish distinct Prev/Curr");
    }

    #[test]
    fn mesh_stays_finite_under_intent_pressure() {
        let mut world =
            PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let dt = 1.0 / 60.0;
        for i in 0..3600 {
            world.apply_user_intent(0, 1.0, 0.5, -0.25, dt);
            world.step();
            let p = world.world.curr.world_transforms[row].position;
            let d = world.world.curr.world_transforms[row].frame_delta_xyz;
            assert!(
                p.iter().all(|v| v.is_finite()) && d.iter().all(|v| v.is_finite()),
                "mesh non-finite at step {i}: pos={p:?} delta={d:?}"
            );
        }
        let (ux, uy, uz) = world.user_root_translation(0);
        assert!(ux.is_finite() && uy.is_finite() && uz.is_finite());
        assert!(
            ux.abs() > 1.0,
            "Intent must actually translate user_root, got ({ux},{uy},{uz})"
        );
    }

    #[test]
    fn mesh_stays_finite_idle_long_run() {
        for substeps in [1u32, 4, 8] {
            let mut world = test_world();
            world.world.substeps = substeps;
            let mesh_id = world.mesh_entity_id().unwrap();
            let row = world.entity_row(mesh_id).unwrap().row_id as usize;
            let mut prev_dx = world.world.curr.world_transforms[row].frame_delta_xyz[0];
            for i in 0..600 {
                world.step();
                let p = world.world.curr.world_transforms[row].position;
                let d = world.world.curr.world_transforms[row].frame_delta_xyz;
                assert!(
                    p.iter().all(|v| v.is_finite()) && d.iter().all(|v| v.is_finite()),
                    "mesh non-finite at idle step {i} substeps={substeps}: pos={p:?} delta={d:?}"
                );
                // Any |dx| growth toward ×substeps is the handoff bug; allow mild noise only.
                if prev_dx.abs() > 1e-6 && d[0].abs() > 1e-6 {
                    let ratio = (d[0] / prev_dx).abs();
                    assert!(
                        ratio < 1.5,
                        "frame_delta amplified at step {i} substeps={substeps}: ratio={ratio} prev={prev_dx} next={}",
                        d[0]
                    );
                }
                assert!(
                    p[0].abs() < 50.0 && p[2].abs() < 50.0,
                    "horizontal explode step {i} substeps={substeps}: pos={p:?}"
                );
                prev_dx = d[0];
            }
        }
    }

    #[test]
    fn sanitize_non_finite_zeros_frame_delta_not_origin_minus_start() {
        let mut world = test_world();
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        // Pre-explode start pose far from origin; Inf end must not become delta≈-start.
        {
            let xf = &mut world.world.curr.world_transforms[row];
            xf.position = [12.0, 3.0, -8.0];
            xf.frame_delta_xyz = [0.5, 0.0, -0.25];
            let mask = world.world.curr.readiness[row];
            world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
        }
        world.world.prev.world_transforms[row] = world.world.curr.world_transforms[row];
        world.world.curr.world_transforms[row].position = [f64::INFINITY, 0.25, f64::INFINITY];
        world.step();
        let xf = &world.world.curr.world_transforms[row];
        assert!(
            xf.is_finite(),
            "sanitize must restore finite pose, got pos={:?} delta={:?}",
            xf.position,
            xf.frame_delta_xyz
        );
        assert_eq!(
            xf.frame_delta_xyz,
            [0.0, 0.0, 0.0],
            "sanitized row must keep delta 0 (not origin - start)"
        );
        assert!(
            world.sanitize_scratch.contains(&(row as u32)),
            "sanitize_scratch must record the row for write_frame_deltas"
        );
        let support = PHYS_BALL_RADIUS as f64;
        assert!(
            (xf.position[0] - 0.0).abs() < 1e-9
                && (xf.position[1] - support).abs() < 1e-9
                && (xf.position[2] - 0.0).abs() < 1e-9,
            "expected ground support at origin, got {:?}",
            xf.position
        );
        // Next tick must not re-launch from a huge handoff delta.
        world.step();
        let xf2 = &world.world.curr.world_transforms[row];
        assert!(
            xf2.is_finite(),
            "post-sanitize tick must stay finite: {:?}",
            xf2.position
        );
        assert!(
            xf2.position[0].abs() < 1.0 && xf2.position[2].abs() < 1.0,
            "post-sanitize must not fly away, got {:?}",
            xf2.position
        );
    }

    #[test]
    fn host_body_body_contacts_separate_overlapping_boxes() {
        // P1-2 host: LBVH inequality contacts on (x00ad); boxes must not stay overlapping.
        let mut world = test_world();
        world.world.gravity = [0.0, 0.0, 0.0];
        assert_eq!(world.backend(), SimBackendKind::EpochXpbd);

        let id0 = world.boxes.entity_ids[0];
        let id1 = world.boxes.entity_ids[1];
        let r0 = world.entity_row(id0).unwrap().row_id as usize;
        let r1 = world.entity_row(id1).unwrap().row_id as usize;
        let half = world.boxes.half_extents[0];
        for &row in &[r0, r1] {
            let mask = world.world.curr.readiness[row];
            world.world.curr.readiness[row] = mask
                .with_bits(ReadinessMask::DYNAMIC)
                .without_bits(ReadinessMask::SLEEPING | ReadinessMask::GRABBED);
            world.world.curr.world_transforms[row].inv_mass = 1.0;
            world.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        }
        world.world.curr.world_transforms[r0].position = [-0.1, 1.0, 0.0];
        world.world.curr.world_transforms[r1].position = [0.1, 1.0, 0.0];

        for _ in 0..40 {
            world.step();
        }

        let a = world.world.curr.world_transforms[r0].position;
        let b = world.world.curr.world_transforms[r1].position;
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        let dz = a[2] - b[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        let radius = (3.0_f64 * (half as f64).powi(2)).sqrt();
        let min_sep = 2.0 * radius;
        assert!(
            dist + 1e-3 >= min_sep,
            "host boxes still overlapping: dist={dist} min_sep={min_sep} a={a:?} b={b:?}"
        );
        assert!(a.iter().chain(b.iter()).all(|v| v.is_finite()));
    }

    fn test_world_mvcc() -> PhysicsWorld {
        PhysicsWorld::from_entries_with_backend(
            &demo_entries_for_test(),
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::MvccXpbd,
        )
        .expect("demo scene fits one MVCC page")
    }

    #[test]
    fn dirty_survives_skipped_net_tick() {
        // x00b1: OR across skipped net ticks; pack detaches sent bits; fail restores.
        let mut world = test_world_mvcc();
        for _ in 0..20 {
            world.step();
        }
        let mut poses = Vec::new();
        let occupied = [Some("alice".into())];
        // Settle may leave unoccupied-root bits; force-clear for a clean baseline.
        let _ = world.fill_wire_dirty_poses(&occupied, 1, &mut poses);
        world.clear_all_wire_dirty_for_test();
        assert_eq!(world.wire_dirty_active_count_for_test(), 0);

        world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
        world.step();
        let after_intent = world.wire_dirty_active_count_for_test();
        assert!(after_intent > 0, "Intent + step must leave wire dirty bits");

        world.step();
        assert!(
            world.wire_dirty_active_count_for_test() >= after_intent,
            "skipped net tick must not drop accumulated dirty"
        );

        let inflight = world
            .fill_wire_dirty_poses(&occupied, 1, &mut poses)
            .expect("dirty pack should detach bits");
        assert!(
            !poses.is_empty(),
            "dirty from skipped ticks must appear on next extract"
        );
        assert!(
            poses
                .iter()
                .any(|(id, _)| *id == PhysicsWorld::user_root_entity_id(0)),
            "user_root Intent dirty must be in extract: {poses:?}"
        );
        let acc = world.wire_dirty_mask_for_test().expect("mask");
        for (a, i) in acc.iter().zip(inflight.iter()) {
            assert_eq!(
                *a & *i,
                0,
                "emitted inflight bits must be detached from acc"
            );
        }
        // Filtered leftovers (e.g. unoccupied roots) may remain — that is intentional.
        world.restore_wire_dirty_inflight_bits(std::iter::once(inflight));
        let acc2 = world.wire_dirty_mask_for_test().expect("mask");
        for (a, i) in acc2.iter().zip(inflight.iter()) {
            assert_eq!(*a & *i, *i, "empty/fail restore must OR inflight back");
        }
    }

    #[test]
    fn epoch_backend_has_no_wire_dirty() {
        let world = test_world();
        assert!(!world.uses_wire_dirty());
        assert_eq!(world.wire_dirty_active_count_for_test(), 0);
    }

    #[test]
    fn mvcc_backend_steps_and_rejects_nan_ingest() {
        let mut world = test_world_mvcc();
        assert_eq!(world.backend(), SimBackendKind::MvccXpbd);
        assert!(world.mvcc_page().is_some());
        assert!(world.uses_wire_dirty());

        for _ in 0..30 {
            world.step();
        }
        let (x, y, z) = world.moving_translation();
        assert!(
            x.is_finite() && y.is_finite() && z.is_finite(),
            "mvcc_xpbd mesh must stay finite ({x},{y},{z})"
        );

        let page = world.mvcc_page().unwrap();
        assert!(
            page.active_mask.iter().any(|&w| w != 0),
            "mvcc page should have active entities after step"
        );

        let nan = KinematicPoseF32::xyz_quat(f32::NAN, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
        assert!(
            !world.try_ingest_mvcc_kinematic_for_test(0, nan),
            "NaN kinematic ingest must be rejected"
        );
    }

    #[test]
    fn mvcc_backend_body_body_contacts_separate_boxes() {
        let mut world = test_world_mvcc();
        world.world.gravity = [0.0, 0.0, 0.0];
        if let Some(mvcc) = world.mvcc.as_mut() {
            mvcc.adapter.set_gravity([0.0, 0.0, 0.0]);
        }

        let id0 = world.boxes.entity_ids[0];
        let id1 = world.boxes.entity_ids[1];
        let r0 = world.entity_row(id0).unwrap().row_id as usize;
        let r1 = world.entity_row(id1).unwrap().row_id as usize;
        let half = world.boxes.half_extents[0];
        for &row in &[r0, r1] {
            let mask = world.world.curr.readiness[row];
            world.world.curr.readiness[row] = mask
                .with_bits(ReadinessMask::DYNAMIC)
                .without_bits(ReadinessMask::SLEEPING | ReadinessMask::GRABBED);
            world.world.curr.world_transforms[row].inv_mass = 1.0;
            world.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        }
        world.world.curr.world_transforms[r0].position = [-0.1, 1.0, 0.0];
        world.world.curr.world_transforms[r1].position = [0.1, 1.0, 0.0];

        for _ in 0..40 {
            world.step();
        }

        let a = world.world.curr.world_transforms[r0].position;
        let b = world.world.curr.world_transforms[r1].position;
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        let dz = a[2] - b[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        let radius = (3.0_f64 * (half as f64).powi(2)).sqrt();
        let min_sep = 2.0 * radius;
        assert!(
            dist + 1e-3 >= min_sep,
            "mvcc host boxes still overlapping: dist={dist} min_sep={min_sep}"
        );
    }

    #[test]
    fn mvcc_ground_contact_tick_zeros_frame_delta() {
        let mut world = PhysicsWorld::from_entries_with_backend(
            &demo_entries_for_test(),
            LocoMode::Walk,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::MvccXpbd,
        )
        .unwrap();
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let min_y = GROUND_Y + PHYS_BALL_RADIUS as f64;
        {
            let xf = &mut world.world.curr.world_transforms[row];
            xf.position = [0.0, min_y + 0.02, 0.0];
            xf.frame_delta_xyz = [0.1 * DEFAULT_DT as f32, -1.0, 0.05 * DEFAULT_DT as f32];
            let mask = world.world.curr.readiness[row];
            world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
        }
        world.step();
        let y_after = world.world.curr.world_transforms[row].position[1];
        let d = world.world.curr.world_transforms[row].frame_delta_xyz;
        assert!(
            (y_after - min_y).abs() < 1e-9,
            "mvcc contact tick must clamp to ground, y_after={y_after}"
        );
        assert!(
            world.ground_scratch.contains(&(row as u32)),
            "mvcc contact tick must mark row grounded"
        );
        assert!(
            d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
            "mvcc contact tick frame_delta must be 0, got {d:?}"
        );
    }

    #[test]
    fn mvcc_grab_hold_follows_aim_then_drops() {
        let mut world = test_world_mvcc();
        for _ in 0..120 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let aim0 = (bx - 0.1, by, bz - 0.2);
        world.apply_grab(0, true, id, aim0);
        assert_eq!(world.grab_entity_id(0), Some(id));
        let row = world.entity_row(id).unwrap().row_id as usize;
        world.step();
        assert_eq!(
            world.mvcc_page().unwrap().holder_at(row),
            0,
            "page holder must mirror Grab slot 0"
        );
        let aim1 = (aim0.0 + 3.0, aim0.1 + 2.5, aim0.2);
        for _ in 0..10 {
            world.apply_grab(0, true, id, aim1);
            world.step();
        }
        let (x, y, z) = world.box_pose(4).0;
        assert!(
            (x - (bx + 3.0)).abs() < 0.05 && (y - (by + 2.5)).abs() < 0.05 && (z - bz).abs() < 0.05,
            "mvcc expected grab follow, got ({x},{y},{z})"
        );
        world.apply_grab(0, false, 0, aim1);
        assert!(world.grab_entity_id(0).is_none());
        world.step();
        assert_eq!(
            world.mvcc_page().unwrap().holder_at(row),
            NO_HOLDER,
            "release must clear page holder"
        );
    }

    #[test]
    fn mvcc_page_holder_tracks_pass_held_slot() {
        let mut world = test_world_mvcc();
        for _ in 0..60 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let (x0, y0, z0) = world.user_root_translation(0);
        world.teleport_user_root(1, (x0 + 0.5, y0, z0));
        world.apply_grab(0, true, id, (bx, by, bz));
        let row = world.entity_row(id).unwrap().row_id as usize;
        world.step();
        assert_eq!(world.mvcc_page().unwrap().holder_at(row), 0);
        assert!(world.pass_held(0, 1));
        world.step();
        assert_eq!(
            world.mvcc_page().unwrap().holder_at(row),
            1,
            "page holder must follow pass_held to slot 1"
        );
    }

    fn assert_worlds_bit_equal(a: &PhysicsWorld, b: &PhysicsWorld) {
        assert_eq!(a.entity_count(), b.entity_count());
        let mut ids: Vec<u32> = a.entity_rows.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let ra = a.entity_row(id).unwrap().row_id as usize;
            let rb = b.entity_row(id).unwrap().row_id as usize;
            let xa = &a.world.curr.world_transforms[ra];
            let xb = &b.world.curr.world_transforms[rb];
            for i in 0..3 {
                assert_eq!(
                    xa.position[i].to_bits(),
                    xb.position[i].to_bits(),
                    "pos mismatch entity={id} axis={i}"
                );
            }
            for i in 0..4 {
                assert_eq!(
                    xa.rotation[i].to_bits(),
                    xb.rotation[i].to_bits(),
                    "rot mismatch entity={id} axis={i}"
                );
            }
            for i in 0..3 {
                assert_eq!(
                    xa.frame_delta_xyz[i].to_bits(),
                    xb.frame_delta_xyz[i].to_bits(),
                    "delta mismatch entity={id} axis={i}"
                );
            }
            let ma = a.world.curr.readiness[ra];
            let mb = b.world.curr.readiness[rb];
            assert_eq!(
                ma.contains(ReadinessMask::SLEEPING),
                mb.contains(ReadinessMask::SLEEPING),
                "SLEEPING mismatch entity={id}"
            );
            assert_eq!(
                ma.contains(ReadinessMask::GRABBED),
                mb.contains(ReadinessMask::GRABBED),
                "GRABBED mismatch entity={id}"
            );
        }
    }

    fn planned_handover_continues_for(backend: SimBackendKind) {
        let entries = demo_entries_for_test();
        let mut old = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
        )
        .expect("old world");
        for _ in 0..90 {
            old.step();
        }
        // Grab a box so holder survives export/import.
        let id = old.boxes.entity_ids[0];
        let (bx, by, bz) = old.box_pose(0).0;
        old.apply_grab(0, true, id, (bx, by, bz));
        // Force SLEEPING on a non-held mesh so flags→readiness restore is covered.
        if let Some(mesh_id) = old.mesh_entity_id() {
            let row = old.entity_row(mesh_id).unwrap().row_id as usize;
            let mask = old.world.curr.readiness[row];
            old.world.curr.readiness[row] = mask.with_bits(ReadinessMask::SLEEPING);
        }
        old.step();
        let sim_tick = 91u64;
        let exported = old.export_sim_state("local", 1, 1, sim_tick, 45);
        assert!(!exported.entities.is_empty());
        assert!(exported.entities.iter().any(|e| e.holder == 1));

        let key = alchemy_protocol::wire_crypto::generate_signing_key();
        let mut signed = exported.clone();
        alchemy_protocol::wire_crypto::sign_sim_state(&key, &mut signed);
        let plain = signed.encode_to_vec();
        let room_key = [0x42u8; 32];
        let env = alchemy_protocol::wire_aead::seal(
            &room_key,
            "local",
            0,
            alchemy_protocol::wire_aead::AeadKind::SimState,
            &plain,
        )
        .expect("seal");
        let opened = alchemy_protocol::wire_aead::open(
            &room_key,
            "local",
            0,
            alchemy_protocol::wire_aead::AeadKind::SimState,
            &env,
        )
        .expect("open");
        let decoded = alchemy_protocol::decode_limits::decode_sim_state_checked(&opened)
            .expect("decode+limits");
        alchemy_protocol::wire_crypto::verify_sim_state(
            &alchemy_protocol::wire_crypto::public_key_bytes(&key),
            &decoded,
        )
        .expect("verify");
        assert!(alchemy_protocol::wire_crypto::sim_state_entities_finite(
            &decoded
        ));

        let mut resumed = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
            &decoded,
            SimStateImportKind::Planned,
        )
        .expect("resume");
        assert_eq!(resumed.grab_entity_id(0), Some(id));

        let mut control = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
            &decoded,
            SimStateImportKind::Planned,
        )
        .expect("control twin");

        for _ in 0..60 {
            resumed.step();
            control.step();
            old.step();
        }
        assert_worlds_bit_equal(&resumed, &control);
        // Same binary: resumed twin matches the continuously stepped old host.
        assert_worlds_bit_equal(&resumed, &old);
    }

    #[test]
    fn planned_handover_continues_trajectory_epoch() {
        planned_handover_continues_for(SimBackendKind::EpochXpbd);
    }

    #[test]
    fn planned_handover_continues_trajectory_mvcc() {
        planned_handover_continues_for(SimBackendKind::MvccXpbd);
    }

    #[test]
    fn sim_state_flags_zero_keeps_cold_readiness() {
        let entries = demo_entries_for_test();
        let mut old = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
        )
        .expect("old");
        for _ in 0..30 {
            old.step();
        }
        let mesh_id = old.mesh_entity_id().expect("mesh");
        let row_before = old.entity_row(mesh_id).unwrap().row_id as usize;
        assert!(old.world.curr.readiness[row_before].contains(ReadinessMask::ALLOCATED));
        assert!(old.world.curr.readiness[row_before].is_ready(ReadinessMask::DYNAMIC));

        let mut crash_seed = old.export_sim_state("local", 1, 1, 30, 15);
        for e in &mut crash_seed.entities {
            e.flags = 0; // crash snapshot contract
            e.dx = 0.0;
            e.dy = 0.0;
            e.dz = 0.0;
        }
        let resumed = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
            &crash_seed,
            SimStateImportKind::CrashPoseOnly,
        )
        .expect("resume");
        let row = resumed.entity_row(mesh_id).unwrap().row_id as usize;
        assert!(
            resumed.world.curr.readiness[row].contains(ReadinessMask::ALLOCATED),
            "flags==0 must not wipe ALLOCATED"
        );
        assert!(
            resumed.world.curr.readiness[row].is_ready(ReadinessMask::DYNAMIC),
            "flags==0 must not wipe DYNAMIC"
        );
        assert!(
            PhysicsWorld::from_sim_state_with_backend(
                &entries,
                LocoMode::Noclip,
                DEFAULT_MOVE_SPEED,
                SimBackendKind::EpochXpbd,
                &crash_seed,
                SimStateImportKind::Planned,
            )
            .is_err(),
            "planned must reject all-zero flags"
        );

        // CrashPoseOnly must ignore non-zero wire flags (keep cold mask).
        let mut sneaky = crash_seed.clone();
        for e in &mut sneaky.entities {
            e.flags = ReadinessMask::SLEEPING as u32;
        }
        let resumed2 = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
            &sneaky,
            SimStateImportKind::CrashPoseOnly,
        )
        .expect("crash ignores flags");
        let row2 = resumed2.entity_row(mesh_id).unwrap().row_id as usize;
        assert!(
            !resumed2.world.curr.readiness[row2].contains(ReadinessMask::SLEEPING),
            "CrashPoseOnly must not apply wire SLEEPING"
        );
        assert!(resumed2.world.curr.readiness[row2].is_ready(ReadinessMask::DYNAMIC));
    }

    #[test]
    fn sim_state_restores_sleeping_readiness_flags() {
        let entries = demo_entries_for_test();
        let mut old = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
        )
        .expect("old");
        let mesh_id = old.mesh_entity_id().expect("mesh");
        let row = old.entity_row(mesh_id).unwrap().row_id as usize;
        let mask = old.world.curr.readiness[row];
        old.world.curr.readiness[row] = mask.with_bits(ReadinessMask::SLEEPING);
        let exported = old.export_sim_state("local", 1, 1, 1, 0);
        let e = exported
            .entities
            .iter()
            .find(|e| e.id == mesh_id)
            .expect("mesh entity");
        assert_ne!(e.flags & (ReadinessMask::SLEEPING as u32), 0);

        let resumed = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
            &exported,
            SimStateImportKind::Planned,
        )
        .expect("resume");
        let row2 = resumed.entity_row(mesh_id).unwrap().row_id as usize;
        assert!(
            resumed.world.curr.readiness[row2].contains(ReadinessMask::SLEEPING),
            "SLEEPING must survive sim_state roundtrip"
        );
    }

    #[test]
    fn mvcc_rotation_only_grab_marks_wire_dirty_and_emits_rot() {
        let mut world = test_world_mvcc();
        for _ in 0..30 {
            world.step();
        }
        let id = 10u32;
        let (bx, by, bz) = world.box_pose(0).0;
        // Move user_root near box 0 and grab without changing position.
        world.teleport_user_root(0, (bx, by, bz + 1.0));
        world.apply_grab_with_rot(0, true, id, (bx, by, bz), [0.0, 0.0, 0.0, 1.0]);
        world.step();

        let occupied = [Some("alice".into())];
        let mut poses = Vec::new();
        let _ = world.fill_wire_dirty_poses(&occupied, 1, &mut poses);
        world.clear_all_wire_dirty_for_test();
        assert_eq!(world.wire_dirty_active_count_for_test(), 0);

        // Keep aim identical (zero position change), rotate 90 deg around +Y.
        let half = std::f32::consts::FRAC_PI_4;
        let target_rot = [0.0, half.sin(), 0.0, half.cos()];
        let (bx_now, by_now, bz_now) = world.box_pose(0).0;
        world.apply_grab_with_rot(0, true, id, (bx_now, by_now, bz_now), target_rot);
        world.step();

        poses.clear();
        let inflight = world
            .fill_wire_dirty_poses(&occupied, 1, &mut poses)
            .expect("rotation-only grab update must produce wire dirty");
        assert!(
            inflight.iter().any(|&w| w != 0),
            "inflight mask must be non-zero"
        );
        let (_, pose) = poses
            .iter()
            .find(|(eid, _)| *eid == id)
            .expect("rotated entity must be emitted in wire dirty poses");
        assert!(
            (pose.qy - f64::from(target_rot[1])).abs() < 1e-4
                && (pose.qw - f64::from(target_rot[3])).abs() < 1e-4,
            "emitted wire rotation must match target_rot, got ({}, {}, {}, {})",
            pose.qx,
            pose.qy,
            pose.qz,
            pose.qw
        );
    }

    #[test]
    fn spawn_duplicate_subtree_clones_parent_child_boxes_with_offset() {
        let mut world = PhysicsWorld::from_entries(
            &alchemy_shared_sim::demo::demo_scene_entries(),
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
        );
        let parent = world.boxes.entity_ids[0];
        let child = world.boxes.entity_ids[1];
        world.queue_live_reparent(child, parent).expect("reparent");
        world.step();

        let p_row = world.entity_row(parent).unwrap().row_id as usize;
        let c_row = world.entity_row(child).unwrap().row_id as usize;
        let orig_p_pos = world.world.curr.world_transforms[p_row].position;
        let orig_c_pos = world.world.curr.world_transforms[c_row].position;

        let mut store = alchemy_shared_sim::SceneStore::new();
        assert!(store.seed_node(parent, None));
        assert!(store.seed_node(child, Some(parent)));
        let prefab = alchemy_shared_sim::export_subtree_prefab(&store, parent).unwrap();
        let mut next_e = 500u32;
        let mut next_c = 1u64;
        let plan = alchemy_shared_sim::remap_subtree_prefab(
            &prefab,
            None,
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let cid = next_c;
                next_c += 1;
                Some(cid)
            },
            alchemy_shared_sim::ExternalRefPolicy::Keep,
            alchemy_shared_sim::OpTimestamp::new(5, 1),
        )
        .unwrap();

        // Offset far enough from the 3x3 demo grid so XPBD body-body contact does not shove them.
        let offset = [4.0, 0.25, -4.0];
        world
            .spawn_duplicate_subtree(&plan, offset)
            .expect("spawn duplicate");
        world.step();

        let new_parent = plan.remap.entity_map[0].1;
        let new_child = plan.remap.entity_map[1].1;
        let np_row = world.entity_row(new_parent).unwrap().row_id as usize;
        let nc_row = world.entity_row(new_child).unwrap().row_id as usize;
        assert_eq!(world.topo.parent_of[nc_row], np_row as u32);
        let new_p_pos = world.world.curr.world_transforms[np_row].position;
        let new_c_pos = world.world.curr.world_transforms[nc_row].position;
        assert!((new_p_pos[0] - (orig_p_pos[0] + offset[0])).abs() < 1e-2);
        assert!((new_p_pos[2] - (orig_p_pos[2] + offset[2])).abs() < 1e-2);
        assert!((new_c_pos[0] - (orig_c_pos[0] + offset[0])).abs() < 1e-2);
        assert!((new_c_pos[2] - (orig_c_pos[2] + offset[2])).abs() < 1e-2);

        // Rollback removes duplicated boxes cleanly without corrupting originals.
        world.rollback_duplicate_entities(&plan.remap.entity_map);
        assert!(world.entity_row(new_parent).is_none());
        assert!(world.entity_row(new_child).is_none());
        assert!(world.entity_row(parent).is_some());
        assert!(world.entity_row(child).is_some());
    }

    #[test]
    fn same_tick_reparent_then_duplicate_succeeds() {
        let mut world = PhysicsWorld::from_entries(
            &alchemy_shared_sim::demo::demo_scene_entries(),
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
        );
        let parent = world.boxes.entity_ids[0];
        let child = world.boxes.entity_ids[1];
        let other = world.boxes.entity_ids[2];

        // Queue a Reparent in the same tick BEFORE Duplicate grows the sheet.
        world
            .queue_live_reparent(other, parent)
            .expect("reparent 1");

        let mut store = alchemy_shared_sim::SceneStore::new();
        assert!(store.seed_node(parent, None));
        assert!(store.seed_node(child, Some(parent)));
        let prefab = alchemy_shared_sim::export_subtree_prefab(&store, parent).unwrap();
        let mut next_e = 600u32;
        let mut next_c = 1u64;
        let plan = alchemy_shared_sim::remap_subtree_prefab(
            &prefab,
            None,
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let cid = next_c;
                next_c += 1;
                Some(cid)
            },
            alchemy_shared_sim::ExternalRefPolicy::Keep,
            alchemy_shared_sim::OpTimestamp::new(5, 1),
        )
        .unwrap();

        world
            .spawn_duplicate_subtree(&plan, [4.0, 0.0, -4.0])
            .expect("duplicate after same-tick reparent must succeed");
        world.step();

        let new_parent = plan.remap.entity_map[0].1;
        let new_child = plan.remap.entity_map[1].1;
        let np_row = world.entity_row(new_parent).unwrap().row_id as usize;
        let nc_row = world.entity_row(new_child).unwrap().row_id as usize;
        let p_row = world.entity_row(parent).unwrap().row_id as usize;
        let o_row = world.entity_row(other).unwrap().row_id as usize;
        assert_eq!(world.topo.parent_of[o_row], p_row as u32);
        assert_eq!(world.topo.parent_of[nc_row], np_row as u32);
    }

    #[test]
    fn planned_handover_restores_duplicated_box_and_mesh_subtree_and_ledger() {
        use crate::live_edit::LiveEditLedger;

        let mesh_hex = "ab".repeat(32);
        let mut entries = vec![
            SceneEntry {
                entity_id: alchemy_protocol::USER_ROOT_ENTITY_FIRST,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 10,
                half_extent: 0.3,
                flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
                x: 1.0,
                y: 1.0,
                z: 0.0,
                a: 1.0,
                r: 0.2,
                g: 0.8,
                b: 0.3,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 11,
                parent_entity_id: 10,
                blake3: mesh_hex.clone(),
                x: 3.0,
                y: 1.0,
                z: 0.0,
                a: 1.0,
                r: 0.9,
                g: 0.9,
                b: 0.9,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 12,
                half_extent: 0.4,
                flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
                x: -2.0,
                y: 1.0,
                z: 0.0,
                a: 1.0,
                r: 0.5,
                g: 0.5,
                b: 0.5,
                ..Default::default()
            },
        ];
        // Ensure deterministic order.
        entries.sort_by_key(|e| e.entity_id);

        let mut old_world = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            4.0,
            SimBackendKind::default(),
        )
        .unwrap();
        let mut old_led = LiveEditLedger::default();
        for e in &entries {
            assert!(old_led.note_spawn_entry(e));
        }
        assert!(old_led
            .apply_attach_component(10, 50, alchemy_shared_sim::ComponentKind::Light)
            .is_success());

        let plan = old_led
            .prepare_duplicate_subtree(10, 12)
            .expect("duplicate plan");
        let new_box = plan.remap.entity_map[0].1;
        let new_mesh = plan.remap.entity_map[1].1;
        old_world
            .spawn_duplicate_subtree(&plan, [3.0, 0.0, -2.0])
            .expect("spawn duplicate");
        // Live edits before handover:
        // 1) despawn canonical box 12
        assert!(matches!(
            old_led.note_live_despawn(12),
            crate::live_edit::NoteLiveDespawn::Trashed { .. }
        ));
        assert!(old_world.despawn_mesh_entity(12));
        // 2) un-parent canonical mesh 11 back to world root (0)
        assert!(old_led.apply_reparent(11, 0).is_success());
        assert!(old_world.queue_live_reparent(11, 0).is_ok());
        // 3) live-edit canonical box 10 color and clear grabbable flag
        assert!(old_led
            .apply_set_field(
                10,
                alchemy_protocol::edit_field_id::COLOR_RGBA,
                alchemy_shared_sim::PropValue::F32x4([0.9, 0.1, 0.2, 1.0]),
            )
            .is_success());
        assert!(old_led
            .apply_set_field(
                10,
                alchemy_protocol::edit_field_id::FLAGS,
                alchemy_shared_sim::PropValue::U32(0),
            )
            .is_success());
        old_world.step();

        let mut exported = old_world.export_sim_state("local", 1, old_led.tip, 1, 1);
        let mut proto_snap = old_led.room_snapshot().to_proto();
        proto_snap.duplicate_origins = old_led.export_duplicate_origins();
        exported.scene_snapshot = Some(proto_snap);

        // New host boots from canonical `entries` (duplicates not yet Saved) + `SimState`.
        let mut resumed_world = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            4.0,
            SimBackendKind::default(),
            &exported,
            SimStateImportKind::Planned,
        )
        .expect("handover resume must materialize duplicated entities");
        resumed_world.step();

        // Both duplicated box (with grabbable + half_extent) and mesh exist in resumed physics.
        assert!(resumed_world.entity_row(new_box).is_some());
        assert!(resumed_world.entity_row(new_mesh).is_some());
        // Trashed canonical box 12 must NOT resurrect in resumed physics.
        assert!(resumed_world.entity_row(12).is_none());
        let box_idx = resumed_world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == new_box)
            .expect("duplicated box materialized in boxes");
        assert!((resumed_world.boxes.half_extents[box_idx] - 0.3).abs() < 1e-6);
        assert!(resumed_world.boxes.grabbable[box_idx]);
        assert!(resumed_world.meshes.contains(&new_mesh));

        // Live-edited canonical box 10 color and cleared grabbable flag survived handover.
        let src_box_idx = resumed_world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == 10)
            .expect("canonical box 10");
        assert!(!resumed_world.boxes.grabbable[src_box_idx]);
        assert!((resumed_world.color_for(10).0 - 0.9).abs() < 1e-6);

        // Parent-child topology restored (duplicate child under duplicate box; mesh 11 at root).
        let nb_row = resumed_world.entity_row(new_box).unwrap().row_id as usize;
        let nm_row = resumed_world.entity_row(new_mesh).unwrap().row_id as usize;
        let m11_row = resumed_world.entity_row(11).unwrap().row_id as usize;
        assert_eq!(resumed_world.topo.parent_of[nm_row], nb_row as u32);
        assert_eq!(resumed_world.topo.parent_of[m11_row], u32::MAX);

        // Resumed LiveEditLedger keeps duplicate provenance, pending_despawns, and components.
        let mut resumed_led = LiveEditLedger::default();
        let canonical_ids: std::collections::HashSet<u32> =
            entries.iter().map(|e| e.entity_id).collect();
        let proto = exported.scene_snapshot.as_ref().unwrap();
        let snap = alchemy_shared_sim::RoomSnapshot::from_proto(proto);
        resumed_led.restore_from_sim_state(
            &snap,
            &proto.duplicate_origins,
            &canonical_ids,
            &exported.entities,
        );
        assert_eq!(resumed_led.duplicate_source_of(new_box), Some(10));
        assert_eq!(resumed_led.duplicate_source_of(new_mesh), Some(11));
        assert!(resumed_led.pending_despawns.contains(&12));
        assert!((resumed_led.half_extent_of(new_box) - 0.3).abs() < 1e-6);
        assert!(resumed_led
            .export_component_records()
            .iter()
            .any(|c| c.owner_entity_id == new_box));
    }

    #[test]
    fn s14_grab_gated_refuses_fresh_start_when_disallowed_and_keeps_active_hold() {
        let mut world = test_world();
        let box_id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let aim = (bx - 0.1, by, bz - 0.2);

        // Fresh grab blocked when `allow_start = false` (peer holds SoftLease).
        world.apply_grab_with_rot_gated(0, true, box_id, aim, [0.0; 4], false);
        assert_eq!(world.grab_entity_id(0), None);

        // Fresh grab succeeds when `allow_start = true`.
        world.apply_grab_with_rot_gated(0, true, box_id, aim, [0.0; 4], true);
        assert_eq!(world.grab_entity_id(0), Some(box_id));

        // Active grab continues even if `allow_start` is false on subsequent ticks.
        world.apply_grab_with_rot_gated(0, true, box_id, aim, [0.0; 4], false);
        assert_eq!(world.grab_entity_id(0), Some(box_id));

        // Explicit fail-closed release clears grab without resetting user root.
        world.release_grab_for_slot(0);
        assert_eq!(world.grab_entity_id(0), None);
    }
}
