//! Core Spatial Lens state structs, `InspectorAction` enum, math helpers, and hierarchy cache.
//!
//! Guarantees: pure UI state ownership without Zenoh/wgpu dependencies, plus deterministic
//! hierarchy cache invalidation and peer-partitioned `ComponentId` allocation.
//! Non-guarantees: click dispatch (see `click`), scalar drags (`scalar_scrub`), or text editing (`text_edit`).

use std::collections::HashSet;
use std::sync::Arc;

use alchemy_shared_sim::{CategoryPathChildren, ComponentKind, PropValue};
use glam::{Mat4, Vec3};

use super::super::super::binding::{
    decode_inspector_binding, InspectorSection, SLOT_ATTR_ROT, SLOT_ATTR_SCALE,
};
use super::super::super::frame_view::{
    flatten_scene_hierarchy, flatten_scene_hierarchy_from, FrameViewPair, HierarchyTreeRow,
    InspectorDraft, NODE_PROP_NAME,
};
use super::super::super::lod::update_panel_lod;
use super::super::bindings::attach_browser_breadcrumb_text;
use super::super::layout::content_pad;
use super::ref_bind::RefBindPending;
use crate::system_ui::paint::{AdaptedLayout, GpuPrimSpan};

/// Active Inspector POS scrub (drag → volatile `…/scrub` + release Commit · x00f2 / x00f4 / x012a).
#[derive(Clone, Debug)]
pub struct InspectorScrub {
    /// Primary axis binding that started the scrub (UV Δu).
    pub field_binding: u32,
    pub row: u32,
    pub entity_id: u32,
    pub start_uv: [f32; 2],
    /// Last panel-hit UV; reused while primary held and the ray misses the board.
    pub last_uv: [f32; 2],
    pub base_xyz: [f64; 3],
    pub draft_xyz: [f64; 3],
    /// Per-axis dirty vs base (2D scrub may mark primary + cyclic next).
    pub dirty: [bool; 3],
    /// Expected hashes at scrub begin (refreshed from Curr on release).
    pub expected_hash: [[u8; 32]; 3],
}

/// SoftLease chrome for the selected entity (x00f3). Filled by surface tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftLeaseChrome {
    pub holder_actor_id: u64,
    /// True when `holder_actor_id` matches local Room Token `sub` hash.
    pub is_mine: bool,
}

/// Pure UI → network edit intent emitted by [`SpatialLensState`] (S7).
///
/// The Lens never holds Zenoh or signing keys; the surface layer dispatches these actions
/// via [`crate::spatial_lens::inspector_edit`] (`publish_*`).
#[derive(Clone, Debug, PartialEq)]
pub enum InspectorAction {
    AttachComponent {
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
    },
    DetachComponent {
        component_id: u64,
    },
    SetComponentEnabled {
        component_id: u64,
        enabled: bool,
    },
    SetComponentField {
        entity_id: u32,
        component_id: u64,
        field_id: u32,
        value: PropValue,
    },
    SetNodeField {
        entity_id: u32,
        field_id: u32,
        value: PropValue,
    },
    /// Create a new Empty / Primitive (Sphere / Light) or procedural Box macro (S13 / s-736).
    /// When `reparent_child_after_create` is set (s-717 parent create), Commit hooks
    /// Reparent that child under the new entity (failure → orphan Despawn cleanup).
    /// `attach_procedural_box` (s-736): Create Empty `box` → host-ID chain for
    /// assets/view/mesh/material/render + Kind Attach + MeshRenderer explicit refs.
    CreateNode {
        parent_entity_id: u32,
        name: String,
        primitive_kind: u32,
        attach_light: bool,
        /// s-736: after Create Commit, run assets/view hierarchy macro (not same Proposal).
        attach_procedural_box: bool,
        reparent_child_after_create: Option<u32>,
    },
    /// Delete (Trash-move) a node (S13).
    DeleteNode {
        entity_id: u32,
    },
    /// Reparent a node onto a new parent (`0` = root; S13).
    ReparentNode {
        child_entity_id: u32,
        new_parent_entity_id: u32,
    },
    /// Export & save a subtree Prefab to Drive (S13).
    SaveSubtreePrefab {
        root_entity_id: u32,
    },
    /// Commit a node rotation quaternion with 32B CAS + Undo (S13).
    SetNodeRotation {
        entity_id: u32,
        before_quat: [f64; 4],
        after_quat: [f64; 4],
    },
    /// Commit a node scale axis with 32B CAS + Undo (S13).
    SetNodeScaleAxis {
        entity_id: u32,
        field_id: u32,
        before: f64,
        after: f64,
    },
    /// Duplicate multiple selected entities in deterministic order (S14).
    DuplicateMulti {
        entity_ids: Vec<u32>,
    },
    /// Delete (Trash-move) multiple selected entities atomically in one batch (S14).
    DeleteMulti {
        entity_ids: Vec<u32>,
    },
    /// Close and Despawn the bound shared `SceneInspector` Slot without Undo pollution (s-886).
    CloseSharedInspector {
        entity_id: u32,
    },
    /// Reset both `RootEntity` and `SelectedEntity` to `0` on a shared `SceneInspector` Slot (s-887).
    ClearSharedInspectorRefs {
        entity_id: u32,
        component_id: u64,
    },
}

#[inline]
pub(in super::super) fn component_kind_title(kind: ComponentKind) -> &'static str {
    alchemy_shared_sim::ComponentSpec::lookup(kind).title
}

#[inline]
pub(in super::super) fn quat_to_euler_deg(q: [f32; 4]) -> [f64; 3] {
    let gq = glam::Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    let norm = if gq.length_squared() > 1e-12 {
        gq.normalize()
    } else {
        glam::Quat::IDENTITY
    };
    let (y, x, z) = norm.to_euler(glam::EulerRot::YXZ);
    [
        (x as f64).to_degrees(),
        (y as f64).to_degrees(),
        (z as f64).to_degrees(),
    ]
}

#[inline]
pub(super) fn euler_deg_to_quat(deg: [f64; 3]) -> [f64; 4] {
    let q = glam::Quat::from_euler(
        glam::EulerRot::YXZ,
        (deg[1] as f32).to_radians(),
        (deg[0] as f32).to_radians(),
        (deg[2] as f32).to_radians(),
    )
    .normalize();
    [q.x as f64, q.y as f64, q.z as f64, q.w as f64]
}

/// In-flight horizontal scalar scrub for component Float fields (S7).
#[derive(Clone, Copy, Debug)]
pub struct InspectorScalarScrub {
    pub field_binding: u32,
    pub start_u: f32,
    pub base_value: f32,
}

/// True when `binding` is a ComponentField or Rotation/Scale Float slider binding (S7).
pub fn is_inspector_scalar_binding(binding: u32) -> bool {
    if let Some(dec) = decode_inspector_binding(binding) {
        return match dec.section {
            InspectorSection::ComponentField => true,
            InspectorSection::SlotAttr => matches!(dec.field_idx, SLOT_ATTR_ROT | SLOT_ATTR_SCALE),
            _ => false,
        };
    }
    false
}

/// Default Spatial Lens panel dimensions (virtual px and physical meters).
pub(crate) const DEFAULT_PANEL_WIDTH_PX: f32 = 760.0;
pub(crate) const DEFAULT_PANEL_HEIGHT_PX: f32 = 520.0;
pub(crate) const DEFAULT_PANEL_WIDTH_M: f32 = 1.52;
pub(crate) const DEFAULT_PANEL_HEIGHT_M: f32 = 1.04;

/// Tracks in-flight room-shared `SceneInspector` `EditSpawnPrefab` RTT state (s-886).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SharedSpawnPending {
    /// No local `SpawnSharedInspector` is currently in flight.
    #[default]
    None,
    /// Local client emitted `SpawnSharedInspector` at the recorded instant and is awaiting commit.
    AwaitingBind(std::time::Instant),
    /// Local client closed the panel while `SpawnSharedInspector` was still in flight;
    /// upon observing the arriving Slot, immediately Despawn it without re-showing.
    CancelOnBind(std::time::Instant),
}

/// Personal spatial lens runtime (pure Lens UI state only; no scene/material/light SSoT · S7).
#[derive(Debug)]
pub struct SpatialLensState {
    pub visible: bool,
    /// Bound room-shared `SceneInspector` Slot entity ID (`None` = offline local panel or awaiting Spawn · s-886).
    pub shared_slot_entity_id: Option<u32>,
    /// Optional subtree root entity for this panel's Hierarchy (`SceneInspector.RootEntity` · s-887).
    pub root_entity_id: Option<u32>,
    /// True when the room permission gate restricts this panel to view-only mode (s-887).
    pub read_only: bool,
    /// In-flight shared `SceneInspector` `EditSpawnPrefab` RTT state (s-886).
    pub(crate) shared_spawn_pending: SharedSpawnPending,
    /// Entity ID of a shared `SceneInspector` Slot currently pending Despawn after local close (s-886).
    pub(crate) closing_slot_entity_id: Option<u32>,
    /// Panel transform in rendering/picking space (synced from shared Slot world TRS when bound;
    /// local fallback pose when disconnected · s-886).
    pub world_matrix: Mat4,
    pub width_px: f32,
    pub height_px: f32,
    pub width_m: f32,
    pub height_m: f32,
    /// Whether the left-pane Root hierarchy is open (false = blank initial/cleared state · I-1).
    pub hierarchy_root_open: bool,
    pub hierarchy_scroll: usize,
    pub hierarchy_window: usize,
    /// Case-insensitive substring filter applied to Hierarchy rows (entity name or decimal ID · S28).
    /// Mutate via [`Self::set_hierarchy_filter`] / [`Self::clear_hierarchy_filter`] so cache invalidation stays consistent.
    pub(in super::super) hierarchy_filter: String,
    /// Right-pane vertical scroll offset in px (I-1).
    pub inspector_scroll: f32,
    /// Right-pane content height in px from the last build (scroll upper bound · I-1).
    pub inspector_content_h: f32,
    /// Selected entity ID (single SSoT for selection across hierarchy refreshes · S7).
    pub selected_entity_id: Option<u32>,
    /// Additional selected entity IDs for multi-selection batch operations (S14).
    pub multi_selected: Vec<u32>,
    /// When true, clicking Hierarchy rows toggles membership in `multi_selected` (S14).
    pub multi_select_mode: bool,
    /// Active 3D Gizmo manipulation mode (Translate / Rotate / Scale · S14).
    pub gizmo_mode: alchemy_client_core::gizmo::GizmoMode,
    /// Active 3D Gizmo coordinate frame (World / Local · S14).
    pub gizmo_space: alchemy_client_core::gizmo::GizmoSpace,
    /// Active 3D Gizmo & VR two-hand snap settings (S14).
    pub gizmo_snap: alchemy_client_core::gizmo::SnapConfig,
    /// Active unsubmitted UI edit draft (never mutates Published `SceneStore` · S3 / S7).
    pub draft: Option<InspectorDraft>,
    /// UI-only collapsed component IDs (S3 / S7).
    pub collapsed_components: HashSet<u64>,
    pub hovered_binding: u32,
    /// Last panel-space hover UV (px) for left/right pane wheel scroll routing (I-1).
    pub last_hover_uv: Option<[f32; 2]>,
    /// True while the Name input field has desktop keyboard focus (I-1).
    pub name_editing: bool,
    /// True while the Hierarchy search field has keyboard focus (S28 / P2-2).
    pub hierarchy_filter_editing: bool,
    /// True while the attach component browser is open (I-1 / s-716 / s-771).
    pub attach_menu_open: bool,
    /// Current `ComponentSpec::category_path` prefix in the Attach browser (`[]` = root · s-771).
    pub attach_browser_path: Vec<&'static str>,
    /// Cached `category_path_children(&attach_browser_path)` and formatted breadcrumb so
    /// steady-state frames allocate zero heap memory during `build_lens_view` (s-771).
    pub(in super::super) attach_browser_cache_valid: bool,
    pub(in super::super) attach_browser_cache_path: Vec<&'static str>,
    pub(in super::super) attach_browser_cache: CategoryPathChildren,
    pub(in super::super) attach_browser_breadcrumb: Arc<str>,
    /// When `Some(child_id)`, the next Hierarchy click reparents `child_id` onto the clicked target (S13).
    pub reparent_pending_child: Option<u32>,
    /// When `Some(pending)`, the next 3D laser click, Hierarchy click, or Component `[Pick]`
    /// binds the selected `EntityRef` / `ComponentRef` field (S15).
    pub ref_bind_pending: Option<RefBindPending>,
    /// In-flight POS scrub (None when idle).
    pub scrub: Option<InspectorScrub>,
    /// In-flight component scalar scrub (None when idle).
    pub scalar_scrub: Option<InspectorScalarScrub>,
    /// SoftLease hint for current selection (None = unlocked / unknown).
    pub soft_lease: Option<SoftLeaseChrome>,
    /// Distance LOD hysteresis (x0104). Dash / head-lock boards do not use this.
    pub lod_level: u32,
    /// Cached flattened Hierarchy rows (`(scene_ptr, max_lamport, len, root_entity_id)` invalidation · S7 / s-887).
    pub(in super::super) hierarchy_cache_key: (usize, u64, usize, Option<u32>),
    pub(in super::super) hierarchy_cache: Vec<HierarchyTreeRow>,
    /// Local peer actor id used to partition `ComponentId` space (S19).
    pub(in super::super) local_actor_id: u64,
    /// Monotonic local sequence for peer-partitioned `ComponentId` generation (S7 / S19).
    pub(in super::super) next_local_component_seq: u32,
    /// Reused AdaptedLayout / GPU spans across packs (foundation P4 · x0103).
    pub(in super::super) pack_view: AdaptedLayout,
    pub(in super::super) pack_spans: Vec<GpuPrimSpan>,
}

/// Left Hierarchy pane width in px (I-1).
const LEFT_PANE_W: f32 = 260.0;
pub(in super::super) const PANE_GAP: f32 = 8.0;
pub(super) const MAX_ENTITY_NAME_LEN: usize = 48;
pub(super) const MAX_HIERARCHY_FILTER_LEN: usize = 48;

/// Largest useful right-pane scroll for `content_h` px of rows in a `body_h` px viewport (I-1).
pub(in super::super) fn inspector_max_scroll(content_h: f32, body_h: f32) -> f32 {
    (content_h + 8.0 - body_h).max(0.0)
}

/// Left pane width for a panel `w` px wide (I-1). Shared by layout and wheel routing so the
/// hit-test split and the painted split can never disagree.
pub(in super::super) fn left_pane_width(w: f32) -> f32 {
    LEFT_PANE_W.min((w - 2.0 * content_pad() - PANE_GAP) * 0.45)
}

impl Default for SpatialLensState {
    fn default() -> Self {
        Self {
            visible: false,
            shared_slot_entity_id: None,
            root_entity_id: None,
            read_only: false,
            shared_spawn_pending: SharedSpawnPending::None,
            closing_slot_entity_id: None,
            world_matrix: Mat4::from_translation(Vec3::new(0.0, 1.4, -1.5)),
            width_px: DEFAULT_PANEL_WIDTH_PX,
            height_px: DEFAULT_PANEL_HEIGHT_PX,
            width_m: DEFAULT_PANEL_WIDTH_M,
            height_m: DEFAULT_PANEL_HEIGHT_M,
            hierarchy_root_open: false,
            hierarchy_scroll: 0,
            hierarchy_window: 14,
            hierarchy_filter: String::new(),
            inspector_scroll: 0.0,
            inspector_content_h: 0.0,
            selected_entity_id: None,
            multi_selected: Vec::new(),
            multi_select_mode: false,
            gizmo_mode: alchemy_client_core::gizmo::GizmoMode::Translate,
            gizmo_space: alchemy_client_core::gizmo::GizmoSpace::World,
            gizmo_snap: alchemy_client_core::gizmo::SnapConfig::default(),
            draft: None,
            collapsed_components: HashSet::new(),
            hovered_binding: 0,
            last_hover_uv: None,
            name_editing: false,
            hierarchy_filter_editing: false,
            attach_menu_open: false,
            attach_browser_path: Vec::new(),
            attach_browser_cache_valid: false,
            attach_browser_cache_path: Vec::new(),
            attach_browser_cache: CategoryPathChildren::default(),
            attach_browser_breadcrumb: attach_browser_breadcrumb_text(&[]),
            reparent_pending_child: None,
            ref_bind_pending: None,
            scrub: None,
            scalar_scrub: None,
            soft_lease: None,
            lod_level: 0,
            hierarchy_cache_key: (0, 0, 0, None),
            hierarchy_cache: Vec::new(),
            local_actor_id: 0,
            next_local_component_seq: 1,
            pack_view: AdaptedLayout::default(),
            pack_spans: Vec::new(),
        }
    }
}

impl SpatialLensState {
    /// Restore default panel physical/virtual dimensions after closing a scaled shared Slot (s-886).
    #[inline]
    pub fn reset_panel_dimensions(&mut self) {
        self.width_px = DEFAULT_PANEL_WIDTH_PX;
        self.height_px = DEFAULT_PANEL_HEIGHT_PX;
        self.width_m = DEFAULT_PANEL_WIDTH_M;
        self.height_m = DEFAULT_PANEL_HEIGHT_M;
    }

    /// Refresh [`Self::lod_level`] from eye distance / facing (hysteresis · x0104).
    #[inline]
    pub fn refresh_lod(&mut self, eye: Vec3) {
        self.lod_level = update_panel_lod(self.world_matrix, eye, self.lod_level);
    }

    /// Update the Hierarchy search filter (invalidates the flattened cache and resets scroll · S28).
    pub fn set_hierarchy_filter(&mut self, query: &str) {
        let trimmed = query.trim();
        if self.hierarchy_filter != trimmed {
            self.hierarchy_filter.clear();
            self.hierarchy_filter.push_str(trimmed);
            self.invalidate_hierarchy_cache();
        }
    }

    /// Clear the Hierarchy search filter (S28).
    #[inline]
    pub fn clear_hierarchy_filter(&mut self) {
        self.set_hierarchy_filter("");
    }

    /// Borrow the current Hierarchy search filter text (may include untrimmed draft while editing).
    #[inline]
    pub fn hierarchy_filter(&self) -> &str {
        &self.hierarchy_filter
    }

    /// Update this panel's subtree root entity (`SceneInspector.RootEntity` · s-887).
    pub fn set_root_entity_id(&mut self, root_entity_id: Option<u32>) {
        if self.root_entity_id != root_entity_id {
            self.root_entity_id = root_entity_id;
            self.invalidate_hierarchy_cache();
        }
    }

    #[inline]
    pub(super) fn invalidate_hierarchy_cache(&mut self) {
        self.hierarchy_cache_key = (0, 0, 0, None);
        self.hierarchy_scroll = 0;
    }

    /// Refresh flattened Hierarchy cache only when `frame.scene` generation or `root_entity_id` changed (S7 / s-887).
    pub fn ensure_hierarchy_cache(&mut self, frame: &FrameViewPair) -> &[HierarchyTreeRow] {
        let live_root = self
            .root_entity_id
            .filter(|&eid| eid != 0 && frame.scene.is_live(eid));
        let key = (
            Arc::as_ptr(&frame.scene) as usize,
            frame.scene.max_lamport(),
            frame.scene.len(),
            live_root,
        );
        if self.hierarchy_cache_key != key {
            let mut rows = match live_root {
                Some(root_eid) => flatten_scene_hierarchy_from(&frame.scene, root_eid),
                None => flatten_scene_hierarchy(&frame.scene),
            };
            let filter = self.hierarchy_filter.trim();
            if !filter.is_empty() {
                let needle = filter.to_lowercase();
                let needle_is_digits = needle.bytes().all(|b| b.is_ascii_digit());
                let mut id_buf = String::with_capacity(16);
                rows.retain(|row| {
                    let name_matches = match frame.scene.property(row.entity_id, NODE_PROP_NAME) {
                        Some(PropValue::Bytes(b)) => {
                            std::str::from_utf8(b).is_ok_and(|s| s.to_lowercase().contains(&needle))
                        }
                        _ => false,
                    };
                    if name_matches {
                        return true;
                    }
                    if !needle_is_digits {
                        return false;
                    }
                    id_buf.clear();
                    let _ =
                        std::fmt::Write::write_fmt(&mut id_buf, format_args!("{}", row.entity_id));
                    id_buf.contains(&needle)
                });
            }
            self.hierarchy_cache = rows;
            self.hierarchy_cache_key = key;
            self.prune_dead_multi_selected(&frame.scene);
        }
        &self.hierarchy_cache
    }

    /// Set the local peer actor id used for non-colliding `ComponentId` allocation (S19).
    #[inline]
    pub fn set_local_actor_id(&mut self, actor_id: u64) {
        self.local_actor_id = actor_id;
    }

    /// Allocate a non-zero, peer-partitioned component id for a new AttachComponent proposal (S19).
    pub(super) fn alloc_component_id(&mut self, frame: &FrameViewPair) -> u64 {
        let mut seq = self.next_local_component_seq.max(1);
        let mut id = alchemy_shared_sim::ids::make_peer_component_id(self.local_actor_id, seq);
        let max_probes = frame.scene.component_count().saturating_add(1);
        for _ in 0..max_probes {
            if frame.scene.component(id).is_none() {
                break;
            }
            seq = seq.wrapping_add(1).max(1);
            id = alchemy_shared_sim::ids::make_peer_component_id(self.local_actor_id, seq);
        }
        self.next_local_component_seq = seq.wrapping_add(1).max(1);
        id
    }
}
