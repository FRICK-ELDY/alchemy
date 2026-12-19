//! Spatial Lens UI state (`SpatialLensState`), scrub/lease chrome, and `InspectorAction` dispatch.
//!
//! Guarantees: deterministic state transitions for Hierarchy selection, Inspector scrub/edit,
//! Attach browser, Gizmo tool mode, and multi-selection.
//! Non-guarantees: GPU primitive emission (see `layout` / `inspector_fields`) or network I/O.

use std::collections::HashSet;
use std::sync::Arc;

use alchemy_shared_sim::{
    category_path_children, lookup_field_spec, CategoryPathChildren, ComponentKind, ComponentRole,
    ComponentSpec, FieldValueKind, PropValue,
};
use glam::{Mat4, Vec3};

use super::super::binding::{
    decode_attach_category_slot, decode_attach_kind_disc, decode_inspector_binding,
    InspectorSection, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY, COMP_HEADER_COLLAPSE,
    COMP_HEADER_ENABLED, COMP_HEADER_PICK_REF, COMP_HEADER_REMOVE, SLOT_ATTR_ROT, SLOT_ATTR_SCALE,
};
use super::super::frame_view::{
    flatten_scene_hierarchy, resolve_component_field, resolve_node_active, resolve_node_name,
    FrameViewPair, HierarchyTreeRow, InspectorDraft, NODE_PROP_ACTIVE, NODE_PROP_NAME,
};
use super::super::lod::update_panel_lod;
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{AdaptedLayout, GpuPrimSpan};
use alchemy_client_core::pending_edits::PendingEditOverlay;

use super::bindings::*;
use super::layout::{content_pad, row_id_for_entity};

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
}

#[inline]
pub(super) fn component_kind_title(kind: ComponentKind) -> &'static str {
    alchemy_shared_sim::ComponentSpec::lookup(kind).title
}

/// Target kind for a pending reference bind in Spatial Lens (S15 / s-770).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefBindTarget {
    /// Binding an `EntityRef` field.
    Entity,
    /// Binding a `ComponentRef` field; `accepts = Some(role)` filters candidates to `role`.
    Component { accepts: Option<ComponentRole> },
}

/// Active laser / Hierarchy / Component-row reference bind request (S15 / s-770).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefBindPending {
    pub owner_entity_id: u32,
    pub component_id: u64,
    pub field_id: u32,
    pub target: RefBindTarget,
}

impl RefBindPending {
    /// True when binding a `ComponentRef` field (as opposed to `EntityRef`).
    #[inline]
    pub const fn is_component_ref(self) -> bool {
        matches!(self.target, RefBindTarget::Component { .. })
    }

    /// Resolve the single-source-of-truth accepted [`ComponentRole`] filter from
    /// [`lookup_field_spec`], failing closed if `self.target` disagrees with the field spec.
    #[inline]
    pub fn validated_component_accepts(self) -> Option<Option<ComponentRole>> {
        let RefBindTarget::Component { accepts } = self.target else {
            return None;
        };
        let spec_accepts =
            lookup_field_spec(self.field_id).and_then(|s| s.kind.component_ref_accepts())?;
        (accepts == spec_accepts).then_some(spec_accepts)
    }

    /// True iff a live entity's component record `(kind, attached, enabled)` is eligible for
    /// `[Pick]` or 3D-pick binding under this pending request (S15 / s-770).
    ///
    /// - Role-constrained `ComponentRef { accepts: Some(role) }` (e.g. `MeshRenderer.Mesh` /
    ///   `Material`): requires `attached && enabled && kind.role() == role` to stay aligned with
    ///   [`alchemy_shared_sim::resolve_component_ref_by_role`].
    /// - Unconstrained `ComponentRef { accepts: None }` (e.g. `Logic.SOURCE/TARGET_COMPONENT`):
    ///   requires `attached`, intentionally allowing `enabled == false` targets so S15 gimmicks
    ///   can bind an initially-OFF `Light` and toggle it on via pulse.
    #[inline]
    pub fn accepts_component_candidate(
        self,
        kind: ComponentKind,
        attached: bool,
        enabled: bool,
    ) -> bool {
        if !attached {
            return false;
        }
        let Some(accepts) = self.validated_component_accepts() else {
            return false;
        };
        match accepts {
            Some(role) => enabled && kind.role() == role,
            None => true,
        }
    }
}

/// Choose the most appropriate live component on `target_entity_id` when binding a
/// `ComponentRef` field via a 3D laser pick or Hierarchy row click (S15 / s-770).
///
/// - Role-constrained `ComponentRef { accepts: Some(role) }`: fail-closed on both role and
///   `enabled` (mirrors [`alchemy_shared_sim::resolve_component_ref_by_role`]).
/// - Unconstrained `ComponentRef { accepts: None }` (Logic): preserves S15 preference order,
///   preferring enabled components first and allowing initially-disabled targets (e.g. an OFF
///   `Light` driven by a `Logic` toggle).
pub(super) fn resolve_preferred_component_ref_for_field(
    scene: &alchemy_shared_sim::SceneStore,
    target_entity_id: u32,
    field_id: u32,
) -> Option<u64> {
    if !scene.is_live(target_entity_id) {
        return None;
    }
    let accepts = lookup_field_spec(field_id).and_then(|s| s.kind.component_ref_accepts())?;
    if let Some(required_role) = accepts {
        // Role-constrained field (e.g. MeshRenderer.Mesh / Material): delegate to shared-sim SSoT
        // for deterministic minimum ComponentId selection among live enabled matching-role comps.
        return alchemy_shared_sim::entity_first_enabled_component_by_role(
            scene,
            target_entity_id,
            Some(required_role),
        );
    }
    // Unconstrained ComponentRef (e.g. Logic SOURCE/TARGET_COMPONENT): enabled-first S15 order,
    // allowing disabled targets (e.g. initially-OFF Light toggled by Logic).
    let preferred: &[ComponentKind] = match field_id {
        alchemy_protocol::edit_field_id::LOGIC_SOURCE_COMPONENT => &[ComponentKind::Logic],
        alchemy_protocol::edit_field_id::LOGIC_TARGET_COMPONENT => &[
            ComponentKind::Light,
            ComponentKind::Material,
            ComponentKind::Logic,
        ],
        _ => &[],
    };
    for &wanted in preferred {
        if let Some(comp) = scene
            .entity_components(target_entity_id)
            .find(|c| c.attached && c.enabled && c.kind == wanted)
        {
            return Some(comp.id);
        }
    }
    for &wanted in preferred {
        if let Some(comp) = scene
            .entity_components(target_entity_id)
            .find(|c| c.attached && c.kind == wanted)
        {
            return Some(comp.id);
        }
    }
    scene
        .entity_components(target_entity_id)
        .find(|c| c.attached && c.enabled)
        .or_else(|| {
            scene
                .entity_components(target_entity_id)
                .find(|c| c.attached)
        })
        .map(|c| c.id)
}

#[inline]
pub(super) fn quat_to_euler_deg(q: [f32; 4]) -> [f64; 3] {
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

/// Personal spatial lens runtime (pure Lens UI state only; no scene/material/light SSoT · S7).
#[derive(Debug)]
pub struct SpatialLensState {
    pub visible: bool,
    /// Panel world matrix. MVP: fixed after open; snapped in front of eye on toggle-on.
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
    pub(super) hierarchy_filter: String,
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
    pub(super) attach_browser_cache_valid: bool,
    pub(super) attach_browser_cache_path: Vec<&'static str>,
    pub(super) attach_browser_cache: CategoryPathChildren,
    pub(super) attach_browser_breadcrumb: Arc<str>,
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
    /// Cached flattened Hierarchy rows (`(scene_ptr, max_lamport, len)` invalidation · S7).
    pub(super) hierarchy_cache_key: (usize, u64, usize),
    pub(super) hierarchy_cache: Vec<HierarchyTreeRow>,
    /// Local peer actor id used to partition `ComponentId` space (S19).
    pub(super) local_actor_id: u64,
    /// Monotonic local sequence for peer-partitioned `ComponentId` generation (S7 / S19).
    pub(super) next_local_component_seq: u32,
    /// Reused AdaptedLayout / GPU spans across packs (foundation P4 · x0103).
    pub(super) pack_view: AdaptedLayout,
    pub(super) pack_spans: Vec<GpuPrimSpan>,
}

/// Left Hierarchy pane width in px (I-1).
pub const LEFT_PANE_W: f32 = 260.0;
pub(super) const PANE_GAP: f32 = 8.0;
pub(super) const MAX_ENTITY_NAME_LEN: usize = 48;
pub(super) const MAX_HIERARCHY_FILTER_LEN: usize = 48;

/// Largest useful right-pane scroll for `content_h` px of rows in a `body_h` px viewport (I-1).
pub(super) fn inspector_max_scroll(content_h: f32, body_h: f32) -> f32 {
    (content_h + 8.0 - body_h).max(0.0)
}

/// Left pane width for a panel `w` px wide (I-1). Shared by layout and wheel routing so the
/// hit-test split and the painted split can never disagree.
pub(super) fn left_pane_width(w: f32) -> f32 {
    LEFT_PANE_W.min((w - 2.0 * content_pad() - PANE_GAP) * 0.45)
}

impl Default for SpatialLensState {
    fn default() -> Self {
        Self {
            visible: false,
            world_matrix: Mat4::from_translation(Vec3::new(0.0, 1.4, -1.5)),
            width_px: 760.0,
            height_px: 520.0,
            width_m: 1.52,
            height_m: 1.04,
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
            hierarchy_cache_key: (0, 0, 0),
            hierarchy_cache: Vec::new(),
            local_actor_id: 0,
            next_local_component_seq: 1,
            pack_view: AdaptedLayout::default(),
            pack_spans: Vec::new(),
        }
    }
}

impl SpatialLensState {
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

    #[inline]
    fn invalidate_hierarchy_cache(&mut self) {
        self.hierarchy_cache_key = (0, 0, 0);
        self.hierarchy_scroll = 0;
    }

    /// Refresh flattened Hierarchy cache only when `frame.scene` generation changed (S7).
    pub fn ensure_hierarchy_cache(&mut self, frame: &FrameViewPair) -> &[HierarchyTreeRow] {
        let key = (
            Arc::as_ptr(&frame.scene) as usize,
            frame.scene.max_lamport(),
            frame.scene.len(),
        );
        if self.hierarchy_cache_key != key {
            let mut rows = flatten_scene_hierarchy(&frame.scene);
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

    /// Remove non-live entity IDs from `multi_selected` (and promote if primary died · S14).
    pub fn prune_dead_multi_selected(&mut self, scene: &alchemy_shared_sim::SceneStore) {
        self.multi_selected.retain(|&id| scene.is_live(id));
        if let Some(primary) = self.selected_entity_id {
            if !scene.is_live(primary) {
                self.close_attach_browser();
                self.selected_entity_id = if self.multi_selected.is_empty() {
                    None
                } else {
                    Some(self.multi_selected.remove(0))
                };
            }
        }
    }

    /// Set the local peer actor id used for non-colliding `ComponentId` allocation (S19).
    #[inline]
    pub fn set_local_actor_id(&mut self, actor_id: u64) {
        self.local_actor_id = actor_id;
    }

    /// Allocate a non-zero, peer-partitioned component id for a new AttachComponent proposal (S19).
    fn alloc_component_id(&mut self, frame: &FrameViewPair) -> u64 {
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

    /// True when the Name field is actively capturing desktop keyboard input.
    #[inline]
    pub fn is_editing_name(&self) -> bool {
        self.visible && self.name_editing && self.selected_entity_id.is_some()
    }

    /// True when the Hierarchy search field is capturing keyboard input (S28 / P2-2).
    #[inline]
    pub fn is_editing_hierarchy_filter(&self) -> bool {
        self.visible && self.hierarchy_filter_editing
    }

    /// True when either Name or Hierarchy filter is capturing keyboard input.
    #[inline]
    pub fn is_editing_text(&self) -> bool {
        self.is_editing_name() || self.is_editing_hierarchy_filter()
    }

    /// Finish inline text editing (Node Name or Component `Utf8Text`) and emit the corresponding
    /// `SetNodeField` / `SetComponentField` action if valid (S13 / World UI).
    #[inline]
    pub fn finish_name_edit(&mut self) -> Option<InspectorAction> {
        self.name_editing = false;
        if let Some(InspectorDraft::Text {
            entity_id,
            component_id,
            field_id,
            text,
        }) = self.draft.take()
        {
            if entity_id == 0 {
                return None;
            }
            match component_id {
                None => {
                    if field_id == NODE_PROP_NAME && alchemy_protocol::is_valid_node_name(&text) {
                        return Some(InspectorAction::SetNodeField {
                            entity_id,
                            field_id: NODE_PROP_NAME,
                            value: PropValue::Bytes(text.into_bytes()),
                        });
                    }
                }
                Some(cid) => {
                    if cid != 0 {
                        let is_asset_uri = alchemy_shared_sim::lookup_field_spec(field_id)
                            .is_some_and(|s| matches!(s.kind, FieldValueKind::AssetUri));
                        if is_asset_uri {
                            if let Some(canonical) = alchemy_protocol::normalize_asset_uri(&text) {
                                return Some(InspectorAction::SetComponentField {
                                    entity_id,
                                    component_id: cid,
                                    field_id,
                                    value: PropValue::Bytes(canonical.into_bytes()),
                                });
                            }
                        } else if alchemy_protocol::is_valid_ui_text(&text) {
                            return Some(InspectorAction::SetComponentField {
                                entity_id,
                                component_id: cid,
                                field_id,
                                value: PropValue::Bytes(text.into_bytes()),
                            });
                        }
                    }
                }
            }
        }
        None
    }

    /// Cancel inline Name editing without emitting a network edit (Esc).
    #[inline]
    pub fn cancel_name_edit(&mut self) {
        self.name_editing = false;
        if matches!(self.draft, Some(InspectorDraft::Text { .. })) {
            self.draft = None;
        }
    }

    /// Close attach component browser and reset hierarchical `category_path` drill-down (s-716 / s-771).
    #[inline]
    pub fn close_attach_browser(&mut self) {
        self.attach_menu_open = false;
        self.attach_browser_path.clear();
    }

    /// Return cached `(CategoryPathChildren, breadcrumb)` for [`Self::attach_browser_path`],
    /// recomputing only when the path changed (zero per-frame heap allocations · s-771).
    pub(super) fn ensure_attach_browser_cache(&mut self) -> (&CategoryPathChildren, &Arc<str>) {
        if !self.attach_browser_cache_valid
            || self.attach_browser_cache_path != self.attach_browser_path
        {
            self.attach_browser_cache_path.clear();
            self.attach_browser_cache_path
                .extend_from_slice(&self.attach_browser_path);
            self.attach_browser_cache = category_path_children(&self.attach_browser_path);
            self.attach_browser_breadcrumb =
                attach_browser_breadcrumb_text(&self.attach_browser_path);
            self.attach_browser_cache_valid = true;
        }
        (&self.attach_browser_cache, &self.attach_browser_breadcrumb)
    }

    /// Begin Hierarchy search field focus (opens Root so filtered rows are visible · S28 / P2-2).
    pub fn begin_hierarchy_filter_edit(&mut self) {
        let _ = self.finish_name_edit();
        self.hierarchy_filter_editing = true;
        self.hierarchy_root_open = true;
        self.close_attach_browser();
    }

    /// Keep the current filter and release keyboard focus (Enter / focus loss · S28 / P2-2).
    #[inline]
    pub fn finish_hierarchy_filter_edit(&mut self) {
        if !self.hierarchy_filter_editing {
            return;
        }
        self.hierarchy_filter_editing = false;
        self.set_hierarchy_filter(&self.hierarchy_filter.clone());
    }

    /// Clear the filter and release keyboard focus (Esc · S28 / P2-2).
    #[inline]
    pub fn cancel_hierarchy_filter_edit(&mut self) {
        self.hierarchy_filter_editing = false;
        self.clear_hierarchy_filter();
    }

    /// Append printable text to the Hierarchy search filter (S28 / P2-2).
    pub fn on_hierarchy_filter_text_input(&mut self, text: &str) {
        if !self.is_editing_hierarchy_filter() {
            return;
        }
        let mut changed = false;
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if self.hierarchy_filter.len() + ch.len_utf8() > MAX_HIERARCHY_FILTER_LEN {
                continue;
            }
            self.hierarchy_filter.push(ch);
            changed = true;
        }
        if changed {
            self.invalidate_hierarchy_cache();
        }
    }

    /// Delete one character from the Hierarchy search filter (S28 / P2-2).
    pub fn on_hierarchy_filter_backspace(&mut self) {
        if !self.is_editing_hierarchy_filter() {
            return;
        }
        if self.hierarchy_filter.pop().is_some() {
            self.invalidate_hierarchy_cache();
        }
    }

    /// Append printable UTF-8 text to the active inline text draft (Node Name or Component `Utf8Text`).
    pub fn on_name_text_input(&mut self, text: &str) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self.selected_entity_id else {
            self.name_editing = false;
            return;
        };
        let (buf, max_bytes) = match &mut self.draft {
            Some(InspectorDraft::Text {
                entity_id,
                component_id,
                field_id,
                text: cur,
            }) if *entity_id == eid => {
                let cap = if component_id.is_some() {
                    if alchemy_shared_sim::lookup_field_spec(*field_id)
                        .is_some_and(|s| matches!(s.kind, FieldValueKind::AssetUri))
                    {
                        alchemy_protocol::MAX_ASSET_URI_BYTES
                    } else {
                        alchemy_protocol::MAX_UI_TEXT_BYTES
                    }
                } else {
                    MAX_ENTITY_NAME_LEN
                };
                (cur, cap)
            }
            _ => {
                self.draft = Some(InspectorDraft::Text {
                    entity_id: eid,
                    component_id: None,
                    field_id: NODE_PROP_NAME,
                    text: String::new(),
                });
                match &mut self.draft {
                    Some(InspectorDraft::Text { text: cur, .. }) => (cur, MAX_ENTITY_NAME_LEN),
                    _ => unreachable!(),
                }
            }
        };
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if buf.len() + ch.len_utf8() > max_bytes {
                break;
            }
            buf.push(ch);
        }
    }

    /// Delete one character from the active inline text draft (Node Name or Component `Utf8Text`).
    pub fn on_name_backspace(&mut self) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self.selected_entity_id else {
            self.name_editing = false;
            return;
        };
        if let Some(InspectorDraft::Text {
            entity_id, text, ..
        }) = &mut self.draft
        {
            if *entity_id == eid {
                text.pop();
            }
        }
    }

    /// Route mouse wheel scroll to either left (Hierarchy) or right (Inspector) pane (I-1).
    pub fn scroll_at_hover(&mut self, steps: isize) {
        if steps == 0 {
            return;
        }
        let right_pane_x = content_pad() + left_pane_width(self.width_px) + PANE_GAP;
        let in_right = self.last_hover_uv.is_some_and(|uv| uv[0] >= right_pane_x);
        if in_right {
            // Upper bound is applied in `build_lens_view` once the real content height is known.
            self.inspector_scroll = (self.inspector_scroll + (steps as f32) * 28.0).max(0.0);
        } else {
            let next = self.hierarchy_scroll as isize + steps;
            self.hierarchy_scroll = next.max(0) as usize;
        }
    }

    /// Read current scalar value for a ComponentField Float or SlotAttr Rot/Scale binding (S7 / S13).
    pub fn scalar_value_for_binding(
        &self,
        binding: u32,
        frame: &FrameViewPair,
        pending: &PendingEditOverlay,
        epoch: &EpochViewState,
    ) -> Option<f32> {
        let eid = self.selected_entity_id?;
        let dec = decode_inspector_binding(binding)?;
        if dec.section == InspectorSection::SlotAttr {
            let row_id = row_id_for_entity(epoch, eid)?;
            let curr = epoch.snapshots.load_curr();
            let xf = curr.world_transforms.get(row_id as usize)?;
            return match dec.field_idx {
                SLOT_ATTR_ROT => {
                    let deg = quat_to_euler_deg(xf.rotation);
                    deg.get(dec.sub_slot as usize).map(|&v| v as f32)
                }
                SLOT_ATTR_SCALE => xf.scale.get(dec.sub_slot as usize).copied(),
                _ => None,
            };
        }
        if dec.section != InspectorSection::ComponentField {
            return None;
        }
        let comp = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)?;
        let spec = ComponentSpec::lookup(comp.kind)
            .fields
            .get(dec.field_idx as usize)?;
        if !matches!(
            spec.kind,
            FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive
        ) {
            return None;
        }
        match resolve_component_field(
            &frame.scene,
            pending,
            self.draft.as_ref(),
            eid,
            comp.id,
            spec,
        ) {
            PropValue::F32(v) => Some(v),
            _ => None,
        }
    }

    /// Apply horizontal drag delta (px) to a ComponentField Float or SlotAttr Rot/Scale draft (S7 / S13).
    pub fn apply_scalar_drag_for_binding(
        &mut self,
        binding: u32,
        frame: &FrameViewPair,
        base_value: f32,
        start_u: f32,
        du_px: f32,
    ) -> bool {
        if !base_value.is_finite() || !du_px.is_finite() {
            return false;
        }
        let Some(eid) = self.selected_entity_id else {
            return false;
        };
        let Some(dec) = decode_inspector_binding(binding) else {
            return false;
        };
        if dec.section == InspectorSection::SlotAttr {
            let (field_id, step, min_v, max_v) = match (dec.field_idx, dec.sub_slot) {
                (SLOT_ATTR_ROT, 0..=2) => (
                    alchemy_protocol::edit_field_id::ROT_QUAT,
                    0.5_f32,
                    -360.0_f32,
                    360.0_f32,
                ),
                (SLOT_ATTR_SCALE, 0) => (
                    alchemy_protocol::edit_field_id::SCALE_X,
                    0.01_f32,
                    0.01_f32,
                    100.0_f32,
                ),
                (SLOT_ATTR_SCALE, 1) => (
                    alchemy_protocol::edit_field_id::SCALE_Y,
                    0.01_f32,
                    0.01_f32,
                    100.0_f32,
                ),
                (SLOT_ATTR_SCALE, 2) => (
                    alchemy_protocol::edit_field_id::SCALE_Z,
                    0.01_f32,
                    0.01_f32,
                    100.0_f32,
                ),
                _ => return false,
            };
            let clamped = (base_value + du_px * step).clamp(min_v, max_v);
            self.draft = Some(InspectorDraft::Scalar {
                entity_id: eid,
                component_id: None,
                field_id,
                sub_slot: dec.sub_slot,
                binding,
                start_u,
                base_value,
                current_value: clamped,
            });
            return true;
        }
        if dec.section != InspectorSection::ComponentField {
            return false;
        }
        let Some(comp) = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)
        else {
            return false;
        };
        let Some(spec) = ComponentSpec::lookup(comp.kind)
            .fields
            .get(dec.field_idx as usize)
        else {
            return false;
        };
        let (step, min_v, max_v) = match spec.kind {
            FieldValueKind::F32Range { min, max } => (0.005_f32, min, max),
            FieldValueKind::F32Positive => (0.1_f32, 0.5_f32, 100.0_f32),
            _ => return false,
        };
        let clamped = (base_value + du_px * step).clamp(min_v, max_v);
        self.draft = Some(InspectorDraft::Scalar {
            entity_id: eid,
            component_id: Some(comp.id),
            field_id: spec.field_id,
            sub_slot: dec.sub_slot,
            binding,
            start_u,
            base_value,
            current_value: clamped,
        });
        true
    }

    /// Commit an active component or Transform Rot/Scale scalar draft on mouse release (S7 / S13).
    pub fn finish_scalar_drag(&mut self, epoch: &EpochViewState) -> Option<InspectorAction> {
        self.scalar_scrub = None;
        let draft = self.draft.take()?;
        match draft {
            InspectorDraft::Scalar {
                entity_id,
                component_id: Some(component_id),
                field_id,
                base_value,
                current_value,
                ..
            } if (current_value - base_value).abs() > 1e-6 => {
                Some(InspectorAction::SetComponentField {
                    entity_id,
                    component_id,
                    field_id,
                    value: PropValue::F32(current_value),
                })
            }
            InspectorDraft::Scalar {
                entity_id,
                component_id: None,
                field_id,
                sub_slot,
                base_value,
                current_value,
                ..
            } if (current_value - base_value).abs() > 1e-6 => {
                if field_id == alchemy_protocol::edit_field_id::ROT_QUAT {
                    let row_id = row_id_for_entity(epoch, entity_id)?;
                    let curr = epoch.snapshots.load_curr();
                    let xf = curr.world_transforms.get(row_id as usize)?;
                    let before_quat = [
                        xf.rotation[0] as f64,
                        xf.rotation[1] as f64,
                        xf.rotation[2] as f64,
                        xf.rotation[3] as f64,
                    ];
                    let mut deg = quat_to_euler_deg(xf.rotation);
                    if let Some(slot) = deg.get_mut(sub_slot as usize) {
                        *slot = current_value as f64;
                    }
                    let after_quat = euler_deg_to_quat(deg);
                    Some(InspectorAction::SetNodeRotation {
                        entity_id,
                        before_quat,
                        after_quat,
                    })
                } else if alchemy_protocol::is_scale_field_id(field_id) {
                    Some(InspectorAction::SetNodeScaleAxis {
                        entity_id,
                        field_id,
                        before: base_value as f64,
                        after: current_value as f64,
                    })
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Select an entity by `EntityId` and reset right-pane transient state (S7).
    ///
    /// Preserves an active `ComponentRef` [`Self::ref_bind_pending`] request so the user can
    /// click another entity in Hierarchy and then click `[Pick]` on any of its component headers (S15).
    pub fn select_entity(&mut self, entity_id: u32, epoch: &EpochViewState) {
        let keep_ref_bind = self.ref_bind_pending.filter(|p| p.is_component_ref());
        self.selected_entity_id = Some(entity_id);
        self.multi_selected.clear();
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
        self.ref_bind_pending = keep_ref_bind;
        epoch.set_xray_row(row_id_for_entity(epoch, entity_id));
    }

    /// True if `entity_id` is either the primary selection or part of `multi_selected` (S14).
    #[inline]
    pub fn is_entity_selected(&self, entity_id: u32) -> bool {
        self.selected_entity_id == Some(entity_id) || self.multi_selected.contains(&entity_id)
    }

    /// Return all unique selected entity IDs (primary first, capped to `MAX_EDIT_BATCH_OPS` · S14).
    pub fn all_selected_entity_ids(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(1 + self.multi_selected.len());
        if let Some(primary) = self.selected_entity_id {
            out.push(primary);
        }
        for &id in &self.multi_selected {
            if out.len() >= alchemy_protocol::MAX_EDIT_BATCH_OPS {
                break;
            }
            if id != 0 && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// Toggle `entity_id` in the multi-selection set (Shift+Click on Desktop or Multi mode · S14).
    pub fn toggle_multi_select(&mut self, entity_id: u32, epoch: &EpochViewState) {
        if entity_id == 0 {
            return;
        }
        if self.selected_entity_id == Some(entity_id) {
            // Promote next multi_selected member to primary, or clear if none remain.
            if let Some(next_primary) = self.multi_selected.first().copied() {
                self.close_attach_browser();
                self.multi_selected.remove(0);
                self.selected_entity_id = Some(next_primary);
                epoch.set_xray_row(row_id_for_entity(epoch, next_primary));
            } else {
                self.clear_selection(epoch);
            }
            return;
        }
        if let Some(pos) = self.multi_selected.iter().position(|&id| id == entity_id) {
            self.multi_selected.remove(pos);
            return;
        }
        if self.selected_entity_id.is_none() {
            self.select_entity(entity_id, epoch);
            return;
        }
        if 1 + self.multi_selected.len() < alchemy_protocol::MAX_EDIT_BATCH_OPS {
            self.multi_selected.push(entity_id);
        }
    }

    /// Drop transient Name / Hierarchy-filter typing, Attach popup, reparent pick mode, active draft, and scalar scrub.
    pub fn reset_transient_ui(&mut self) {
        self.name_editing = false;
        self.finish_hierarchy_filter_edit();
        self.close_attach_browser();
        self.reparent_pending_child = None;
        self.ref_bind_pending = None;
        self.scalar_scrub = None;
        self.draft = None;
    }

    /// True while waiting for a 3D laser pick, Hierarchy click, or Component `[Pick]` to bind a reference (S15).
    #[inline]
    pub fn is_ref_bind_pending(&self) -> bool {
        self.ref_bind_pending.is_some()
    }

    /// Cancel an active reference bind request; returns true if one was active (S15).
    #[inline]
    pub fn cancel_ref_bind(&mut self) -> bool {
        self.ref_bind_pending.take().is_some()
    }

    /// Complete a pending `EntityRef` / `ComponentRef` bind against `target_entity_id` (3D laser or Hierarchy · S15).
    ///
    /// If binding a `ComponentRef` and `target_entity_id` has no live component attached,
    /// keeps the bind mode pending and returns `None` so the user can point at another target.
    pub fn try_complete_world_ref_bind(
        &mut self,
        target_entity_id: u32,
        frame: &FrameViewPair,
    ) -> Option<InspectorAction> {
        let pending = self.ref_bind_pending?;
        if target_entity_id == 0 || !frame.scene.is_live(target_entity_id) {
            return None;
        }
        if pending.is_component_ref() {
            pending.validated_component_accepts()?;
            let cid = resolve_preferred_component_ref_for_field(
                &frame.scene,
                target_entity_id,
                pending.field_id,
            )?;
            let target_comp = frame.scene.component(cid)?;
            if !pending.accepts_component_candidate(
                target_comp.kind,
                target_comp.attached,
                target_comp.enabled,
            ) {
                return None;
            }
            self.ref_bind_pending = None;
            Some(InspectorAction::SetComponentField {
                entity_id: pending.owner_entity_id,
                component_id: pending.component_id,
                field_id: pending.field_id,
                value: PropValue::ComponentRef(cid),
            })
        } else {
            self.ref_bind_pending = None;
            Some(InspectorAction::SetComponentField {
                entity_id: pending.owner_entity_id,
                component_id: pending.component_id,
                field_id: pending.field_id,
                value: PropValue::EntityRef(target_entity_id),
            })
        }
    }

    /// Clear the right-pane target: drop selection, X-Ray, scrubs, and transient edit/menu state.
    /// Clear both primary and multi-selection state (S14).
    pub fn clear_selection(&mut self, epoch: &EpochViewState) {
        self.selected_entity_id = None;
        self.multi_selected.clear();
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
        epoch.set_xray_row(None);
    }

    /// Handle a primary click on a Lens binding using the frozen [`FrameViewPair`] (S7 / S13).
    ///
    /// Returns `(consumed, optional_network_action)`.
    pub fn handle_click_with_frame(
        &mut self,
        binding: u32,
        frame: &FrameViewPair,
        pending: &PendingEditOverlay,
        epoch: &EpochViewState,
    ) -> (bool, Option<InspectorAction>) {
        if binding == 0 {
            let name_act = self.finish_name_edit();
            self.finish_hierarchy_filter_edit();
            self.close_attach_browser();
            return (false, name_act);
        }
        let is_text_edit_target =
            binding == INSPECT_FIELD_NAME || self.is_utf8_text_field_binding(binding, frame);
        if !is_text_edit_target {
            if let Some(name_act) = self.finish_name_edit() {
                // Commit an in-progress name edit on focus loss so clicking another
                // toolbar button never silently discards the typed rename.
                self.close_attach_browser();
                // One-click focus transfer: Name → Hierarchy search (P2-2 review).
                if binding == INSPECT_ACTION_HIERARCHY_FILTER {
                    self.begin_hierarchy_filter_edit();
                }
                return (true, Some(name_act));
            }
        }
        if binding != INSPECT_ACTION_HIERARCHY_FILTER {
            self.finish_hierarchy_filter_edit();
        }
        if !is_attach_browser_binding(binding) {
            self.close_attach_browser();
        }

        if let Some(vis_idx) = decode_hierarchy_binding(binding) {
            self.ensure_hierarchy_cache(frame);
            if let Some(row) = self.hierarchy_cache.get(vis_idx as usize).copied() {
                if let Some(pending) = self.ref_bind_pending {
                    if !pending.is_component_ref() {
                        if let Some(act) = self.try_complete_world_ref_bind(row.entity_id, frame) {
                            return (true, Some(act));
                        }
                    } else {
                        // ComponentRef pending: switch Inspector to the clicked entity while
                        // preserving `ref_bind_pending` so any of its component `[Pick]` buttons
                        // (including 2nd+ components of the same kind) can be chosen explicitly.
                        self.select_entity(row.entity_id, epoch);
                        return (true, None);
                    }
                }
                if let Some(child) = self.reparent_pending_child.take() {
                    if child != row.entity_id {
                        return (
                            true,
                            Some(InspectorAction::ReparentNode {
                                child_entity_id: child,
                                new_parent_entity_id: row.entity_id,
                            }),
                        );
                    }
                    return (true, None);
                }
                if self.multi_select_mode {
                    self.toggle_multi_select(row.entity_id, epoch);
                } else {
                    self.select_entity(row.entity_id, epoch);
                }
                return (true, None);
            }
            return (false, None);
        }

        let selected_entity = self.selected_entity_id;

        match binding {
            INSPECT_ACTION_CLOSE_PANEL => {
                self.visible = false;
                self.reset_transient_ui();
                return (true, None);
            }
            INSPECT_ACTION_CLEAR_HIERARCHY => {
                self.hierarchy_root_open = false;
                self.hierarchy_scroll = 0;
                self.hierarchy_filter_editing = false;
                self.clear_hierarchy_filter();
                self.clear_selection(epoch);
                return (true, None);
            }
            INSPECT_ACTION_OPEN_ROOT => {
                self.hierarchy_root_open = true;
                self.hierarchy_scroll = 0;
                return (true, None);
            }
            INSPECT_ACTION_HIERARCHY_FILTER => {
                self.begin_hierarchy_filter_edit();
                return (true, None);
            }
            INSPECT_ACTION_CLEAR_SELECTION => {
                self.clear_selection(epoch);
                return (true, None);
            }
            INSPECT_ACTION_ATTACH_MENU_BG => {
                if self.attach_menu_open && selected_entity.is_some() {
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_ATTACH_BROWSER_BACK => {
                if self.attach_menu_open && selected_entity.is_some() {
                    self.attach_browser_path.pop();
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_CREATE_EMPTY => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Empty".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_BOX => {
                // s-736: Empty `box` + assets/view hierarchy macro (host-ID chain). Not BOX primitive.
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "box".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: true,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_SPHERE => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Sphere".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::SPHERE,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_LIGHT => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Light".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: true,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_CHILD_ENTITY => {
                let Some(parent) = selected_entity else {
                    return (false, None);
                };
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                self.close_attach_browser();
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: parent,
                        name: "Empty".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: None,
                    }),
                );
            }
            INSPECT_ACTION_CREATE_PARENT_ENTITY => {
                let Some(child) = selected_entity else {
                    return (false, None);
                };
                let old_parent = frame.scene.parent(child).unwrap_or(0);
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                self.close_attach_browser();
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: old_parent,
                        name: "Empty".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                        attach_light: false,
                        attach_procedural_box: false,
                        reparent_child_after_create: Some(child),
                    }),
                );
            }
            INSPECT_ACTION_DELETE_NODE => {
                if let Some(eid) = selected_entity {
                    self.clear_selection(epoch);
                    return (true, Some(InspectorAction::DeleteNode { entity_id: eid }));
                }
                return (false, None);
            }
            INSPECT_ACTION_REPARENT_MODE => {
                if let Some(eid) = selected_entity {
                    if self.reparent_pending_child == Some(eid) {
                        self.reparent_pending_child = None;
                    } else {
                        self.ref_bind_pending = None;
                        self.reparent_pending_child = Some(eid);
                        self.hierarchy_root_open = true;
                    }
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_REPARENT_ROOT => {
                if let Some(child) = self.reparent_pending_child.take() {
                    return (
                        true,
                        Some(InspectorAction::ReparentNode {
                            child_entity_id: child,
                            new_parent_entity_id: 0,
                        }),
                    );
                }
                return (true, None);
            }
            INSPECT_ACTION_SAVE_PREFAB => {
                if let Some(eid) = selected_entity {
                    self.reparent_pending_child = None;
                    self.ref_bind_pending = None;
                    return (
                        true,
                        Some(InspectorAction::SaveSubtreePrefab {
                            root_entity_id: eid,
                        }),
                    );
                }
                return (false, None);
            }
            INSPECT_ACTION_GIZMO_TRANSLATE => {
                self.gizmo_mode = alchemy_client_core::gizmo::GizmoMode::Translate;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_ROTATE => {
                self.gizmo_mode = alchemy_client_core::gizmo::GizmoMode::Rotate;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SCALE => {
                self.gizmo_mode = alchemy_client_core::gizmo::GizmoMode::Scale;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SPACE => {
                self.gizmo_space = self.gizmo_space.toggle();
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SNAP => {
                self.gizmo_snap.cycle_for_mode(self.gizmo_mode);
                return (true, None);
            }
            INSPECT_ACTION_MULTI_SELECT_TOGGLE => {
                self.multi_select_mode = !self.multi_select_mode;
                return (true, None);
            }
            INSPECT_ACTION_MULTI_DUPLICATE => {
                let ids: Vec<u32> = self
                    .all_selected_entity_ids()
                    .into_iter()
                    .filter(|&id| frame.scene.is_live(id))
                    .collect();
                if !ids.is_empty() {
                    return (
                        true,
                        Some(InspectorAction::DuplicateMulti { entity_ids: ids }),
                    );
                }
                return (false, None);
            }
            INSPECT_ACTION_MULTI_DELETE => {
                let ids: Vec<u32> = self
                    .all_selected_entity_ids()
                    .into_iter()
                    .filter(|&id| frame.scene.is_live(id))
                    .collect();
                if !ids.is_empty() {
                    return (true, Some(InspectorAction::DeleteMulti { entity_ids: ids }));
                }
                return (false, None);
            }
            INSPECT_FIELD_ACTIVE => {
                if let Some(eid) = selected_entity {
                    let cur = resolve_node_active(&frame.scene, pending, eid);
                    return (
                        true,
                        Some(InspectorAction::SetNodeField {
                            entity_id: eid,
                            field_id: NODE_PROP_ACTIVE,
                            value: PropValue::Bool(!cur),
                        }),
                    );
                }
                return (false, None);
            }
            INSPECT_FIELD_NAME => {
                if let Some(eid) = selected_entity {
                    self.finish_hierarchy_filter_edit();
                    let already_editing_node_name = self.name_editing
                        && matches!(
                            self.draft,
                            Some(InspectorDraft::Text {
                                entity_id,
                                component_id: None,
                                field_id: NODE_PROP_NAME,
                                ..
                            }) if entity_id == eid
                        );
                    let prev_commit = if !already_editing_node_name && self.name_editing {
                        self.finish_name_edit()
                    } else {
                        None
                    };
                    let cur = resolve_node_name(&frame.scene, pending, self.draft.as_ref(), eid)
                        .unwrap_or("")
                        .to_string();
                    self.draft = Some(InspectorDraft::Text {
                        entity_id: eid,
                        component_id: None,
                        field_id: NODE_PROP_NAME,
                        text: cur,
                    });
                    self.name_editing = true;
                    self.close_attach_browser();
                    return (true, prev_commit);
                }
                return (false, None);
            }
            INSPECT_ACTION_TOGGLE_ATTACH_MENU => {
                if selected_entity.is_some() {
                    if self.attach_menu_open {
                        self.close_attach_browser();
                    } else {
                        self.attach_menu_open = true;
                        self.attach_browser_path.clear();
                    }
                    return (true, None);
                }
                return (false, None);
            }
            _ => {}
        }

        // s-716 / s-771: hierarchical category_path drill-down / kind Attach from registry-driven bindings.
        if let Some(sub_slot) = decode_attach_category_slot(binding) {
            if selected_entity.is_none() || !self.attach_menu_open {
                return (false, None);
            }
            let idx = usize::from(sub_slot);
            let next_seg = {
                let (entries, _) = self.ensure_attach_browser_cache();
                attach_browser_subcategories_capped(entries)
                    .get(idx)
                    .copied()
            };
            if let Some(seg) = next_seg {
                self.attach_browser_path.push(seg);
            }
            return (true, None);
        }
        if let Some(disc) = decode_attach_kind_disc(binding) {
            let Some(eid) = selected_entity.filter(|_| self.attach_menu_open) else {
                return (false, None);
            };
            let Some(kind) = ComponentKind::from_u16(disc) else {
                // Unknown discriminant: consume, keep browser open (fail-closed · matches category).
                return (true, None);
            };
            self.close_attach_browser();
            let cid = self.alloc_component_id(frame);
            return (
                true,
                Some(InspectorAction::AttachComponent {
                    entity_id: eid,
                    component_id: cid,
                    kind,
                }),
            );
        }

        let Some(eid) = selected_entity else {
            return (false, None);
        };
        let Some(dec) = decode_inspector_binding(binding) else {
            return (false, None);
        };

        match dec.section {
            InspectorSection::ComponentHeader => {
                let Some(comp) = frame
                    .scene
                    .entity_components(eid)
                    .nth(dec.comp_slot as usize)
                else {
                    return (false, None);
                };
                match dec.sub_slot {
                    COMP_HEADER_COLLAPSE => {
                        if !self.collapsed_components.remove(&comp.id) {
                            self.collapsed_components.insert(comp.id);
                        }
                        (true, None)
                    }
                    COMP_HEADER_ENABLED => (
                        true,
                        Some(InspectorAction::SetComponentEnabled {
                            component_id: comp.id,
                            enabled: !comp.enabled,
                        }),
                    ),
                    COMP_HEADER_REMOVE => (
                        true,
                        Some(InspectorAction::DetachComponent {
                            component_id: comp.id,
                        }),
                    ),
                    COMP_HEADER_PICK_REF => {
                        if let Some(pending) = self.ref_bind_pending {
                            if frame.scene.is_live(eid)
                                && pending.accepts_component_candidate(
                                    comp.kind,
                                    comp.attached,
                                    comp.enabled,
                                )
                            {
                                self.ref_bind_pending = None;
                                return (
                                    true,
                                    Some(InspectorAction::SetComponentField {
                                        entity_id: pending.owner_entity_id,
                                        component_id: pending.component_id,
                                        field_id: pending.field_id,
                                        value: PropValue::ComponentRef(comp.id),
                                    }),
                                );
                            }
                        }
                        (false, None)
                    }
                    _ => (false, None),
                }
            }
            InspectorSection::ComponentField => {
                let Some(comp) = frame
                    .scene
                    .entity_components(eid)
                    .nth(dec.comp_slot as usize)
                else {
                    return (false, None);
                };
                let Some(spec) = ComponentSpec::lookup(comp.kind)
                    .fields
                    .get(dec.field_idx as usize)
                else {
                    return (false, None);
                };
                match spec.kind {
                    FieldValueKind::U32Enum { labels } => {
                        let count = labels.len() as u32;
                        if count == 0 {
                            return (false, None);
                        }
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::U32(v) => v,
                            _ => 0,
                        };
                        let next = (cur + 1) % count;
                        return (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                value: PropValue::U32(next),
                            }),
                        );
                    }
                    FieldValueKind::EntityRef => {
                        if dec.sub_slot == COMP_FIELD_SUB_CLEAR {
                            self.ref_bind_pending = None;
                            return (
                                true,
                                Some(InspectorAction::SetComponentField {
                                    entity_id: eid,
                                    component_id: comp.id,
                                    field_id: spec.field_id,
                                    value: PropValue::EntityRef(0),
                                }),
                            );
                        }
                        if dec.sub_slot == COMP_FIELD_SUB_PRIMARY {
                            let req = RefBindPending {
                                owner_entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                target: RefBindTarget::Entity,
                            };
                            if self.ref_bind_pending == Some(req) {
                                self.ref_bind_pending = None;
                            } else {
                                self.reparent_pending_child = None;
                                self.ref_bind_pending = Some(req);
                            }
                            return (true, None);
                        }
                    }
                    FieldValueKind::ComponentRef { accepts } => {
                        if dec.sub_slot == COMP_FIELD_SUB_CLEAR {
                            self.ref_bind_pending = None;
                            return (
                                true,
                                Some(InspectorAction::SetComponentField {
                                    entity_id: eid,
                                    component_id: comp.id,
                                    field_id: spec.field_id,
                                    value: PropValue::ComponentRef(0),
                                }),
                            );
                        }
                        if dec.sub_slot == COMP_FIELD_SUB_PRIMARY {
                            let req = RefBindPending {
                                owner_entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                target: RefBindTarget::Component { accepts },
                            };
                            if self.ref_bind_pending == Some(req) {
                                self.ref_bind_pending = None;
                            } else {
                                self.reparent_pending_child = None;
                                self.ref_bind_pending = Some(req);
                            }
                            return (true, None);
                        }
                    }
                    FieldValueKind::Utf8Text | FieldValueKind::AssetUri
                        if dec.sub_slot == COMP_FIELD_SUB_PRIMARY =>
                    {
                        self.finish_hierarchy_filter_edit();
                        let already_editing_this = self.name_editing
                            && matches!(
                                self.draft,
                                Some(InspectorDraft::Text {
                                    entity_id,
                                    component_id: Some(d_cid),
                                    field_id,
                                    ..
                                }) if entity_id == eid
                                    && d_cid == comp.id
                                    && field_id == spec.field_id
                            );
                        let prev_commit = if !already_editing_this && self.name_editing {
                            self.finish_name_edit()
                        } else {
                            None
                        };
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::Bytes(b) => String::from_utf8(b).unwrap_or_default(),
                            _ => String::new(),
                        };
                        self.draft = Some(InspectorDraft::Text {
                            entity_id: eid,
                            component_id: Some(comp.id),
                            field_id: spec.field_id,
                            text: cur,
                        });
                        self.name_editing = true;
                        self.close_attach_browser();
                        return (true, prev_commit);
                    }
                    FieldValueKind::TriggerPulse if dec.sub_slot == COMP_FIELD_SUB_PRIMARY => {
                        let cur = match resolve_component_field(
                            &frame.scene,
                            pending,
                            self.draft.as_ref(),
                            eid,
                            comp.id,
                            spec,
                        ) {
                            PropValue::U32(v) => v,
                            _ => 0,
                        };
                        return (
                            true,
                            Some(InspectorAction::SetComponentField {
                                entity_id: eid,
                                component_id: comp.id,
                                field_id: spec.field_id,
                                value: PropValue::U32(cur.wrapping_add(1)),
                            }),
                        );
                    }
                    _ => {}
                }
                (false, None)
            }
            _ => (false, None),
        }
    }

    /// True when `binding` targets a `FieldValueKind::Utf8Text` or `FieldValueKind::AssetUri`
    /// primary control on the selected entity.
    fn is_utf8_text_field_binding(&self, binding: u32, frame: &FrameViewPair) -> bool {
        let Some(eid) = self.selected_entity_id else {
            return false;
        };
        let Some(dec) = decode_inspector_binding(binding) else {
            return false;
        };
        if dec.section != InspectorSection::ComponentField || dec.sub_slot != COMP_FIELD_SUB_PRIMARY
        {
            return false;
        }
        let Some(comp) = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)
        else {
            return false;
        };
        let cspec = ComponentSpec::lookup(comp.kind);
        cspec
            .fields
            .get(dec.field_idx as usize)
            .is_some_and(|f| matches!(f.kind, FieldValueKind::Utf8Text | FieldValueKind::AssetUri))
    }
}
