//! World view, procedural draw definitions, pending mesh snapshots, and volatile overrides.
//!
//! Guarantees: cohesive world-state value contracts shared between `SharedState`, `SceneGpu`,
//! and room remount workers, including vertex/VRAM budget admission and volatile override tracking.
//! Non-guarantees: thread synchronization (`SharedState` owns ArcSwap / ConcurrentSlab tables;
//! s-1094) or GPU uploads (see `gpu`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::mesh::CpuMesh;

use super::pose::{EntityPose, BOX_HALF_EXTENT};

/// Procedural geometry selected for an entity's draw entry in [`BoxDefs`] (s-772 / s-812).
///
/// Absent entry in [`BoxDefs::draw_shapes`] defaults to the legacy unit cube at
/// [`BoxDefs::half_extents`], keeping Manifest / primitive / legacy paths unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProceduralDrawShape {
    /// Axis-aligned box scaled by `half_extents * 2.0`.
    Box { half_extents: [f32; 3] },
    /// UV sphere scaled uniformly by `radius * 2.0` (`segments` = canonical longitude count).
    Sphere { radius: f32, segments: u32 },
    /// XZ plane quad scaled by `(width, 1.0, depth)` (`QuadMesh` · s-812).
    Quad { width: f32, depth: f32 },
    /// Right circular cone scaled by `(radius * 2.0, height, radius * 2.0)` (`ConeMesh` · s-926).
    Cone {
        radius: f32,
        height: f32,
        sides: u32,
    },
}

/// Local-space OBB hit volume (`half_extents`, `offset`) for Grab / client ray-pick (s-883).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrabHitObb {
    pub half_extents: [f32; 3],
    pub offset: [f32; 3],
}

/// Manifest cuboid / procedural draw defs shared by draw / Grab (Arc swap on Manifest apply).
#[derive(Clone, Default)]
pub struct BoxDefs {
    pub grabbable: HashSet<u32>,
    /// Procedural **draw** half-extents: MeshRenderer projection, or node
    /// `HALF_EXTENT` when Material／MeshRenderer are not enabled (Manifest /
    /// primitive, and intermediate kinds like BoxMesh-only). Material-only
    /// draw from `HALF_EXTENT` was removed in s-737.
    pub half_extents: HashMap<u32, f32>,
    /// Optional explicit procedural draw geometry resolved from `MeshRenderer` → [`alchemy_shared_sim::MeshAssetView`] (s-772).
    pub draw_shapes: HashMap<u32, ProceduralDrawShape>,
    /// Grab / client-hit half-extents when the move target lacks draw projection
    /// (s-735 ObjectRoot; Size from subtree Collider). Prefer over
    /// [`Self::half_extents`] for pick; does **not** feed GPU box draws.
    pub grab_half_extents: HashMap<u32, f32>,
    /// Grab / client-hit anisotropic local OBB bounds (`half_extents` + `offset`) projected from
    /// [`alchemy_shared_sim::entity_grab_hit_collider_view`] (s-883). Prefer over uniform
    /// [`Self::grab_half_extents`] / [`Self::half_extents`] for Desktop/XR ray pick.
    pub grab_hit_obbs: HashMap<u32, GrabHitObb>,
    /// Resolved `StaticMesh` component draw definitions (`entity_id` → canonical lowercase 64-hex
    /// `blake3` shared via `Arc<str>` to avoid per-frame clones in `refresh_draw_pose_cache`) (s-814).
    ///
    /// Drawn with the entity's exact Transform and `Material` (without legacy coin tilt / auto-scale),
    /// kept separate from legacy `SceneEntry.blake3` (`scene_meshes`) and procedural `draw_shapes`.
    pub static_meshes: HashMap<u32, Arc<str>>,
    /// Resolved `PlanarMirror` component draw definitions (`entity_id` → [`alchemy_shared_sim::PlanarMirrorView`]).
    ///
    /// Only entities whose resolved procedural mesh is `QuadMesh` enter this map (fail-closed).
    pub planar_mirrors: HashMap<u32, alchemy_shared_sim::PlanarMirrorView>,
}

impl BoxDefs {
    /// Half-extent used for Desktop/XR Grab pick (grab map → draw map → default).
    #[inline]
    pub fn grab_half_extent(&self, id: u32) -> f32 {
        self.grab_half_extents
            .get(&id)
            .or_else(|| self.half_extents.get(&id))
            .copied()
            .unwrap_or(BOX_HALF_EXTENT)
    }

    /// Local OBB (`half_extents`, `offset`) used for Desktop/XR Grab pick (s-883).
    ///
    /// Prefers [`Self::grab_hit_obbs`], falling back to uniform [`Self::grab_half_extent`]
    /// with zero offset for legacy Manifest / primitive cuboids.
    #[inline]
    pub fn grab_hit_obb(&self, id: u32) -> GrabHitObb {
        if let Some(&obb) = self.grab_hit_obbs.get(&id) {
            return obb;
        }
        let he = self.grab_half_extent(id);
        GrabHitObb {
            half_extents: [he, he, he],
            offset: [0.0, 0.0, 0.0],
        }
    }

    /// Resolve procedural draw geometry for `id` (`draw_shapes` override → uniform cube from `half_extents`).
    #[inline]
    pub fn draw_shape(&self, id: u32) -> Option<ProceduralDrawShape> {
        if let Some(&shape) = self.draw_shapes.get(&id) {
            return Some(shape);
        }
        self.half_extents
            .get(&id)
            .map(|&he| ProceduralDrawShape::Box {
                half_extents: [he, he, he],
            })
    }
}

/// Pose table + tick gate under one lock (x0023: snapshot/delta race-free).
#[derive(Default)]
pub struct WorldView {
    pub last_frame_tick: Option<u64>,
    /// True when [`Self::last_frame_tick`] was committed by Room `…/frame` or snapshot (x00c0).
    /// False after a partial cell apply so same-tick Room may override under 併読,
    /// and additional cell samples may merge (x00c3).
    pub last_frame_from_room: bool,
    /// Entity ids that survived a cell upsert on the current [`Self::last_frame_tick`]
    /// (x00c3). Later same-tick removes skip a guarded id only when **that id** has no
    /// upsert in the same frame (per-id remove-only → cross-cell upsert wins). If the
    /// frame also upserts the id, within-frame remove still wins.
    /// Cleared on tick advance / Room / snapshot. Opt-in hot path only; grows with distinct
    /// dirty upsert ids per tick (no hard cap — reuse via clear at tick boundary; cell 既定化
    /// 時は dirty 予算と合わせて見直す).
    pub cell_tick_upsert_guard: std::collections::HashSet<u32>,
    pub entities: std::collections::HashMap<u32, EntityPose>,
    /// Latest wire `Entity.holder` per Frame/Snapshot-applied entity id (synced on upsert /
    /// remove / replace / prune / LOD; Manifest-only initial seeds before first Frame stay absent
    /// and fall back to the distance heuristic; #558).
    pub entity_holders: std::collections::HashMap<u32, u32>,
}

/// Job sent to the `mesh-remount` background worker (`room.rs`) (x007d / #354 / s-814).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MeshRemountJob {
    /// Legacy `SceneEntry.blake3` (64-hex; fetched from connected `assets_url`).
    LegacyBlake3(String),
    /// `StaticMesh` component `alch://` Asset URI (authority-checked before any HTTP GET).
    StaticMeshUri { blake3: String, uri: String },
    /// Room has neither legacy `SceneEntry.blake3` nor resolved `StaticMesh` URIs.
    ClearMeshes(String),
}

/// Side effect for [`crate::scene::SharedState::try_apply_world_remount`] (x007d / #354).
#[derive(Debug, Clone)]
pub enum RemountedBlake3Update {
    Unchanged,
    /// Insert one successfully remounted blake3 (multi-GLB set).
    Insert(String),
    /// Clear the whole remounted set (Leave / host-generation / no-mesh Manifest).
    Clear,
}

/// Side effect for [`crate::scene::SharedState::try_apply_world_remount`] (x007d).
#[derive(Debug, Clone)]
pub enum AssetStatusUpdate {
    Unchanged,
    Clear,
    Set(String),
}

/// Cumulative pending world-mesh state for Desktop + XR companion remount (#354).
///
/// Surfaces clone this when [`crate::scene::SharedState::pending_mesh_epoch`] advances. Dual surfaces each
/// keep their own applied epoch and re-read the same cumulative snapshot (no drain).
#[derive(Clone, Debug, Default)]
pub struct PendingWorldMeshState {
    /// MainHub / Leave: skip floor + world GLB draw.
    pub empty_shell: bool,
    /// blake3 hex → CPU mesh (ignored when `empty_shell`).
    pub meshes: HashMap<String, CpuMesh>,
    /// Per-entity and room-wide vertex/VRAM budget tracker (S16).
    pub budget: crate::asset_decode_budget::RoomAssetBudgetTracker,
}

impl PendingWorldMeshState {
    pub fn empty_shell() -> Self {
        Self {
            empty_shell: true,
            meshes: HashMap::new(),
            budget: crate::asset_decode_budget::RoomAssetBudgetTracker::standard(),
        }
    }

    #[cfg(test)]
    pub fn upsert(&mut self, blake3: String, mesh: CpuMesh) {
        self.empty_shell = false;
        self.meshes.insert(blake3, mesh);
    }

    /// Admit `mesh` under per-entity and room-wide vertex/VRAM caps (S16).
    ///
    /// When over budget, stores a lightweight fallback cube instead of the heavy mesh and
    /// returns `Some(reason)` so callers can surface status without stalling or crashing.
    pub fn upsert_with_budget(&mut self, blake3: String, mesh: CpuMesh) -> Option<String> {
        use crate::asset_decode_budget::{estimate_mesh_usage, RoomAssetBudgetDecision};
        self.empty_shell = false;
        let usage = estimate_mesh_usage(
            mesh.positions.len(),
            mesh.indices.len(),
            mesh.base_color.as_ref().map(|i| (i.width, i.height)),
        );
        match self.budget.try_admit(&blake3, usage) {
            RoomAssetBudgetDecision::Accept => {
                self.meshes.insert(blake3, mesh);
                None
            }
            RoomAssetBudgetDecision::FallbackBox { reason } => {
                self.meshes
                    .insert(blake3, crate::mesh::placeholder_error_mesh());
                Some(reason)
            }
        }
    }

    pub fn retain_keys(&mut self, keep: &HashSet<String>) {
        self.meshes.retain(|blake3, _| keep.contains(blake3));
        self.budget.retain(keep);
    }

    pub fn clear_to_empty_shell(&mut self) {
        self.empty_shell = true;
        self.meshes.clear();
        self.budget.clear();
    }

    /// Joined room with no mesh blake3: keep floor path off empty-shell, drop GLB cache.
    pub fn clear_meshes_keep_session(&mut self) {
        self.empty_shell = false;
        self.meshes.clear();
        self.budget.clear();
    }
}

/// In-flight Inventory Take out spawn batch (#355).
///
/// Guarantees: pending op_ids, put-loop open flag, sticky reject, and status share one
/// mutex so EditCommit / put Done / abandon cannot TOCTOU each other.
/// Non-guarantees: wire reject detail beyond `EditReject` codes.
#[derive(Debug, Default)]
pub struct InventorySpawnBatch {
    /// Monotonic id for the open batch; stale workers must not touch a newer one.
    pub generation: u64,
    pub pending_op_ids: HashSet<u64>,
    /// True while paced puts are still in progress.
    pub puts_active: bool,
    /// True after abandon/put-fail/discard — further commits must not write status.
    pub abandoned: bool,
    pub had_reject: bool,
    pub status: Option<String>,
}

/// Borrowed / wire-agnostic Ring 2 visual override item accepted by
/// [`VolatileVisualOverrides::apply_wire`] (s-898: compatible with both Protobuf slices and
/// FlatBuffers `Vector` iterators).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualOverrideEntry {
    pub component_id: u64,
    pub kind: u32,
    pub v0: f32,
    pub v1: f32,
    pub v2: f32,
}

impl From<&alchemy_protocol::VolatileVisualOverride> for VisualOverrideEntry {
    #[inline]
    fn from(ov: &alchemy_protocol::VolatileVisualOverride) -> Self {
        Self {
            component_id: ov.component_id,
            kind: ov.kind,
            v0: ov.v0,
            v1: ov.v1,
            v2: ov.v2,
        }
    }
}

impl From<&alchemy_protocol::frame_delta::VisualOverride> for VisualOverrideEntry {
    #[inline]
    fn from(ov: &alchemy_protocol::frame_delta::VisualOverride) -> Self {
        Self {
            component_id: ov.component_id(),
            kind: ov.kind(),
            v0: ov.v0(),
            v1: ov.v1(),
            v2: ov.v2(),
        }
    }
}

/// Dual-AST Ring 2 volatile visual overrides received via `RenderFrame.visual_overrides` (S24).
///
/// Applied ephemerally in `FrameLightsPacker` and `MaterialTableGpu` without mutating Ring 1
/// `SceneStore` or bumping `scene_rev`.
#[derive(Debug, Default, Clone)]
pub struct VolatileVisualOverrides {
    /// Monotonic revision bumped only when `material_emissive` entries change (S24).
    pub emissive_rev: u64,
    pub light_intensity: HashMap<u64, f32>,
    pub material_emissive: HashMap<u64, [f32; 3]>,
}

impl VolatileVisualOverrides {
    pub fn apply_wire<I>(&mut self, overrides: I)
    where
        I: IntoIterator<Item = VisualOverrideEntry>,
    {
        let mut iter = overrides.into_iter().peekable();
        if iter.peek().is_none()
            && self.light_intensity.is_empty()
            && self.material_emissive.is_empty()
        {
            return;
        }
        self.light_intensity.clear();
        let mut next_emissive: HashMap<u64, [f32; 3]> = HashMap::new();
        for ov in iter {
            match ov.kind {
                1 if ov.v0.is_finite() => {
                    self.light_intensity.insert(ov.component_id, ov.v0.max(0.0));
                }
                2 if ov.v0.is_finite() && ov.v1.is_finite() && ov.v2.is_finite() => {
                    next_emissive.insert(
                        ov.component_id,
                        [ov.v0.max(0.0), ov.v1.max(0.0), ov.v2.max(0.0)],
                    );
                }
                _ => {}
            }
        }
        if self.material_emissive != next_emissive {
            self.material_emissive = next_emissive;
            self.emissive_rev = self.emissive_rev.wrapping_add(1);
        }
    }

    pub fn clear(&mut self) {
        self.light_intensity.clear();
        if !self.material_emissive.is_empty() {
            self.material_emissive.clear();
            self.emissive_rev = self.emissive_rev.wrapping_add(1);
        }
    }
}
