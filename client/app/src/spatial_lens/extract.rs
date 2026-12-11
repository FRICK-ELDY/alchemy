//! Hierarchy / Inspector → AdaptedLayout view → GpuUiPrim (x00bb–x00f4 / x0103 F5.1 / I-1).
//!
//! Guarantees: Resonite-style 2-pane layout (Hierarchy left, Inspector right);
//! Home button opens Root hierarchy; Clear (`×`) resets pane to blank;
//! viewport-window extract only; DirectNumber pose fields without String;
//! short ASCII MsdfGlyph labels (Tier-1 Static MSDF) + Tier-1 MSDF icons;
//! selected_entity_id scrub when entity is not live; scroll clamp; Inspector POS scrub draft preview (x00f2);
//! SoftLease chrome (`LK` + holder; mine/other color · x00f3);
//! multi-axis draft_xyz + 2D scrub (x00f4); paint keys carry `binding_id` for [`pick_panel`] (x0103).
//!
//! Paint contract types live in `system_ui::paint` (Dash + Lens consumer). Input remains
//! `GpuUiPrim.binding_id` / [`crate::spatial_lens::hit`]; AdaptedHit is not wired for Lens.
//!
//! Non-guarantees: CJK labels; WorldRoot CRDT sync for Name/Active/Rotation/Scale/Attach (local
//! state in I-1; protocol sync follows in C-0..C-3); XR Personal Lens wiring.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::sync::Arc;

use alchemy_shared_sim::{ComponentKind, ComponentSpec, FieldSpec, FieldValueKind, PropValue};
use glam::{Mat4, Vec3};

use super::binding::{
    action_binding, comp_field_binding, comp_header_binding, decode_inspector_binding,
    encode_hierarchy_binding, slot_attr_binding, InspectorSection, ACTION_ATTACH_LIGHT,
    ACTION_ATTACH_LOGIC, ACTION_ATTACH_MATERIAL, ACTION_ATTACH_MENU_BG, ACTION_CLEAR_HIERARCHY,
    ACTION_CLEAR_SELECTION, ACTION_CLOSE_PANEL, ACTION_CREATE_BOX, ACTION_CREATE_EMPTY,
    ACTION_CREATE_LIGHT, ACTION_CREATE_SPHERE, ACTION_DELETE_NODE, ACTION_GIZMO_ROTATE,
    ACTION_GIZMO_SCALE, ACTION_GIZMO_SNAP, ACTION_GIZMO_SPACE, ACTION_GIZMO_TRANSLATE,
    ACTION_MULTI_DELETE, ACTION_MULTI_DUPLICATE, ACTION_MULTI_SELECT_TOGGLE, ACTION_OPEN_ROOT,
    ACTION_REPARENT_MODE, ACTION_REPARENT_ROOT, ACTION_SAVE_PREFAB, ACTION_TOGGLE_ATTACH_MENU,
    COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY, COMP_HEADER_COLLAPSE, COMP_HEADER_ENABLED,
    COMP_HEADER_PICK_REF, COMP_HEADER_REMOVE, SLOT_ATTR_ACTIVE, SLOT_ATTR_NAME, SLOT_ATTR_POS,
    SLOT_ATTR_READY, SLOT_ATTR_ROT, SLOT_ATTR_SCALE,
};
use super::frame_view::{
    flatten_scene_hierarchy, resolve_component_field, resolve_node_active, resolve_node_name,
    FrameViewPair, HierarchyTreeRow, InspectorDraft, NODE_PROP_ACTIVE, NODE_PROP_NAME,
};
use super::glass::{
    card_payload, control_payload, shell_payload, shell_rect_inset, ACCENT, CARD_FILL, CHROME_FILL,
    CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, DANGER, FIELD_FOCUS, FIELD_IDLE, MUTED, ROW_SELECT,
    SHELL_BORDER, SHELL_FILL, TEXT,
};
use super::lod::update_panel_lod;
use super::msdf::{measure_ascii_width, push_ascii_glyphs, AsciiGlyphBlit, MSDF_ADVANCE_SCALE};
use super::prim::{
    pack_direct_number, pack_panel_kind, pack_rgba8, GpuPanelHeader, GpuUiPrim, UiPrimKind,
};
use super::property_schema::{
    decode_schema_edit_field, emit_schema_rows, PropertyDescriptor, PropertyKind, PropertyRow,
    PropertyValue, SchemaLayoutMetrics, DEFAULT_LABEL_W,
};
use crate::epoch_view::EpochViewState;
use crate::pending_edits::PendingEditOverlay;
use crate::scene::{CameraLook, EntityPose};
use crate::system_ui::paint::{
    pack_paint_to_gpu, AdaptedLayout, AdaptedViewBuilder, GpuPrimSpan, LabelText,
};
use crate::system_ui::{Color as LayoutColor, Rect as LayoutRect};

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
    /// Create a new Empty / Primitive (Box / Sphere / Light) node (S13).
    CreateNode {
        parent_entity_id: u32,
        name: String,
        primitive_kind: u32,
        attach_light: bool,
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
const fn component_kind_title(kind: ComponentKind) -> &'static str {
    match kind {
        ComponentKind::Material => "Material",
        ComponentKind::Light => "Light",
        ComponentKind::Logic => "Logic",
    }
}

/// Active laser / Hierarchy / Component-row reference bind request (S15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefBindPending {
    pub owner_entity_id: u32,
    pub component_id: u64,
    pub field_id: u32,
    pub is_component_ref: bool,
}

/// Choose the most appropriate live component on `target_entity_id` when binding a
/// `ComponentRef` field via a 3D laser pick or Hierarchy row click (S15).
fn resolve_preferred_component_ref_for_field(
    scene: &alchemy_shared_sim::SceneStore,
    target_entity_id: u32,
    field_id: u32,
) -> Option<u64> {
    if !scene.is_live(target_entity_id) {
        return None;
    }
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
            .find(|c| c.kind == wanted)
        {
            return Some(comp.id);
        }
    }
    scene
        .entity_components(target_entity_id)
        .next()
        .map(|c| c.id)
}

#[inline]
fn quat_to_euler_deg(q: [f32; 4]) -> [f64; 3] {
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
fn euler_deg_to_quat(deg: [f64; 3]) -> [f64; 4] {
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
    pub gizmo_mode: crate::gizmo::GizmoMode,
    /// Active 3D Gizmo coordinate frame (World / Local · S14).
    pub gizmo_space: crate::gizmo::GizmoSpace,
    /// Active 3D Gizmo & VR two-hand snap settings (S14).
    pub gizmo_snap: crate::gizmo::SnapConfig,
    /// Active unsubmitted UI edit draft (never mutates Published `SceneStore` · S3 / S7).
    pub draft: Option<InspectorDraft>,
    /// UI-only collapsed component IDs (S3 / S7).
    pub collapsed_components: HashSet<u64>,
    pub hovered_binding: u32,
    /// Last panel-space hover UV (px) for left/right pane wheel scroll routing (I-1).
    pub last_hover_uv: Option<[f32; 2]>,
    /// True while the Name input field has desktop keyboard focus (I-1).
    pub name_editing: bool,
    /// True while the `+ Attach Component` picker menu is open (I-1).
    pub attach_menu_open: bool,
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
    hierarchy_cache_key: (usize, u64, usize),
    hierarchy_cache: Vec<HierarchyTreeRow>,
    /// Local peer actor id used to partition `ComponentId` space (S19).
    local_actor_id: u64,
    /// Monotonic local sequence for peer-partitioned `ComponentId` generation (S7 / S19).
    next_local_component_seq: u32,
    /// Reused AdaptedLayout / GPU spans across packs (foundation P4 · x0103).
    pack_view: AdaptedLayout,
    pack_spans: Vec<GpuPrimSpan>,
}

/// Left Hierarchy pane width in px (I-1).
pub const LEFT_PANE_W: f32 = 260.0;
const PANE_GAP: f32 = 8.0;
const MAX_ENTITY_NAME_LEN: usize = 48;

/// Largest useful right-pane scroll for `content_h` px of rows in a `body_h` px viewport (I-1).
fn inspector_max_scroll(content_h: f32, body_h: f32) -> f32 {
    (content_h + 8.0 - body_h).max(0.0)
}

/// Left pane width for a panel `w` px wide (I-1). Shared by layout and wheel routing so the
/// hit-test split and the painted split can never disagree.
fn left_pane_width(w: f32) -> f32 {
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
            inspector_scroll: 0.0,
            inspector_content_h: 0.0,
            selected_entity_id: None,
            multi_selected: Vec::new(),
            multi_select_mode: false,
            gizmo_mode: crate::gizmo::GizmoMode::Translate,
            gizmo_space: crate::gizmo::GizmoSpace::World,
            gizmo_snap: crate::gizmo::SnapConfig::default(),
            draft: None,
            collapsed_components: HashSet::new(),
            hovered_binding: 0,
            last_hover_uv: None,
            name_editing: false,
            attach_menu_open: false,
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

    /// Refresh flattened Hierarchy cache only when `frame.scene` generation changed (S7).
    pub fn ensure_hierarchy_cache(&mut self, frame: &FrameViewPair) -> &[HierarchyTreeRow] {
        let key = (
            Arc::as_ptr(&frame.scene) as usize,
            frame.scene.max_lamport(),
            frame.scene.len(),
        );
        if self.hierarchy_cache_key != key {
            self.hierarchy_cache = flatten_scene_hierarchy(&frame.scene);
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

    /// Finish editing the Name field and emit a `SetNodeField(NODE_NAME)` action if valid (S13).
    #[inline]
    pub fn finish_name_edit(&mut self) -> Option<InspectorAction> {
        self.name_editing = false;
        if let Some(InspectorDraft::Text {
            entity_id,
            field_id,
            text,
        }) = self.draft.take()
        {
            if field_id == NODE_PROP_NAME
                && entity_id != 0
                && alchemy_protocol::is_valid_node_name(&text)
            {
                return Some(InspectorAction::SetNodeField {
                    entity_id,
                    field_id: NODE_PROP_NAME,
                    value: PropValue::Bytes(text.into_bytes()),
                });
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

    /// Append printable ASCII text to the selected entity's Name draft (S7).
    pub fn on_name_text_input(&mut self, text: &str) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self.selected_entity_id else {
            self.name_editing = false;
            return;
        };
        let buf = match &mut self.draft {
            Some(InspectorDraft::Text {
                entity_id,
                field_id,
                text: cur,
            }) if *entity_id == eid && *field_id == NODE_PROP_NAME => cur,
            _ => {
                self.draft = Some(InspectorDraft::Text {
                    entity_id: eid,
                    field_id: NODE_PROP_NAME,
                    text: String::new(),
                });
                match &mut self.draft {
                    Some(InspectorDraft::Text { text: cur, .. }) => cur,
                    _ => unreachable!(),
                }
            }
        };
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if buf.len() + ch.len_utf8() > MAX_ENTITY_NAME_LEN {
                break;
            }
            buf.push(ch);
        }
    }

    /// Delete one character from the selected entity's Name draft (S7).
    pub fn on_name_backspace(&mut self) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self.selected_entity_id else {
            self.name_editing = false;
            return;
        };
        if let Some(InspectorDraft::Text {
            entity_id,
            field_id,
            text,
        }) = &mut self.draft
        {
            if *entity_id == eid && *field_id == NODE_PROP_NAME {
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
        let keep_ref_bind = self.ref_bind_pending.filter(|p| p.is_component_ref);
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

    /// Drop transient Name typing, Attach popup, reparent pick mode, active draft, and scalar scrub.
    pub fn reset_transient_ui(&mut self) {
        self.name_editing = false;
        self.attach_menu_open = false;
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
        if pending.is_component_ref {
            let cid = resolve_preferred_component_ref_for_field(
                &frame.scene,
                target_entity_id,
                pending.field_id,
            )?;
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
            self.attach_menu_open = false;
            return (false, name_act);
        }
        if binding != INSPECT_FIELD_NAME {
            if let Some(name_act) = self.finish_name_edit() {
                // Commit an in-progress name edit on focus loss so clicking another
                // toolbar button never silently discards the typed rename.
                self.attach_menu_open = false;
                return (true, Some(name_act));
            }
        }
        if !matches!(
            binding,
            INSPECT_ACTION_TOGGLE_ATTACH_MENU
                | INSPECT_ACTION_ATTACH_MENU_BG
                | INSPECT_ACTION_ATTACH_MATERIAL
                | INSPECT_ACTION_ATTACH_LIGHT
                | INSPECT_ACTION_ATTACH_LOGIC
        ) {
            self.attach_menu_open = false;
        }

        if let Some(vis_idx) = decode_hierarchy_binding(binding) {
            self.ensure_hierarchy_cache(frame);
            if let Some(row) = self.hierarchy_cache.get(vis_idx as usize).copied() {
                if let Some(pending) = self.ref_bind_pending {
                    if !pending.is_component_ref {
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
                self.clear_selection(epoch);
                return (true, None);
            }
            INSPECT_ACTION_OPEN_ROOT => {
                self.hierarchy_root_open = true;
                self.hierarchy_scroll = 0;
                return (true, None);
            }
            INSPECT_ACTION_CLEAR_SELECTION => {
                self.clear_selection(epoch);
                return (true, None);
            }
            INSPECT_ACTION_ATTACH_MENU_BG => return (true, None),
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
                    }),
                );
            }
            INSPECT_ACTION_CREATE_BOX => {
                self.hierarchy_root_open = true;
                self.reparent_pending_child = None;
                self.ref_bind_pending = None;
                return (
                    true,
                    Some(InspectorAction::CreateNode {
                        parent_entity_id: selected_entity.unwrap_or(0),
                        name: "Box".to_string(),
                        primitive_kind: alchemy_protocol::primitive_kind::BOX,
                        attach_light: false,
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
                self.gizmo_mode = crate::gizmo::GizmoMode::Translate;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_ROTATE => {
                self.gizmo_mode = crate::gizmo::GizmoMode::Rotate;
                return (true, None);
            }
            INSPECT_ACTION_GIZMO_SCALE => {
                self.gizmo_mode = crate::gizmo::GizmoMode::Scale;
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
                    let cur = resolve_node_name(&frame.scene, pending, self.draft.as_ref(), eid)
                        .unwrap_or("")
                        .to_string();
                    self.draft = Some(InspectorDraft::Text {
                        entity_id: eid,
                        field_id: NODE_PROP_NAME,
                        text: cur,
                    });
                    self.name_editing = true;
                    self.attach_menu_open = false;
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_TOGGLE_ATTACH_MENU => {
                if selected_entity.is_some() {
                    self.attach_menu_open = !self.attach_menu_open;
                    return (true, None);
                }
                return (false, None);
            }
            INSPECT_ACTION_ATTACH_MATERIAL => {
                self.attach_menu_open = false;
                if let Some(eid) = selected_entity {
                    let cid = self.alloc_component_id(frame);
                    return (
                        true,
                        Some(InspectorAction::AttachComponent {
                            entity_id: eid,
                            component_id: cid,
                            kind: ComponentKind::Material,
                        }),
                    );
                }
                return (false, None);
            }
            INSPECT_ACTION_ATTACH_LIGHT => {
                self.attach_menu_open = false;
                if let Some(eid) = selected_entity {
                    let cid = self.alloc_component_id(frame);
                    return (
                        true,
                        Some(InspectorAction::AttachComponent {
                            entity_id: eid,
                            component_id: cid,
                            kind: ComponentKind::Light,
                        }),
                    );
                }
                return (false, None);
            }
            INSPECT_ACTION_ATTACH_LOGIC => {
                self.attach_menu_open = false;
                if let Some(eid) = selected_entity {
                    let cid = self.alloc_component_id(frame);
                    return (
                        true,
                        Some(InspectorAction::AttachComponent {
                            entity_id: eid,
                            component_id: cid,
                            kind: ComponentKind::Logic,
                        }),
                    );
                }
                return (false, None);
            }
            _ => {}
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
                            if pending.is_component_ref {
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
                                is_component_ref: false,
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
                    FieldValueKind::ComponentRef => {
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
                                is_component_ref: true,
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
}

/// Binding id layout: structured bit layout from [`super::binding`] (S3 · §7.2).
pub fn hierarchy_binding(row_id: u32) -> u32 {
    encode_hierarchy_binding(row_id)
}

pub fn decode_hierarchy_binding(binding: u32) -> Option<u32> {
    super::binding::decode_hierarchy_binding(binding)
}

pub const INSPECT_FIELD_POS_X: u32 = slot_attr_binding(SLOT_ATTR_POS, 0);
pub const INSPECT_FIELD_POS_Y: u32 = slot_attr_binding(SLOT_ATTR_POS, 1);
pub const INSPECT_FIELD_POS_Z: u32 = slot_attr_binding(SLOT_ATTR_POS, 2);
pub const INSPECT_FIELD_READY: u32 = slot_attr_binding(SLOT_ATTR_READY, 0);

/// Basic slot property bindings (structured S3 · §7.2).
pub const INSPECT_FIELD_NAME: u32 = slot_attr_binding(SLOT_ATTR_NAME, 0);
pub const INSPECT_FIELD_ACTIVE: u32 = slot_attr_binding(SLOT_ATTR_ACTIVE, 0);
pub const INSPECT_FIELD_ROT_X: u32 = slot_attr_binding(SLOT_ATTR_ROT, 0);
#[allow(dead_code)]
pub const INSPECT_FIELD_ROT_Y: u32 = slot_attr_binding(SLOT_ATTR_ROT, 1);
#[allow(dead_code)]
pub const INSPECT_FIELD_ROT_Z: u32 = slot_attr_binding(SLOT_ATTR_ROT, 2);
pub const INSPECT_FIELD_SCALE_X: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 0);
#[allow(dead_code)]
pub const INSPECT_FIELD_SCALE_Y: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 1);
#[allow(dead_code)]
pub const INSPECT_FIELD_SCALE_Z: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 2);

/// Panel / pane chrome action bindings (structured S3 · §7.2).
pub const INSPECT_ACTION_CLOSE_PANEL: u32 = action_binding(ACTION_CLOSE_PANEL);
pub const INSPECT_ACTION_CLEAR_HIERARCHY: u32 = action_binding(ACTION_CLEAR_HIERARCHY);
pub const INSPECT_ACTION_OPEN_ROOT: u32 = action_binding(ACTION_OPEN_ROOT);
pub const INSPECT_ACTION_CLEAR_SELECTION: u32 = action_binding(ACTION_CLEAR_SELECTION);
pub const INSPECT_ACTION_TOGGLE_ATTACH_MENU: u32 = action_binding(ACTION_TOGGLE_ATTACH_MENU);
pub const INSPECT_ACTION_ATTACH_MATERIAL: u32 = action_binding(ACTION_ATTACH_MATERIAL);
pub const INSPECT_ACTION_ATTACH_LIGHT: u32 = action_binding(ACTION_ATTACH_LIGHT);
pub const INSPECT_ACTION_ATTACH_LOGIC: u32 = action_binding(ACTION_ATTACH_LOGIC);
/// Attach popup background (non-zero so clicks do not fall through to controls behind it).
pub const INSPECT_ACTION_ATTACH_MENU_BG: u32 = action_binding(ACTION_ATTACH_MENU_BG);
/// Node CRUD & subtree Prefab action bindings (S13).
pub const INSPECT_ACTION_CREATE_EMPTY: u32 = action_binding(ACTION_CREATE_EMPTY);
pub const INSPECT_ACTION_CREATE_BOX: u32 = action_binding(ACTION_CREATE_BOX);
pub const INSPECT_ACTION_CREATE_SPHERE: u32 = action_binding(ACTION_CREATE_SPHERE);
pub const INSPECT_ACTION_CREATE_LIGHT: u32 = action_binding(ACTION_CREATE_LIGHT);
pub const INSPECT_ACTION_DELETE_NODE: u32 = action_binding(ACTION_DELETE_NODE);
pub const INSPECT_ACTION_REPARENT_MODE: u32 = action_binding(ACTION_REPARENT_MODE);
pub const INSPECT_ACTION_REPARENT_ROOT: u32 = action_binding(ACTION_REPARENT_ROOT);
pub const INSPECT_ACTION_SAVE_PREFAB: u32 = action_binding(ACTION_SAVE_PREFAB);
/// 3D Gizmo & multi-selection direct manipulation action bindings (S14).
pub const INSPECT_ACTION_GIZMO_TRANSLATE: u32 = action_binding(ACTION_GIZMO_TRANSLATE);
pub const INSPECT_ACTION_GIZMO_ROTATE: u32 = action_binding(ACTION_GIZMO_ROTATE);
pub const INSPECT_ACTION_GIZMO_SCALE: u32 = action_binding(ACTION_GIZMO_SCALE);
pub const INSPECT_ACTION_GIZMO_SPACE: u32 = action_binding(ACTION_GIZMO_SPACE);
pub const INSPECT_ACTION_GIZMO_SNAP: u32 = action_binding(ACTION_GIZMO_SNAP);
pub const INSPECT_ACTION_MULTI_SELECT_TOGGLE: u32 = action_binding(ACTION_MULTI_SELECT_TOGGLE);
pub const INSPECT_ACTION_MULTI_DUPLICATE: u32 = action_binding(ACTION_MULTI_DUPLICATE);
pub const INSPECT_ACTION_MULTI_DELETE: u32 = action_binding(ACTION_MULTI_DELETE);

const MAX_COMPONENT_BINDINGS: u32 = 4096;

#[inline]
pub fn comp_toggle_binding(idx: usize) -> u32 {
    comp_header_binding(
        (idx as u32).min(MAX_COMPONENT_BINDINGS - 1) as u16,
        COMP_HEADER_COLLAPSE,
    )
}

#[inline]
pub fn comp_remove_binding(idx: usize) -> u32 {
    comp_header_binding(
        (idx as u32).min(MAX_COMPONENT_BINDINGS - 1) as u16,
        COMP_HEADER_REMOVE,
    )
}

#[inline]
pub fn comp_pick_ref_binding(idx: usize) -> u32 {
    comp_header_binding(
        (idx as u32).min(MAX_COMPONENT_BINDINGS - 1) as u16,
        COMP_HEADER_PICK_REF,
    )
}

/// Meters of world translation per Lens UV pixel while scrubbing (x00f2).
pub const INSPECTOR_SCRUB_M_PER_PX: f64 = 0.01;

/// UV px dead-zone for secondary-axis (Δv) dirty; primary uses only `f64::EPSILON` (x00f4).
pub const INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX: f64 = 2.0;

/// Built-in Transform Position schema descriptor (R0-3).
const TRANSFORM_POS_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_POS_X,
    label: "Position",
    kind: PropertyKind::Vec3 {
        decimals: 3,
        axis_labels: ["X", "Y", "Z"],
    },
    edit_field_ids: &[
        alchemy_protocol::edit_field_id::POS_X,
        alchemy_protocol::edit_field_id::POS_Y,
        alchemy_protocol::edit_field_id::POS_Z,
    ],
};

/// Built-in Transform Rotation schema descriptor (local in I-1).
const TRANSFORM_ROT_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_ROT_X,
    label: "Rotation",
    kind: PropertyKind::Vec3 {
        decimals: 1,
        axis_labels: ["X", "Y", "Z"],
    },
    edit_field_ids: &[],
};

/// Built-in Transform Scale schema descriptor (local in I-1).
const TRANSFORM_SCALE_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_SCALE_X,
    label: "Scale",
    kind: PropertyKind::Vec3 {
        decimals: 2,
        axis_labels: ["X", "Y", "Z"],
    },
    edit_field_ids: &[],
};

/// Built-in Active toggle schema descriptor (local in I-1).
const SLOT_ACTIVE_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_ACTIVE,
    label: "Active",
    kind: PropertyKind::Bool,
    edit_field_ids: &[],
};

/// Built-in Transform Readiness schema descriptor (read-only; R0-3).
const TRANSFORM_READY_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_READY,
    label: "Ready",
    kind: PropertyKind::Float {
        decimals: 0,
        min: 0.0,
        max: f64::MAX,
    },
    edit_field_ids: &[],
};

const TRANSFORM_SCHEMA: &[PropertyDescriptor] = &[TRANSFORM_POS_DESC, TRANSFORM_READY_DESC];

/// Inspector binding IDs for Material component properties (R1-4; MSB `0x8000_0000` set).
pub const INSPECT_FIELD_MAT_SHADER: u32 = comp_field_binding(0, 0, 0);
pub const INSPECT_FIELD_MAT_METALLIC: u32 = comp_field_binding(0, 1, 0);
pub const INSPECT_FIELD_MAT_ROUGHNESS: u32 = comp_field_binding(0, 2, 0);
pub const INSPECT_FIELD_MAT_EMISSIVE: u32 = comp_field_binding(0, 3, 0);

/// Built-in Material component schema descriptors (R1-4).
pub const MATERIAL_SCHEMA: &[PropertyDescriptor] = &[
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_SHADER,
        label: "Shader",
        kind: PropertyKind::Enum {
            variants: &["PBS", "Toon"],
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_SHADER],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_METALLIC,
        label: "Metallic",
        kind: PropertyKind::Float {
            decimals: 2,
            min: 0.0,
            max: 1.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_METALLIC],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_ROUGHNESS,
        label: "Roughness",
        kind: PropertyKind::Float {
            decimals: 2,
            min: 0.04,
            max: 1.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_ROUGHNESS],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_EMISSIVE,
        label: "Emissive",
        kind: PropertyKind::Color,
        edit_field_ids: &[
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
        ],
    },
];

/// Inspector binding IDs for Light component properties (R1-4; MSB `0x8000_0000` set).
pub const INSPECT_FIELD_LIGHT_KIND: u32 = comp_field_binding(1, 0, 0);
pub const INSPECT_FIELD_LIGHT_RANGE: u32 = comp_field_binding(1, 1, 0);
pub const INSPECT_FIELD_LIGHT_COLOR: u32 = comp_field_binding(1, 2, 0);

/// Built-in Light component schema descriptors (R1-4).
pub const LIGHT_SCHEMA: &[PropertyDescriptor] = &[
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_KIND,
        label: "Light",
        kind: PropertyKind::Enum {
            variants: &["None", "Dir", "Point", "Spot"],
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::LIGHT_KIND],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_RANGE,
        label: "Range",
        kind: PropertyKind::Float {
            decimals: 2,
            min: 0.1,
            max: 500.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::LIGHT_RANGE],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_COLOR,
        label: "Color",
        kind: PropertyKind::Color,
        edit_field_ids: &[
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
        ],
    },
];

/// Map Inspector binding → `edit_field_id::POS_*` (readiness is not editable).
pub fn decode_inspector_pos_binding(binding: u32) -> Option<u32> {
    decode_schema_edit_field(TRANSFORM_SCHEMA, binding)
}

/// Map any Inspector binding (Transform / Material / Light) → wire `edit_field_id::*` (R1-4).
#[allow(dead_code)] // Consumed by Inspector component panels.
pub fn decode_inspector_field_binding(binding: u32) -> Option<u32> {
    decode_schema_edit_field(TRANSFORM_SCHEMA, binding)
        .or_else(|| decode_schema_edit_field(MATERIAL_SCHEMA, binding))
        .or_else(|| decode_schema_edit_field(LIGHT_SCHEMA, binding))
}

/// Axis index 0..2 for an Inspector POS binding.
pub fn inspector_pos_axis(binding: u32) -> Option<usize> {
    match binding {
        INSPECT_FIELD_POS_X => Some(0),
        INSPECT_FIELD_POS_Y => Some(1),
        INSPECT_FIELD_POS_Z => Some(2),
        _ => None,
    }
}

/// Cyclic next axis for 2D scrub secondary (Δv): X→Y, Y→Z, Z→X (x00f4).
#[inline]
pub fn inspector_secondary_axis(primary: usize) -> usize {
    (primary + 1) % 3
}

/// Wire `edit_field_id::POS_*` for axis 0..2.
#[inline]
pub fn pos_field_id_for_axis(axis: usize) -> Option<u32> {
    match axis {
        0 => Some(alchemy_protocol::edit_field_id::POS_X),
        1 => Some(alchemy_protocol::edit_field_id::POS_Y),
        2 => Some(alchemy_protocol::edit_field_id::POS_Z),
        _ => None,
    }
}

/// World XYZ on Curr for `row` (one Curr load; all finite).
pub fn world_pos_xyz(epoch: &EpochViewState, row: u32) -> Option<[f64; 3]> {
    let curr = epoch.snapshots.load_curr();
    let xf = curr.world_transforms.get(row as usize)?;
    let p = xf.position;
    (p[0].is_finite() && p[1].is_finite() && p[2].is_finite()).then_some(p)
}

/// World XYZ (`f64`) on Curr for live wire `entity_id` (skips tombstones; all finite · #565).
pub fn world_pos_xyz_for_entity(epoch: &EpochViewState, entity_id: u32) -> Option<[f64; 3]> {
    if entity_id == 0 {
        return None;
    }
    let curr = epoch.snapshots.load_curr();
    let row = curr
        .owner_scope
        .iter()
        .enumerate()
        .find(|&(idx, &eid)| {
            eid == entity_id
                && curr
                    .readiness
                    .get(idx)
                    .is_some_and(|r| !r.contains(alchemy_shared_sim::ReadinessMask::TOMBSTONE))
        })
        .map(|(idx, _)| idx)?;
    let xf = curr.world_transforms.get(row)?;
    let p = xf.position;
    (p[0].is_finite() && p[1].is_finite() && p[2].is_finite()).then_some(p)
}

/// World TRS (`pos`, `rot`, `scale`) on Curr for multiple live wire `entity_ids` in one snapshot pass (S14).
///
/// Preserves the caller's exact `entity_ids` order so the primary selection stays at index `0`
/// (determining the `GizmoSpace::Local` reference frame).
pub fn world_trs_for_entities(
    epoch: &EpochViewState,
    entity_ids: &[u32],
) -> Vec<crate::gizmo::GizmoTargetPose> {
    if entity_ids.is_empty() {
        return Vec::new();
    }
    let curr = epoch.snapshots.load_curr();
    let mut slots: Vec<Option<crate::gizmo::GizmoTargetPose>> = vec![None; entity_ids.len()];
    let mut remaining = entity_ids.len();
    for (idx, &eid) in curr.owner_scope.iter().enumerate() {
        if eid == 0 {
            continue;
        }
        let Some(pos) = entity_ids.iter().position(|&id| id == eid) else {
            continue;
        };
        if slots[pos].is_some() {
            continue;
        }
        if curr
            .readiness
            .get(idx)
            .is_none_or(|r| r.contains(alchemy_shared_sim::ReadinessMask::TOMBSTONE))
        {
            continue;
        }
        let Some(xf) = curr.world_transforms.get(idx) else {
            continue;
        };
        let p = xf.position;
        let q = xf.rotation;
        let s = xf.scale;
        if !p.iter().all(|v| v.is_finite())
            || !q.iter().all(|v| v.is_finite())
            || !s.iter().all(|v| v.is_finite() && *v > 0.0)
        {
            continue;
        }
        slots[pos] = Some(crate::gizmo::GizmoTargetPose {
            entity_id: eid,
            pos: p,
            rot: q,
            scale: s,
        });
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    slots.into_iter().flatten().collect()
}

fn multi_dup_label(count: usize) -> &'static str {
    const TABLE: [&str; 33] = [
        "Dup(0)", "Dup(1)", "Dup(2)", "Dup(3)", "Dup(4)", "Dup(5)", "Dup(6)", "Dup(7)", "Dup(8)",
        "Dup(9)", "Dup(10)", "Dup(11)", "Dup(12)", "Dup(13)", "Dup(14)", "Dup(15)", "Dup(16)",
        "Dup(17)", "Dup(18)", "Dup(19)", "Dup(20)", "Dup(21)", "Dup(22)", "Dup(23)", "Dup(24)",
        "Dup(25)", "Dup(26)", "Dup(27)", "Dup(28)", "Dup(29)", "Dup(30)", "Dup(31)", "Dup(32)",
    ];
    TABLE.get(count).copied().unwrap_or("Dup(32+)")
}

fn multi_del_label(count: usize) -> &'static str {
    const TABLE: [&str; 33] = [
        "Del(0)", "Del(1)", "Del(2)", "Del(3)", "Del(4)", "Del(5)", "Del(6)", "Del(7)", "Del(8)",
        "Del(9)", "Del(10)", "Del(11)", "Del(12)", "Del(13)", "Del(14)", "Del(15)", "Del(16)",
        "Del(17)", "Del(18)", "Del(19)", "Del(20)", "Del(21)", "Del(22)", "Del(23)", "Del(24)",
        "Del(25)", "Del(26)", "Del(27)", "Del(28)", "Del(29)", "Del(30)", "Del(31)", "Del(32)",
    ];
    TABLE.get(count).copied().unwrap_or("Del(32+)")
}

const ROW_H: f32 = 26.0;
const TITLE_H: f32 = 30.0;
const BAR_H: f32 = 26.0;
const TOOL_H: f32 = 28.0;
const FOOTER_H: f32 = 30.0;
/// Preferred content margin from board edge (px).
const PAD_MIN: f32 = 8.0;

/// Content pad ≥ shell inset so chrome/rows cannot sit outside shell fill if glow SCALE grows.
#[inline]
fn content_pad() -> f32 {
    PAD_MIN.max(super::glass::shell_board_inset_pad())
}

/// Resolve live dense row index for `entity_id` from Curr snapshot (S7).
pub fn row_id_for_entity(epoch: &EpochViewState, entity_id: u32) -> Option<u32> {
    let curr = epoch.snapshots.load_curr();
    curr.owner_scope
        .iter()
        .enumerate()
        .find(|&(idx, &eid)| {
            eid == entity_id
                && curr.readiness.get(idx).is_some_and(|m| {
                    !m.contains(alchemy_shared_sim::tape::ReadinessMask::TOMBSTONE)
                })
        })
        .map(|(idx, _)| idx as u32)
}

/// Clear Lens selection when the selected entity is no longer live in `frame.scene` (S7).
///
/// Returns `entity_id` of a dropped Inspector scrub so the caller can clear
/// [`crate::pending_local_ops::PendingLocalGate`].
pub fn scrub_selected_entity(state: &mut SpatialLensState, frame: &FrameViewPair) -> Option<u32> {
    if let Some(eid) = state.selected_entity_id {
        if !frame.scene.is_live(eid) {
            state.selected_entity_id = None;
            state.reset_transient_ui();
        }
    }
    let drop_scrub = state.scrub.as_ref().is_some_and(|s| {
        state.selected_entity_id != Some(s.entity_id) || !frame.scene.is_live(s.entity_id)
    });
    if drop_scrub {
        state.scrub.take().map(|s| s.entity_id)
    } else {
        None
    }
}

/// Place the Spatial Lens board `distance_m` in front of an arbitrary `(origin, forward)` ray,
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] (S10).
///
/// Device-agnostic entry point shared by Desktop (`desktop_look_ray`) and OpenXR (`head_pos`, `head_forward`).
pub fn place_in_front_of_ray(
    state: &mut SpatialLensState,
    origin: Vec3,
    forward: Vec3,
    distance_m: f32,
) {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    let yaw = fwd.x.atan2(-fwd.z);
    let pos = origin + fwd * distance_m.max(0.4);
    // Local −Z = look forward; local +Z faces the user (matches Dash `head_orient`).
    let rot = crate::world_hit::horizon_locked_orient(fwd, yaw);
    state.world_matrix = Mat4::from_rotation_translation(rot, pos);
    // Snap places the board at working distance — reset hysteresis (x0104).
    state.lod_level = 0;
}

/// Place the Spatial Lens board `distance_m` in front of `(eye, look)`,
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] —
/// same contract as Desktop Dash plates.
#[allow(dead_code)] // Retained for existing callers / unit tests; S10 uses `place_in_front_of_ray`.
pub fn place_in_front_of_eye(
    state: &mut SpatialLensState,
    eye: EntityPose,
    look: CameraLook,
    distance_m: f32,
) {
    let yaw = look.yaw;
    let pitch = look.pitch.clamp(-1.54, 1.54);
    let mut forward = Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    )
    .normalize_or_zero();
    if forward.length_squared() < 1e-8 {
        forward = Vec3::NEG_Z;
    }
    let eye_pos = Vec3::new(eye.x, eye.y, eye.z);
    let pos = eye_pos + forward * distance_m.max(0.4);
    // Local −Z = look forward; local +Z faces the user (matches Dash `head_orient`).
    let rot = crate::world_hit::horizon_locked_orient(forward, yaw);
    state.world_matrix = Mat4::from_rotation_translation(rot, pos);
    // Snap places the board at working distance — reset hysteresis (x0104).
    state.lod_level = 0;
}

#[inline]
fn layout_color(c: super::glass::GlassColor) -> LayoutColor {
    LayoutColor::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
fn label_scale(size_px: f32) -> f32 {
    (size_px / 12.0).max(1.0)
}

/// Entity title: custom Name (shared `Arc` → no per-frame string alloc) or `Entity` + id.
///
/// `id_binding` is the hit binding for the fallback id number (e.g. the hierarchy row binding);
/// the name label itself is always decorative (`binding_id = 0`).
#[allow(clippy::too_many_arguments)]
fn push_entity_label(
    view: &mut AdaptedViewBuilder<'_>,
    id_binding: u32,
    rect: [f32; 4],
    name: Option<&str>,
    entity_id: u32,
    color: LayoutColor,
    scale: f32,
) {
    let [x, y, w, h] = rect;
    match name.filter(|n| !n.is_empty()) {
        Some(n) => view.push_label_bound(
            0,
            LayoutRect::new(x, y, w, h),
            LabelText::Shared(Arc::from(n)),
            color,
            scale,
            Some(MSDF_ADVANCE_SCALE),
        ),
        None => {
            view.push_label_bound(
                0,
                LayoutRect::new(x, y, 44.0, h),
                LabelText::Static("Entity"),
                color,
                scale,
                Some(MSDF_ADVANCE_SCALE),
            );
            view.push_direct_number(
                id_binding,
                LayoutRect::new(x + 48.0, y, (w - 48.0).max(8.0), h),
                color,
                f64::from(entity_id),
                0,
            );
        }
    }
}

/// Build Personal Lens paint+hit in canvas y-down (Resonite-style 2-pane layout · S7 pure Lens).
///
/// Reads Hierarchy and Inspector state exclusively from the frozen [`FrameViewPair`]
/// (`Arc<SceneStore>`) + [`PendingEditOverlay`] + `state.draft`.
/// Returns how many hierarchy rows were emitted.
pub fn build_lens_view(
    out: &mut AdaptedLayout,
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
) -> usize {
    out.clear();
    if !state.visible {
        return 0;
    }

    let (row_start, row_count) = if state.hierarchy_root_open {
        let total = state.ensure_hierarchy_cache(frame).len();
        if total == 0 {
            state.hierarchy_scroll = 0;
            (0, 0)
        } else {
            let max_scroll = total.saturating_sub(1);
            if state.hierarchy_scroll > max_scroll {
                state.hierarchy_scroll = max_scroll;
            }
            let start = state.hierarchy_scroll;
            let count = (total - start).min(state.hierarchy_window);
            (start, count)
        }
    } else {
        (0, 0)
    };

    let border = SHELL_BORDER.packed();
    let pad = content_pad();
    let w = state.width_px;
    let h = state.height_px;
    let shell_active = state.hovered_binding != 0;

    let mut view = AdaptedViewBuilder::new(out);
    let shell = shell_rect_inset(w, h);
    view.push_rect_bound(
        0,
        LayoutRect::new(shell[0], shell[1], shell[2], shell[3]),
        layout_color(SHELL_FILL),
        Some(shell_payload(shell_active)),
        Some(border),
    );

    // --- Top title bar ---
    let title_y = pad;
    let (chrome_fill, chrome_border, lease_label) = match state.soft_lease {
        Some(SoftLeaseChrome { is_mine: true, .. }) => (CHROME_FILL, ACCENT.packed(), ACCENT),
        Some(SoftLeaseChrome { is_mine: false, .. }) => (CONTROL_DANGER, DANGER.packed(), DANGER),
        None => (CHROME_FILL, border, MUTED),
    };
    view.push_rect_bound(
        0,
        LayoutRect::new(pad, title_y, w - 2.0 * pad, TITLE_H),
        layout_color(chrome_fill),
        Some(control_payload()),
        Some(chrome_border),
    );
    view.push_label_bound(
        0,
        LayoutRect::new(pad + 10.0, title_y + 6.0, 200.0, 18.0),
        LabelText::Static("Scene Inspector"),
        layout_color(TEXT),
        label_scale(18.0),
        Some(MSDF_ADVANCE_SCALE),
    );
    if let Some(lease) = state.soft_lease {
        let lk_x = w - pad - 240.0;
        view.push_label_bound(
            0,
            LayoutRect::new(lk_x, title_y + 6.0, 28.0, 18.0),
            LabelText::Static("LK"),
            layout_color(lease_label),
            label_scale(18.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let holder_lo = (lease.holder_actor_id & 0xffff_ffff) as f64;
        view.push_direct_number(
            0,
            LayoutRect::new(lk_x + 30.0, title_y + 3.0, 160.0, 24.0),
            layout_color(lease_label),
            holder_lo,
            0,
        );
    }
    // Close panel `×` button on top-right.
    let close_x = w - pad - 26.0;
    let close_fill = if state.hovered_binding == INSPECT_ACTION_CLOSE_PANEL {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_CLOSE_PANEL,
        LayoutRect::new(close_x, title_y + 3.0, 22.0, 24.0),
        layout_color(close_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(close_x + 4.0, title_y + 8.0, 14.0, 14.0),
        "close",
        layout_color(TEXT),
    );

    // --- 2-pane geometry ---
    let pane_top = title_y + TITLE_H + 6.0;
    let pane_h = (h - pane_top - pad).max(60.0);
    let left_x = pad;
    let left_w = left_pane_width(w);
    let right_x = left_x + left_w + PANE_GAP;
    let right_w = (w - pad - right_x).max(160.0);

    // ================= LEFT PANE (Hierarchy) =================
    // Target bar (`None` / `Root` + `×` clear button)
    view.push_rect_bound(
        0,
        LayoutRect::new(left_x, pane_top, left_w, BAR_H),
        layout_color(FIELD_IDLE),
        Some(control_payload()),
        Some(border),
    );
    view.push_label_bound(
        0,
        LayoutRect::new(left_x + 8.0, pane_top + 5.0, left_w - 36.0, 16.0),
        LabelText::Static(if state.hierarchy_root_open {
            "Root"
        } else {
            "None"
        }),
        layout_color(if state.hierarchy_root_open {
            TEXT
        } else {
            MUTED
        }),
        label_scale(16.0),
        Some(MSDF_ADVANCE_SCALE),
    );
    let left_clear_x = left_x + left_w - 24.0;
    let left_clear_fill = if state.hovered_binding == INSPECT_ACTION_CLEAR_HIERARCHY {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_CLEAR_HIERARCHY,
        LayoutRect::new(left_clear_x, pane_top + 2.0, 22.0, BAR_H - 4.0),
        layout_color(left_clear_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(left_clear_x + 4.0, pane_top + 6.0, 14.0, 14.0),
        "close",
        layout_color(TEXT),
    );

    // Left pane card container (toolbar + hierarchy body)
    let left_card_y = pane_top + BAR_H + 4.0;
    let left_card_h = (pane_h - BAR_H - 4.0).max(40.0);
    view.push_rect_bound(
        0,
        LayoutRect::new(left_x, left_card_y, left_w, left_card_h),
        layout_color(CARD_FILL),
        Some(card_payload()),
        Some(border),
    );

    // Left toolbar: Create buttons (+E, +B, +S, +L · S13) + Home icon button (opens Root hierarchy)
    let home_w = 28.0;
    let home_x = left_x + left_w - home_w - 6.0;
    let home_y = left_card_y + 4.0;
    let create_buttons = [
        (INSPECT_ACTION_CREATE_EMPTY, "+E"),
        (INSPECT_ACTION_CREATE_BOX, "+B"),
        (INSPECT_ACTION_CREATE_SPHERE, "+S"),
        (INSPECT_ACTION_CREATE_LIGHT, "+L"),
    ];
    let mut cx = left_x + 6.0;
    let btn_w = 34.0;
    for (b_id, lbl) in create_buttons {
        if cx + btn_w + 4.0 > home_x {
            break;
        }
        let b_fill = if state.hovered_binding == b_id {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            b_id,
            LayoutRect::new(cx, home_y, btn_w, TOOL_H - 4.0),
            layout_color(b_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(cx + 6.0, home_y + 4.0, btn_w - 8.0, 14.0),
            LabelText::Static(lbl),
            layout_color(TEXT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        cx += btn_w + 4.0;
    }
    let home_fill = if state.hovered_binding == INSPECT_ACTION_OPEN_ROOT {
        CONTROL_HOT
    } else if state.hierarchy_root_open {
        ROW_SELECT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_OPEN_ROOT,
        LayoutRect::new(home_x, home_y, home_w, TOOL_H - 4.0),
        layout_color(home_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(home_x + 6.0, home_y + 4.0, 16.0, 16.0),
        "home",
        layout_color(TEXT),
    );

    // Left body (clipped)
    let left_body_y = left_card_y + TOOL_H + 2.0;
    let left_body_h = (left_card_h - TOOL_H - 6.0).max(0.0);
    if state.hierarchy_root_open && left_body_h > 0.0 {
        let clip = LayoutRect::new(left_x + 2.0, left_body_y, left_w - 4.0, left_body_h);
        view.with_clip(clip, |view| {
            let mut y = left_body_y + 2.0;
            // Root header line (clickable drop target when reparent_pending_child is active · S13)
            if state.reparent_pending_child.is_some() {
                let root_fill = if state.hovered_binding == INSPECT_ACTION_REPARENT_ROOT {
                    CONTROL_HOT
                } else {
                    ROW_SELECT
                };
                view.push_rect_bound(
                    INSPECT_ACTION_REPARENT_ROOT,
                    LayoutRect::new(left_x + 6.0, y, left_w - 12.0, ROW_H - 2.0),
                    layout_color(root_fill),
                    Some(control_payload()),
                    Some(ACCENT.packed()),
                );
            }
            view.push_label_bound(
                INSPECT_ACTION_REPARENT_ROOT,
                LayoutRect::new(left_x + 10.0, y + 4.0, left_w - 20.0, 16.0),
                LabelText::Static(if state.reparent_pending_child.is_some() {
                    "* Root (Drop)"
                } else {
                    "* Root"
                }),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            y += ROW_H;

            for (offset, row) in state.hierarchy_cache[row_start..row_start + row_count]
                .iter()
                .enumerate()
            {
                if y + ROW_H > left_body_y + left_body_h {
                    break;
                }
                let vis_idx = (row_start + offset) as u32;
                let binding = hierarchy_binding(vis_idx);
                let indent = left_x + 12.0 + (row.depth as f32) * 12.0;
                let fill = if state.is_entity_selected(row.entity_id) {
                    ROW_SELECT
                } else if state.hovered_binding == binding {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                };
                let row_w = (left_x + left_w - indent - 6.0).max(20.0);
                view.push_rect_bound(
                    binding,
                    LayoutRect::new(indent, y, row_w, ROW_H - 2.0),
                    layout_color(fill),
                    Some(control_payload()),
                    Some(border),
                );
                let name =
                    resolve_node_name(&frame.scene, pending, state.draft.as_ref(), row.entity_id);
                push_entity_label(
                    view,
                    binding,
                    [indent + 8.0, y + 5.0, (row_w - 14.0).max(8.0), 16.0],
                    name,
                    row.entity_id,
                    layout_color(TEXT),
                    label_scale(15.0),
                );
                y += ROW_H;
            }
        });
    }

    // ================= RIGHT PANE (Inspector) =================
    let selected_entity = state
        .selected_entity_id
        .filter(|&eid| frame.scene.is_live(eid));
    // Right target bar (`None` / selected entity + `×` clear selection)
    view.push_rect_bound(
        0,
        LayoutRect::new(right_x, pane_top, right_w, BAR_H),
        layout_color(FIELD_IDLE),
        Some(control_payload()),
        Some(border),
    );
    match selected_entity {
        Some(eid) => {
            let name = resolve_node_name(&frame.scene, pending, state.draft.as_ref(), eid);
            push_entity_label(
                &mut view,
                0,
                [right_x + 8.0, pane_top + 5.0, right_w - 36.0, 16.0],
                name,
                eid,
                layout_color(TEXT),
                label_scale(16.0),
            );
        }
        None => view.push_label_bound(
            0,
            LayoutRect::new(right_x + 8.0, pane_top + 5.0, right_w - 36.0, 16.0),
            LabelText::Static("None"),
            layout_color(MUTED),
            label_scale(16.0),
            Some(MSDF_ADVANCE_SCALE),
        ),
    }
    let right_clear_x = right_x + right_w - 24.0;
    let right_clear_fill = if state.hovered_binding == INSPECT_ACTION_CLEAR_SELECTION {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_CLEAR_SELECTION,
        LayoutRect::new(right_clear_x, pane_top + 2.0, 22.0, BAR_H - 4.0),
        layout_color(right_clear_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(right_clear_x + 4.0, pane_top + 6.0, 14.0, 14.0),
        "close",
        layout_color(TEXT),
    );

    // Right pane card container
    let right_card_y = pane_top + BAR_H + 4.0;
    let right_card_h = (pane_h - BAR_H - 4.0).max(40.0);
    view.push_rect_bound(
        0,
        LayoutRect::new(right_x, right_card_y, right_w, right_card_h),
        layout_color(CARD_FILL),
        Some(card_payload()),
        Some(border),
    );

    // Right toolbar row 1: Reparent / Save Prefab (or Multi Dup) / Delete (or Multi Del) (S13 / S14)
    let right_tool_y = right_card_y + 4.0;
    let selected_count = state
        .all_selected_entity_ids()
        .into_iter()
        .filter(|&id| frame.scene.is_live(id))
        .count();
    let multi_active = selected_count > 1;
    if selected_entity.is_some() {
        let gap = 4.0;
        let avail_w = (right_w - 12.0 - 2.0 * gap).max(60.0);
        let bw = avail_w / 3.0;
        let rep_active = state.reparent_pending_child == selected_entity;
        let dup_label = if multi_active {
            LabelText::Static(multi_dup_label(selected_count))
        } else {
            LabelText::Static("Save Prefab")
        };
        let del_label = if multi_active {
            LabelText::Static(multi_del_label(selected_count))
        } else {
            LabelText::Static("Delete")
        };
        let mid_binding = if multi_active {
            INSPECT_ACTION_MULTI_DUPLICATE
        } else {
            INSPECT_ACTION_SAVE_PREFAB
        };
        let del_binding = if multi_active {
            INSPECT_ACTION_MULTI_DELETE
        } else {
            INSPECT_ACTION_DELETE_NODE
        };
        let tool_btns = [
            (
                INSPECT_ACTION_REPARENT_MODE,
                if rep_active {
                    LabelText::Static("Pick Parent")
                } else {
                    LabelText::Static("Reparent")
                },
                if rep_active {
                    ROW_SELECT
                } else if state.hovered_binding == INSPECT_ACTION_REPARENT_MODE {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                },
            ),
            (
                mid_binding,
                dup_label,
                if state.hovered_binding == mid_binding {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                },
            ),
            (
                del_binding,
                del_label,
                if state.hovered_binding == del_binding {
                    CONTROL_DANGER
                } else {
                    CONTROL_IDLE
                },
            ),
        ];
        for (idx, (b_id, lbl, fill)) in tool_btns.into_iter().enumerate() {
            let bx = right_x + 6.0 + (idx as f32) * (bw + gap);
            view.push_rect_bound(
                b_id,
                LayoutRect::new(bx, right_tool_y, bw, TOOL_H - 4.0),
                layout_color(fill),
                Some(control_payload()),
                Some(if idx == 2 { DANGER.packed() } else { border }),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 6.0, right_tool_y + 4.0, (bw - 10.0).max(8.0), 14.0),
                lbl,
                layout_color(TEXT),
                label_scale(13.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }

        // Right toolbar row 2: 3D Gizmo (Move/Rot/Scale) + World/Local + Snap + Multi (S14)
        let gizmo_tool_y = right_tool_y + TOOL_H;
        let g_gap = 3.0;
        let g_avail_w = (right_w - 12.0 - 5.0 * g_gap).max(120.0);
        let g_bw = g_avail_w / 6.0;
        let snap_lbl = LabelText::Static(state.gizmo_snap.badge_label(state.gizmo_mode));
        let gizmo_btns = [
            (
                INSPECT_ACTION_GIZMO_TRANSLATE,
                LabelText::Static(crate::gizmo::GizmoMode::Translate.label()),
                state.gizmo_mode == crate::gizmo::GizmoMode::Translate,
            ),
            (
                INSPECT_ACTION_GIZMO_ROTATE,
                LabelText::Static(crate::gizmo::GizmoMode::Rotate.label()),
                state.gizmo_mode == crate::gizmo::GizmoMode::Rotate,
            ),
            (
                INSPECT_ACTION_GIZMO_SCALE,
                LabelText::Static(crate::gizmo::GizmoMode::Scale.label()),
                state.gizmo_mode == crate::gizmo::GizmoMode::Scale,
            ),
            (
                INSPECT_ACTION_GIZMO_SPACE,
                LabelText::Static(state.gizmo_space.label()),
                state.gizmo_space == crate::gizmo::GizmoSpace::Local,
            ),
            (
                INSPECT_ACTION_GIZMO_SNAP,
                snap_lbl,
                match state.gizmo_mode {
                    crate::gizmo::GizmoMode::Translate => state.gizmo_snap.grid_step_m > 0.0,
                    crate::gizmo::GizmoMode::Rotate => state.gizmo_snap.angle_step_deg > 0.0,
                    crate::gizmo::GizmoMode::Scale => state.gizmo_snap.scale_step > 0.0,
                },
            ),
            (
                INSPECT_ACTION_MULTI_SELECT_TOGGLE,
                if state.multi_select_mode {
                    LabelText::Static("Multi*")
                } else {
                    LabelText::Static("Multi")
                },
                state.multi_select_mode,
            ),
        ];
        for (idx, (b_id, lbl, active)) in gizmo_btns.into_iter().enumerate() {
            let bx = right_x + 6.0 + (idx as f32) * (g_bw + g_gap);
            let fill = if active {
                ROW_SELECT
            } else if state.hovered_binding == b_id {
                CONTROL_HOT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                b_id,
                LayoutRect::new(bx, gizmo_tool_y, g_bw, TOOL_H - 4.0),
                layout_color(fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 3.0, gizmo_tool_y + 4.0, (g_bw - 6.0).max(8.0), 14.0),
                lbl,
                layout_color(TEXT),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
    }

    // Right body (above footer)
    let footer_y = right_card_y + right_card_h - FOOTER_H - 4.0;
    let right_body_y = right_card_y
        + if selected_entity.is_some() {
            TOOL_H * 2.0 + 4.0
        } else {
            4.0
        };
    let right_body_h = (footer_y - right_body_y - 4.0).max(0.0);

    // Clamp with last frame's content height before painting, so an overshoot never shows a
    // blank pane for a frame; the measured height below refreshes the bound for the next frame.
    state.inspector_scroll = state.inspector_scroll.clamp(
        0.0,
        inspector_max_scroll(state.inspector_content_h, right_body_h),
    );

    let mut inspector_content_h = 0.0_f32;
    if let Some(eid) = selected_entity {
        let pos_draft = state.scrub.as_ref().filter(|s| s.entity_id == eid);
        let clip = LayoutRect::new(right_x + 2.0, right_body_y, right_w - 4.0, right_body_h);
        view.with_clip(clip, |view| {
            inspector_content_h = push_inspector_fields(
                view,
                frame,
                pending,
                epoch,
                eid,
                right_x,
                right_body_y,
                right_body_y + right_body_h,
                right_w,
                state.inspector_scroll,
                state.hovered_binding,
                state.name_editing,
                pos_draft,
                state.draft.as_ref(),
                &state.collapsed_components,
                state.ref_bind_pending,
            );
        });
    }
    state.inspector_content_h = inspector_content_h;
    state.inspector_scroll = state
        .inspector_scroll
        .clamp(0.0, inspector_max_scroll(inspector_content_h, right_body_h));

    // Attach Component popup menu (above footer)
    if state.attach_menu_open && selected_entity.is_some() {
        let menu_h = 92.0;
        let menu_w = 220.0_f32.min(right_w - 16.0);
        let menu_x = right_x + 8.0;
        let menu_y = (footer_y - menu_h - 4.0).max(right_body_y);
        view.push_rect_bound(
            INSPECT_ACTION_ATTACH_MENU_BG,
            LayoutRect::new(menu_x, menu_y, menu_w, menu_h),
            layout_color(CHROME_FILL),
            Some(card_payload()),
            Some(ACCENT.packed()),
        );
        let items = [
            (INSPECT_ACTION_ATTACH_MATERIAL, "+ Material"),
            (INSPECT_ACTION_ATTACH_LIGHT, "+ Light"),
            (INSPECT_ACTION_ATTACH_LOGIC, "+ Logic"),
        ];
        for (i, (binding, label)) in items.iter().enumerate() {
            let iy = menu_y + 4.0 + (i as f32) * 28.0;
            let fill = if state.hovered_binding == *binding {
                CONTROL_HOT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                *binding,
                LayoutRect::new(menu_x + 4.0, iy, menu_w - 8.0, 24.0),
                layout_color(fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(menu_x + 12.0, iy + 4.0, menu_w - 24.0, 16.0),
                LabelText::Static(label),
                layout_color(TEXT),
                label_scale(15.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
    }

    // Right footer: `+ Attach Component` button
    let attach_fill = if selected_entity.is_none() {
        FIELD_IDLE
    } else if state.hovered_binding == INSPECT_ACTION_TOGGLE_ATTACH_MENU || state.attach_menu_open {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_TOGGLE_ATTACH_MENU,
        LayoutRect::new(right_x + 6.0, footer_y, right_w - 12.0, FOOTER_H),
        layout_color(attach_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_label_bound(
        0,
        LayoutRect::new(right_x + 16.0, footer_y + 7.0, right_w - 32.0, 16.0),
        LabelText::Static("+ Attach Component"),
        layout_color(if selected_entity.is_some() {
            TEXT
        } else {
            MUTED
        }),
        label_scale(15.0),
        Some(MSDF_ADVANCE_SCALE),
    );

    row_count
}

#[allow(clippy::too_many_arguments)]
fn push_inspector_fields(
    view: &mut AdaptedViewBuilder<'_>,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    entity_id: u32,
    pane_x: f32,
    clip_top: f32,
    clip_bottom: f32,
    pane_w: f32,
    scroll_y: f32,
    hovered_binding: u32,
    name_editing: bool,
    pos_draft: Option<&InspectorScrub>,
    draft: Option<&InspectorDraft>,
    collapsed_components: &HashSet<u64>,
    ref_bind_pending: Option<RefBindPending>,
) -> f32 {
    if !frame.scene.is_live(entity_id) {
        return 0.0;
    }
    let (mut px, mut py, mut pz) = row_id_for_entity(epoch, entity_id)
        .and_then(|row_id| {
            let curr = epoch.snapshots.load_curr();
            curr.world_transforms
                .get(row_id as usize)
                .map(|xf| (xf.position[0], xf.position[1], xf.position[2]))
        })
        .unwrap_or((0.0, 0.0, 0.0));
    if let Some(s) = pos_draft {
        // Dirty axes: absolute draft; clean axes keep Curr (physics drift · x00f4).
        if s.dirty[0] {
            px = s.draft_xyz[0];
        }
        if s.dirty[1] {
            py = s.draft_xyz[1];
        }
        if s.dirty[2] {
            pz = s.draft_xyz[2];
        }
    }

    let pad = 8.0;
    let border = SHELL_BORDER.packed();
    let label_x = pane_x + pad;
    let field_x = label_x + DEFAULT_LABEL_W + 6.0;
    let field_w = (pane_x + pane_w - pad - field_x).max(40.0);
    let mut y = clip_top + 4.0 - scroll_y;

    // 1. Name row (editable via desktop keyboard when focused)
    if y + ROW_H > clip_top && y < clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(label_x, y + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Static("Name"),
            layout_color(TEXT),
            label_scale(ROW_H - 8.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let name_fill = if name_editing {
            FIELD_FOCUS
        } else if hovered_binding == INSPECT_FIELD_NAME {
            CONTROL_HOT
        } else {
            FIELD_IDLE
        };
        let name_border = if name_editing {
            ACCENT.packed()
        } else {
            border
        };
        view.push_rect_bound(
            INSPECT_FIELD_NAME,
            LayoutRect::new(field_x, y + 2.0, field_w, ROW_H - 4.0),
            layout_color(name_fill),
            Some(control_payload()),
            Some(name_border),
        );
        let name = resolve_node_name(&frame.scene, pending, draft, entity_id);
        // While typing into an empty Name, hide the "Entity <id>" placeholder so the caret sits
        // at the start of an empty field instead of overlapping the placeholder glyphs.
        let hide_placeholder = name_editing && name.is_none_or(|n| n.is_empty());
        if !hide_placeholder {
            push_entity_label(
                view,
                0,
                [
                    field_x + 6.0,
                    y + 5.0,
                    (field_w - 12.0).max(8.0),
                    ROW_H - 10.0,
                ],
                name,
                entity_id,
                layout_color(TEXT),
                label_scale(ROW_H - 8.0),
            );
        }
        if name_editing {
            // Caret: thin accent bar after the typed text (width measured, no string concat).
            let typed_w = name.filter(|n| !n.is_empty()).map_or(0.0, |n| {
                measure_ascii_width(n, label_scale(ROW_H - 8.0) * 12.0, MSDF_ADVANCE_SCALE)
            });
            let caret_x = (field_x + 6.0 + typed_w).min(field_x + field_w - 4.0);
            view.push_rect_bound(
                0,
                LayoutRect::new(caret_x, y + 5.0, 2.0, ROW_H - 10.0),
                layout_color(ACCENT),
                None,
                None,
            );
        }
    }
    y += ROW_H;

    // 2. Active + Position / Rotation / Scale (live world_transforms + active scalar draft · S13)
    let active = resolve_node_active(&frame.scene, pending, entity_id);
    let (mut rot, mut scale) = row_id_for_entity(epoch, entity_id)
        .and_then(|row_id| {
            let curr = epoch.snapshots.load_curr();
            curr.world_transforms.get(row_id as usize).map(|xf| {
                (
                    quat_to_euler_deg(xf.rotation),
                    [xf.scale[0] as f64, xf.scale[1] as f64, xf.scale[2] as f64],
                )
            })
        })
        .unwrap_or(([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]));
    if let Some(InspectorDraft::Scalar {
        entity_id: d_eid,
        component_id: None,
        field_id,
        sub_slot,
        current_value,
        ..
    }) = draft
    {
        if *d_eid == entity_id {
            if *field_id == alchemy_protocol::edit_field_id::ROT_QUAT {
                if let Some(slot) = rot.get_mut(*sub_slot as usize) {
                    *slot = *current_value as f64;
                }
            } else if let Some(axis) = alchemy_protocol::scale_field_axis(*field_id) {
                if let Some(slot) = scale.get_mut(axis) {
                    *slot = *current_value as f64;
                }
            }
        }
    }

    let slot_rows = [
        PropertyRow {
            desc: &SLOT_ACTIVE_DESC,
            value: PropertyValue::Bool(active),
        },
        PropertyRow {
            desc: &TRANSFORM_POS_DESC,
            value: PropertyValue::Vec3([px, py, pz]),
        },
        PropertyRow {
            desc: &TRANSFORM_ROT_DESC,
            value: PropertyValue::Vec3(rot),
        },
        PropertyRow {
            desc: &TRANSFORM_SCALE_DESC,
            value: PropertyValue::Vec3(scale),
        },
    ];
    let base_metrics = SchemaLayoutMetrics {
        origin_x: pane_x,
        start_y: y,
        clip_top,
        clip_bottom,
        width_px: pane_w,
        label_w: DEFAULT_LABEL_W,
        pad,
        row_h: ROW_H,
        text_color: layout_color(TEXT),
        row_fill: layout_color(FIELD_IDLE),
        hot_fill: layout_color(CONTROL_HOT),
        hovered_binding,
        label_scale: label_scale(ROW_H - 8.0),
        advance_scale: MSDF_ADVANCE_SCALE,
    };
    y = emit_schema_rows(view, &slot_rows, base_metrics) + 8.0;

    // 3. Components header
    if y + 20.0 > clip_top && y < clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(label_x, y + 2.0, pane_w - 2.0 * pad, 16.0),
            LabelText::Static("Components:"),
            layout_color(MUTED),
            label_scale(15.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    y += 22.0;

    // 4. Attached component cards from frozen SceneStore (S7)
    let pick_comp_mode = ref_bind_pending.is_some_and(|p| p.is_component_ref);
    for (ci, comp) in frame.scene.entity_components(entity_id).enumerate() {
        let collapsed = collapsed_components.contains(&comp.id);
        let toggle_b = comp_toggle_binding(ci);
        let remove_b = comp_remove_binding(ci);
        let pick_b = comp_pick_ref_binding(ci);
        // Component header bar
        if y + ROW_H > clip_top && y < clip_bottom {
            let hdr_fill = if hovered_binding == toggle_b {
                CONTROL_HOT
            } else {
                CHROME_FILL
            };
            let right_btns_w = if pick_comp_mode { 72.0 } else { 26.0 };
            view.push_rect_bound(
                toggle_b,
                LayoutRect::new(
                    label_x,
                    y,
                    (pane_w - 2.0 * pad - right_btns_w).max(40.0),
                    ROW_H - 2.0,
                ),
                layout_color(hdr_fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_icon_bound(
                0,
                LayoutRect::new(label_x + 6.0, y + 5.0, 14.0, 14.0),
                if collapsed {
                    "chevron_right"
                } else {
                    "chevron_down"
                },
                layout_color(ACCENT),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(
                    label_x + 24.0,
                    y + 5.0,
                    (pane_w - 80.0 - if pick_comp_mode { 46.0 } else { 0.0 }).max(24.0),
                    16.0,
                ),
                LabelText::Static(component_kind_title(comp.kind)),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            if pick_comp_mode {
                let pick_x = pane_x + pane_w - pad - 68.0;
                let pick_fill = if hovered_binding == pick_b {
                    CONTROL_HOT
                } else {
                    ROW_SELECT
                };
                view.push_rect_bound(
                    pick_b,
                    LayoutRect::new(pick_x, y, 42.0, ROW_H - 2.0),
                    layout_color(pick_fill),
                    Some(control_payload()),
                    Some(ACCENT.packed()),
                );
                view.push_label_bound(
                    0,
                    LayoutRect::new(pick_x + 5.0, y + 5.0, 32.0, 14.0),
                    LabelText::Static("Pick"),
                    layout_color(TEXT),
                    label_scale(13.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
            }
            let rm_x = pane_x + pane_w - pad - 22.0;
            let rm_fill = if hovered_binding == remove_b {
                CONTROL_DANGER
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                remove_b,
                LayoutRect::new(rm_x, y, 22.0, ROW_H - 2.0),
                layout_color(rm_fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_icon_bound(
                0,
                LayoutRect::new(rm_x + 4.0, y + 5.0, 14.0, 14.0),
                "close",
                layout_color(DANGER),
            );
        }
        y += ROW_H;

        if !collapsed {
            let spec = ComponentSpec::lookup(comp.kind);
            let mut m = base_metrics;
            m.start_y = y;
            for (fi, field) in spec.fields.iter().enumerate() {
                let binding = comp_field_binding(ci as u16, fi as u16, COMP_FIELD_SUB_PRIMARY);
                let resolved = resolve_component_field(
                    &frame.scene,
                    pending,
                    draft,
                    entity_id,
                    comp.id,
                    field,
                );
                match field.kind {
                    FieldValueKind::EntityRef | FieldValueKind::ComponentRef => {
                        let ry = m.start_y;
                        let is_comp_ref = matches!(field.kind, FieldValueKind::ComponentRef);
                        let is_pending_this = ref_bind_pending.is_some_and(|p| {
                            p.owner_entity_id == entity_id
                                && p.component_id == comp.id
                                && p.field_id == field.field_id
                        });
                        if ry + ROW_H > clip_top && ry < clip_bottom {
                            let clear_b =
                                comp_field_binding(ci as u16, fi as u16, COMP_FIELD_SUB_CLEAR);
                            view.push_label_bound(
                                0,
                                LayoutRect::new(label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
                                LabelText::Static(field.label),
                                layout_color(TEXT),
                                label_scale(14.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                            let clr_w = 34.0;
                            let gap = 4.0;
                            let bind_w = (field_w - clr_w - gap).max(40.0);
                            let bind_fill = if is_pending_this {
                                ROW_SELECT
                            } else if hovered_binding == binding {
                                CONTROL_HOT
                            } else {
                                FIELD_IDLE
                            };
                            let bind_border = if is_pending_this {
                                ACCENT.packed()
                            } else {
                                border
                            };
                            view.push_rect_bound(
                                binding,
                                LayoutRect::new(field_x, ry + 1.0, bind_w, ROW_H - 4.0),
                                layout_color(bind_fill),
                                Some(control_payload()),
                                Some(bind_border),
                            );
                            let val_color =
                                layout_color(if is_pending_this { ACCENT } else { TEXT });
                            let val_rect = LayoutRect::new(
                                field_x + 6.0,
                                ry + 5.0,
                                (bind_w - 10.0).max(8.0),
                                14.0,
                            );
                            if is_pending_this {
                                view.push_label_bound(
                                    0,
                                    val_rect,
                                    LabelText::Static("Pick..."),
                                    val_color,
                                    label_scale(13.0),
                                    Some(MSDF_ADVANCE_SCALE),
                                );
                            } else if is_comp_ref {
                                match resolved {
                                    PropValue::ComponentRef(cid) if cid != 0 => {
                                        view.push_label_bound(
                                            0,
                                            LayoutRect::new(field_x + 6.0, ry + 5.0, 20.0, 14.0),
                                            LabelText::Static("C#"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                        // Note: component IDs are monotonic sequential (< 2^53) in S5..S15;
                                        // switch to native u64 direct-number formatting if hash-derived IDs are introduced.
                                        view.push_direct_number(
                                            0,
                                            LayoutRect::new(
                                                field_x + 26.0,
                                                ry + 5.0,
                                                (bind_w - 30.0).max(8.0),
                                                14.0,
                                            ),
                                            val_color,
                                            cid as f64,
                                            0,
                                        );
                                    }
                                    _ => {
                                        view.push_label_bound(
                                            0,
                                            val_rect,
                                            LabelText::Static("None (Bind)"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                    }
                                }
                            } else {
                                match resolved {
                                    PropValue::EntityRef(id) if id != 0 => {
                                        view.push_label_bound(
                                            0,
                                            LayoutRect::new(field_x + 6.0, ry + 5.0, 12.0, 14.0),
                                            LabelText::Static("#"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                        view.push_direct_number(
                                            0,
                                            LayoutRect::new(
                                                field_x + 18.0,
                                                ry + 5.0,
                                                (bind_w - 22.0).max(8.0),
                                                14.0,
                                            ),
                                            val_color,
                                            f64::from(id),
                                            0,
                                        );
                                    }
                                    _ => {
                                        view.push_label_bound(
                                            0,
                                            val_rect,
                                            LabelText::Static("None (Bind)"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                    }
                                }
                            }
                            let clr_x = field_x + bind_w + gap;
                            let clr_fill = if hovered_binding == clear_b {
                                CONTROL_DANGER
                            } else {
                                CONTROL_IDLE
                            };
                            view.push_rect_bound(
                                clear_b,
                                LayoutRect::new(clr_x, ry + 1.0, clr_w, ROW_H - 4.0),
                                layout_color(clr_fill),
                                Some(control_payload()),
                                Some(border),
                            );
                            view.push_label_bound(
                                0,
                                LayoutRect::new(clr_x + 5.0, ry + 5.0, clr_w - 8.0, 14.0),
                                LabelText::Static("Clr"),
                                layout_color(MUTED),
                                label_scale(13.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                        }
                        m.start_y = ry + ROW_H;
                    }
                    FieldValueKind::TriggerPulse => {
                        let ry = m.start_y;
                        if ry + ROW_H > clip_top && ry < clip_bottom {
                            view.push_label_bound(
                                0,
                                LayoutRect::new(label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
                                LabelText::Static(field.label),
                                layout_color(TEXT),
                                label_scale(14.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                            let btn_fill = if hovered_binding == binding {
                                CONTROL_HOT
                            } else {
                                CONTROL_IDLE
                            };
                            view.push_rect_bound(
                                binding,
                                LayoutRect::new(field_x, ry + 1.0, field_w, ROW_H - 4.0),
                                layout_color(btn_fill),
                                Some(control_payload()),
                                Some(ACCENT.packed()),
                            );
                            view.push_label_bound(
                                0,
                                LayoutRect::new(
                                    field_x + 8.0,
                                    ry + 5.0,
                                    (field_w - 12.0).max(8.0),
                                    14.0,
                                ),
                                LabelText::Static("Fire Pulse"),
                                layout_color(ACCENT),
                                label_scale(13.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                        }
                        m.start_y = ry + ROW_H;
                    }
                    _ => {
                        let Some((desc, value)) =
                            field_spec_to_property_row(field, binding, &resolved)
                        else {
                            continue;
                        };
                        let row = [PropertyRow { desc: &desc, value }];
                        m.start_y = emit_schema_rows(view, &row, m);
                    }
                }
            }
            y = m.start_y + 4.0;
        }
    }
    // Content height independent of scroll (used for the scroll upper bound).
    y - (clip_top + 4.0 - scroll_y)
}

fn field_spec_to_property_row(
    spec: &'static FieldSpec,
    binding_id: u32,
    value: &PropValue,
) -> Option<(PropertyDescriptor, PropertyValue)> {
    match spec.kind {
        FieldValueKind::F32Range { min, max } => {
            let v = match *value {
                PropValue::F32(f) => f as f64,
                _ => 0.0,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: min as f64,
                        max: max as f64,
                        decimals: 2,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::F32Positive => {
            let v = match *value {
                PropValue::F32(f) => f as f64,
                _ => 0.5,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: 0.5,
                        max: 100.0,
                        decimals: 2,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::U32Enum { labels } => {
            let idx = match *value {
                PropValue::U32(u) => u as usize,
                _ => 0,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Enum { variants: labels },
                    edit_field_ids: &[],
                },
                PropertyValue::Enum(idx),
            ))
        }
        _ => None,
    }
}

/// Pack Hierarchy window + optional Inspector into prims (panel 0) using a frozen [`FrameViewPair`] (S7).
///
/// Thin wrapper: [`build_lens_view`] → [`pack_paint_to_gpu`] (x0103).
/// Returns how many hierarchy rows were emitted (for scroll UX).
pub fn pack_personal_lens_with_frame(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) -> usize {
    pack_personal_lens_with_frame_tier2(state, frame, pending, epoch, out_headers, out_prims, None)
}

/// Same as [`pack_personal_lens_with_frame`], additionally routing non-ASCII labels (e.g. CJK
/// entity names) through the Tier-2 dynamic atlas when provided (S24).
pub fn pack_personal_lens_with_frame_tier2(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
    tier2: Option<(
        &mut alchemy_ui_text::Tier2Atlas,
        crate::spatial_lens::Tier2GpuSlot,
    )>,
) -> usize {
    out_headers.clear();
    out_prims.clear();
    if !state.visible {
        return 0;
    }

    // Take view only while building (overlaps `&mut state`). Restore before pack so a
    // pack panic does not drop the reused scratch buffers.
    let mut view = std::mem::take(&mut state.pack_view);
    let row_count = build_lens_view(&mut view, state, frame, pending, epoch);
    state.pack_view = view;
    pack_paint_to_gpu(
        &state.pack_view,
        state.width_px,
        state.height_px,
        0,
        out_prims,
        &mut state.pack_spans,
        tier2,
    );

    out_headers.push(GpuPanelHeader {
        world_matrix: state.world_matrix.to_cols_array_2d(),
        dimensions: [
            state.width_px,
            state.height_px,
            state.width_m,
            state.height_m,
        ],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: state.lod_level,
        _pad: 0,
    });
    row_count
}

/// Demo prims for Uber-SDF pipeline tests (no Epoch). Keeps direct GpuUiPrim path.
#[cfg_attr(not(test), allow(dead_code))]
pub fn pack_demo_panel(
    tick: f64,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) {
    out_headers.clear();
    out_prims.clear();
    let w = 320.0_f32;
    let h = 180.0_f32;
    let clip = [0.0, 0.0, w, h];
    let shell = shell_rect_inset(w, h);
    out_prims.push(GpuUiPrim {
        rect: shell,
        clip_rect: clip,
        payload: shell_payload(true),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
        color_rgba: SHELL_FILL.packed(),
        border_rgba: SHELL_BORDER.packed(),
        binding_id: 0,
    });
    push_ascii_glyphs(
        out_prims,
        AsciiGlyphBlit {
            panel: 0,
            origin_x: 24.0,
            origin_y: 36.0,
            size_px: 28.0,
            tracking: MSDF_ADVANCE_SCALE,
            clip,
            color_rgba: TEXT.packed(),
            binding_id: 0,
            text: "MSDF",
            flags_override: None,
        },
    );
    out_prims.push(GpuUiPrim {
        rect: [24.0, 80.0, 200.0, 36.0],
        clip_rect: clip,
        payload: pack_direct_number(tick, 3),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::DirectNumber, 0),
        color_rgba: TEXT.packed(),
        border_rgba: pack_rgba8(0, 0, 0, 0),
        binding_id: 1,
    });
    let m = Mat4::from_translation(Vec3::new(0.0, 1.4, -1.5));
    out_headers.push(GpuPanelHeader {
        world_matrix: m.to_cols_array_2d(),
        dimensions: [w, h, 0.64, 0.36],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: 0,
        _pad: 0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epoch_view::sync_topology_flat_roots;
    use crate::lighting::FrameLightsPacker;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::tape::{EpochSheet, WorldTransformf64};
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore};

    fn epoch_with_one_row() -> EpochViewState {
        let state = EpochViewState::new();
        {
            let mut live = EpochSheet::with_capacity(2);
            let a = live.alloc_row();
            live.owner_scope[a.row_id as usize] = 42;
            live.set_transform(a.row_id, WorldTransformf64::identity_at([1.25, 2.5, -3.0]))
                .unwrap();
            state
                .snapshots
                .publish_arcs(Arc::new(live.clone()), Arc::new(live), 1);
        }
        sync_topology_flat_roots(&state);
        state
    }

    fn frame_with_entity(entity_id: u32) -> FrameViewPair {
        let mut store = SceneStore::new();
        assert!(store.seed_node(entity_id, None));
        FrameViewPair::new(None, Arc::new(store))
    }

    #[test]
    fn initial_state_is_blank_until_home_clicked_and_clear_resets() {
        let epoch = epoch_with_one_row();
        let frame = frame_with_entity(42);
        let pending = PendingEditOverlay::default();
        let mut state = SpatialLensState {
            visible: true,
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();

        // Initially blank: no hierarchy rows, no selected object fields.
        let n0 = pack_personal_lens_with_frame(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
        assert_eq!(n0, 0);
        assert!(!prims.iter().any(|p| p.binding_id == hierarchy_binding(0)));
        assert!(!prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));

        // Open Root -> hierarchy row 0 appears.
        let (consumed, act) =
            state.handle_click_with_frame(INSPECT_ACTION_OPEN_ROOT, &frame, &pending, &epoch);
        assert!(consumed && act.is_none());
        let n1 = pack_personal_lens_with_frame(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
        assert_eq!(n1, 1);
        assert!(prims.iter().any(|p| p.binding_id == hierarchy_binding(0)));

        // Select hierarchy row 0 -> selected_entity_id = Some(42).
        let (consumed, act) =
            state.handle_click_with_frame(hierarchy_binding(0), &frame, &pending, &epoch);
        assert!(consumed && act.is_none());
        assert_eq!(state.selected_entity_id, Some(42));
        pack_personal_lens_with_frame(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));

        // Clear hierarchy resets selection and closes root.
        let (consumed, _) =
            state.handle_click_with_frame(INSPECT_ACTION_CLEAR_HIERARCHY, &frame, &pending, &epoch);
        assert!(consumed);
        assert_eq!(state.selected_entity_id, None);
        let n2 = pack_personal_lens_with_frame(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
        assert_eq!(n2, 0);
    }

    #[test]
    fn component_attach_detach_collapse_and_enum_click_emit_actions() {
        let epoch = epoch_with_one_row();
        let pending = PendingEditOverlay::default();
        let mut store = SceneStore::new();
        assert!(store.seed_node(42, None));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 0),
                component_id: 1001,
                owner: 42,
                kind: ComponentKind::Material,
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(2, 0),
                component_id: 1002,
                owner: 42,
                kind: ComponentKind::Light,
            })
            .is_success());
        let frame = FrameViewPair::new(None, Arc::new(store));

        let mut state = SpatialLensState {
            visible: true,
            selected_entity_id: Some(42),
            ..Default::default()
        };

        // Attach Light emits AttachComponent with a non-colliding component_id.
        let (consumed, act) =
            state.handle_click_with_frame(INSPECT_ACTION_ATTACH_LIGHT, &frame, &pending, &epoch);
        assert!(consumed);
        assert!(matches!(
            act,
            Some(InspectorAction::AttachComponent {
                entity_id: 42,
                component_id,
                kind: ComponentKind::Light,
            }) if component_id != 0 && component_id != 1001 && component_id != 1002
        ));

        // Collapse component 0 (1001) toggles collapsed_components locally (no network action).
        let (consumed, act) =
            state.handle_click_with_frame(comp_toggle_binding(0), &frame, &pending, &epoch);
        assert!(consumed && act.is_none());
        assert!(state.collapsed_components.contains(&1001));

        // Remove component 1 (1002) emits DetachComponent(1002).
        let (consumed, act) =
            state.handle_click_with_frame(comp_remove_binding(1), &frame, &pending, &epoch);
        assert!(consumed);
        assert_eq!(
            act,
            Some(InspectorAction::DetachComponent { component_id: 1002 })
        );

        // Enum click on Light kind (comp_slot=1, field_idx=0) emits SetComponentField.
        let light_kind_binding = comp_field_binding(1, 0, 0);
        let (consumed, act) =
            state.handle_click_with_frame(light_kind_binding, &frame, &pending, &epoch);
        assert!(consumed);
        assert_eq!(
            act,
            Some(InspectorAction::SetComponentField {
                entity_id: 42,
                component_id: 1002,
                field_id: edit_field_id::LIGHT_KIND,
                value: PropValue::U32(1),
            })
        );
    }

    #[test]
    fn two_same_kind_lights_drag_draft_and_release_commit_independently() {
        let pending = PendingEditOverlay::default();
        let mut store = SceneStore::new();
        assert!(store.seed_node(42, None));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 0),
                component_id: 1001,
                owner: 42,
                kind: ComponentKind::Light,
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(2, 0),
                component_id: 1002,
                owner: 42,
                kind: ComponentKind::Light,
            })
            .is_success());
        let frame = FrameViewPair::new(None, Arc::new(store));

        let mut state = SpatialLensState {
            visible: true,
            selected_entity_id: Some(42),
            ..Default::default()
        };

        // Light A = comp_slot 0, LIGHT_RANGE = field_idx 2 (0=Kind, 1=Color, 2=Range, 3=SpotAngles).
        let light_a_range = comp_field_binding(0, 2, 0);
        let epoch = epoch_with_one_row();
        let base = state
            .scalar_value_for_binding(light_a_range, &frame, &pending, &epoch)
            .expect("Light A range");
        assert!(state.apply_scalar_drag_for_binding(light_a_range, &frame, base, 100.0, 50.0));
        // Published SceneStore is never mutated during drag.
        assert_eq!(
            frame
                .scene
                .component_property(1001, edit_field_id::LIGHT_RANGE),
            None
        );
        // Release emits SetComponentField targeting only Light A (1001).
        let action = state.finish_scalar_drag(&epoch).expect("commit action");
        assert!(matches!(
            action,
            InspectorAction::SetComponentField {
                entity_id: 42,
                component_id: 1001,
                field_id: edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(v),
            } if (v - (base + 5.0)).abs() < 1e-4
        ));
    }

    #[test]
    fn same_frame_arc_scene_store_drives_hierarchy_inspector_and_frame_lights_packer() {
        let epoch = epoch_with_one_row();
        let pending = PendingEditOverlay::default();
        let mut store = SceneStore::new();
        assert!(store.seed_node(42, None));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 0),
                component_id: 2001,
                owner: 42,
                kind: ComponentKind::Light,
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(2, 0),
                component_id: 2001,
                prop_key: edit_field_id::LIGHT_KIND,
                value: PropValue::U32(2), // Point light
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(3, 0),
                component_id: 2001,
                prop_key: edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(18.0),
            })
            .is_success());

        // Single frozen FrameViewPair shared across Hierarchy, Inspector, and 3D Light packing.
        let frame = FrameViewPair::new(None, Arc::new(store));
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_entity_id: Some(42),
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        let n = pack_personal_lens_with_frame(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
        assert_eq!(n, 1);
        assert!(prims
            .iter()
            .any(|p| p.binding_id == comp_field_binding(0, 2, 0)));

        let mut packer = FrameLightsPacker::new_default();
        packer.pack_from_frame(&frame);
        assert_eq!(packer.punctual_count(), 1);
    }

    #[test]
    fn scrub_selected_entity_clears_when_removed_and_returns_scrub_entity() {
        let empty_frame = FrameViewPair::new(None, Arc::new(SceneStore::new()));
        let mut state = SpatialLensState {
            visible: true,
            selected_entity_id: Some(42),
            scrub: Some(InspectorScrub {
                field_binding: INSPECT_FIELD_POS_X,
                row: 0,
                entity_id: 42,
                start_uv: [0.0, 0.0],
                last_uv: [0.0, 0.0],
                base_xyz: [0.0; 3],
                draft_xyz: [1.0, 0.0, 0.0],
                dirty: [true, false, false],
                expected_hash: [[0; 32]; 3],
            }),
            ..Default::default()
        };
        assert_eq!(scrub_selected_entity(&mut state, &empty_frame), Some(42));
        assert_eq!(state.selected_entity_id, None);
        assert!(state.scrub.is_none());
    }

    #[test]
    fn binding_ids_do_not_collide_with_hierarchy() {
        for id in [
            INSPECT_FIELD_POS_X,
            INSPECT_FIELD_POS_Y,
            INSPECT_FIELD_POS_Z,
            INSPECT_FIELD_MAT_SHADER,
            INSPECT_FIELD_MAT_METALLIC,
            INSPECT_FIELD_MAT_ROUGHNESS,
            INSPECT_FIELD_LIGHT_KIND,
            INSPECT_FIELD_LIGHT_RANGE,
            INSPECT_ACTION_OPEN_ROOT,
            INSPECT_ACTION_CLEAR_HIERARCHY,
            INSPECT_ACTION_CREATE_EMPTY,
            INSPECT_ACTION_CREATE_BOX,
            INSPECT_ACTION_CREATE_SPHERE,
            INSPECT_ACTION_CREATE_LIGHT,
            INSPECT_ACTION_DELETE_NODE,
            INSPECT_ACTION_REPARENT_MODE,
            INSPECT_ACTION_REPARENT_ROOT,
            INSPECT_ACTION_SAVE_PREFAB,
            INSPECT_FIELD_NAME,
            INSPECT_FIELD_ACTIVE,
        ] {
            assert_eq!(decode_hierarchy_binding(id), None);
        }
    }

    #[test]
    fn s13_crud_ui_create_rename_active_reparent_delete_and_save_prefab() {
        let epoch = epoch_with_one_row();
        let pending = PendingEditOverlay::default();
        let mut store = SceneStore::new();
        assert!(store.seed_node(10, None));
        assert!(store.seed_node(20, None));
        let frame = FrameViewPair::new(None, Arc::new(store));

        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_entity_id: Some(10),
            ..Default::default()
        };

        // 1) Create Empty / Box / Sphere / Light under selected entity 10.
        let (_, act_e) =
            state.handle_click_with_frame(INSPECT_ACTION_CREATE_EMPTY, &frame, &pending, &epoch);
        assert!(matches!(
            act_e,
            Some(InspectorAction::CreateNode {
                parent_entity_id: 10,
                primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                attach_light: false,
                ..
            })
        ));
        let (_, act_b) =
            state.handle_click_with_frame(INSPECT_ACTION_CREATE_BOX, &frame, &pending, &epoch);
        assert!(matches!(
            act_b,
            Some(InspectorAction::CreateNode {
                parent_entity_id: 10,
                primitive_kind: alchemy_protocol::primitive_kind::BOX,
                attach_light: false,
                ..
            })
        ));
        let (_, act_s) =
            state.handle_click_with_frame(INSPECT_ACTION_CREATE_SPHERE, &frame, &pending, &epoch);
        assert!(matches!(
            act_s,
            Some(InspectorAction::CreateNode {
                parent_entity_id: 10,
                primitive_kind: alchemy_protocol::primitive_kind::SPHERE,
                attach_light: false,
                ..
            })
        ));
        let (_, act_l) =
            state.handle_click_with_frame(INSPECT_ACTION_CREATE_LIGHT, &frame, &pending, &epoch);
        assert!(matches!(
            act_l,
            Some(InspectorAction::CreateNode {
                parent_entity_id: 10,
                primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                attach_light: true,
                ..
            })
        ));

        // 2) Rename via inline Name field -> finish_name_edit emits SetNodeField(NODE_NAME).
        let (consumed, _) =
            state.handle_click_with_frame(INSPECT_FIELD_NAME, &frame, &pending, &epoch);
        assert!(consumed);
        assert!(state.is_editing_name());
        state.on_name_text_input("Lamp");
        let rename_act = state.finish_name_edit().expect("rename commit");
        assert_eq!(
            rename_act,
            InspectorAction::SetNodeField {
                entity_id: 10,
                field_id: alchemy_protocol::edit_field_id::NODE_NAME,
                value: PropValue::Bytes(b"Lamp".to_vec()),
            }
        );

        // 3) Active toggle emits SetNodeField(NODE_ACTIVE, false).
        let (_, act_active) =
            state.handle_click_with_frame(INSPECT_FIELD_ACTIVE, &frame, &pending, &epoch);
        assert_eq!(
            act_active,
            Some(InspectorAction::SetNodeField {
                entity_id: 10,
                field_id: alchemy_protocol::edit_field_id::NODE_ACTIVE,
                value: PropValue::Bool(false),
            })
        );

        // 4) Reparent mode -> clicking row 1 (entity 20) emits ReparentNode(10 -> 20).
        let _ =
            state.handle_click_with_frame(INSPECT_ACTION_REPARENT_MODE, &frame, &pending, &epoch);
        assert_eq!(state.reparent_pending_child, Some(10));
        let (_, act_rep) =
            state.handle_click_with_frame(hierarchy_binding(1), &frame, &pending, &epoch);
        assert_eq!(
            act_rep,
            Some(InspectorAction::ReparentNode {
                child_entity_id: 10,
                new_parent_entity_id: 20,
            })
        );
        assert_eq!(state.reparent_pending_child, None);

        // 5) Reparent mode -> clicking * Root emits ReparentNode(10 -> 0).
        let _ =
            state.handle_click_with_frame(INSPECT_ACTION_REPARENT_MODE, &frame, &pending, &epoch);
        let (_, act_rep_root) =
            state.handle_click_with_frame(INSPECT_ACTION_REPARENT_ROOT, &frame, &pending, &epoch);
        assert_eq!(
            act_rep_root,
            Some(InspectorAction::ReparentNode {
                child_entity_id: 10,
                new_parent_entity_id: 0,
            })
        );

        // 6) Save Prefab emits SaveSubtreePrefab(10).
        let (_, act_pref) =
            state.handle_click_with_frame(INSPECT_ACTION_SAVE_PREFAB, &frame, &pending, &epoch);
        assert_eq!(
            act_pref,
            Some(InspectorAction::SaveSubtreePrefab { root_entity_id: 10 })
        );

        // 7) Delete emits DeleteNode(10) and clears selection.
        let (_, act_del) =
            state.handle_click_with_frame(INSPECT_ACTION_DELETE_NODE, &frame, &pending, &epoch);
        assert_eq!(act_del, Some(InspectorAction::DeleteNode { entity_id: 10 }));
        assert_eq!(state.selected_entity_id, None);
    }

    #[test]
    fn s14_gizmo_toolbar_and_multi_select_actions() {
        let epoch = epoch_with_one_row();
        let pending = PendingEditOverlay::default();
        let mut store = SceneStore::new();
        assert!(store.seed_node(10, None));
        assert!(store.seed_node(20, None));
        assert!(store.seed_node(30, None));
        let frame = FrameViewPair::new(None, Arc::new(store));

        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_entity_id: Some(10),
            ..Default::default()
        };

        // 1) Gizmo Mode / Space / Snap toolbar buttons update state cleanly.
        let (c, a) =
            state.handle_click_with_frame(INSPECT_ACTION_GIZMO_ROTATE, &frame, &pending, &epoch);
        assert!(c && a.is_none());
        assert_eq!(state.gizmo_mode, crate::gizmo::GizmoMode::Rotate);

        let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_SPACE, &frame, &pending, &epoch);
        assert_eq!(state.gizmo_space, crate::gizmo::GizmoSpace::Local);

        let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_SNAP, &frame, &pending, &epoch);
        assert!((state.gizmo_snap.angle_step_deg - 15.0).abs() < 1e-4);

        let _ = state.handle_click_with_frame(INSPECT_ACTION_GIZMO_SCALE, &frame, &pending, &epoch);
        assert_eq!(state.gizmo_mode, crate::gizmo::GizmoMode::Scale);
        let _ =
            state.handle_click_with_frame(INSPECT_ACTION_GIZMO_TRANSLATE, &frame, &pending, &epoch);
        assert_eq!(state.gizmo_mode, crate::gizmo::GizmoMode::Translate);

        // 2) Multi-select mode toggles additional entities via Hierarchy clicks.
        let _ = state.handle_click_with_frame(
            INSPECT_ACTION_MULTI_SELECT_TOGGLE,
            &frame,
            &pending,
            &epoch,
        );
        assert!(state.multi_select_mode);
        let _ = state.handle_click_with_frame(hierarchy_binding(1), &frame, &pending, &epoch);
        let _ = state.handle_click_with_frame(hierarchy_binding(2), &frame, &pending, &epoch);
        assert_eq!(state.all_selected_entity_ids(), vec![10, 20, 30]);
        assert!(state.is_entity_selected(10) && state.is_entity_selected(30));

        // 3) Multi-Duplicate and Multi-Delete emit batch actions.
        let (_, act_dup) =
            state.handle_click_with_frame(INSPECT_ACTION_MULTI_DUPLICATE, &frame, &pending, &epoch);
        assert_eq!(
            act_dup,
            Some(InspectorAction::DuplicateMulti {
                entity_ids: vec![10, 20, 30],
            })
        );

        let (_, act_del) =
            state.handle_click_with_frame(INSPECT_ACTION_MULTI_DELETE, &frame, &pending, &epoch);
        assert_eq!(
            act_del,
            Some(InspectorAction::DeleteMulti {
                entity_ids: vec![10, 20, 30],
            })
        );
        // Selection is preserved until dispatch succeeds (or dead entities are pruned on next scene).
        assert_eq!(state.all_selected_entity_ids(), vec![10, 20, 30]);
    }

    #[test]
    fn s15_dod_ui_ref_bind_and_duplicate_independent_switch_light() {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            apply_duplicate_plan_sparse, export_subtree_prefab, remap_subtree_prefab,
            ComponentKind, CrdtOp, DualAstKernel, ExternalRefPolicy, LogicEffect, OpTimestamp,
        };

        let epoch = epoch_with_one_row();
        let pending = PendingEditOverlay::default();
        let mut store = SceneStore::new();
        let mut lamport = 1u64;
        let next_ts = |l: &mut u64| {
            *l += 1;
            OpTimestamp::new(*l, 1)
        };
        // Subtree: Parent(10) -> Switch(11) + Lamp(12, Light 200 initially OFF).
        assert!(store.seed_node(10, None));
        assert!(store.seed_node(11, Some(10)));
        assert!(store.seed_node(12, Some(10)));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: next_ts(&mut lamport),
                component_id: 200,
                owner: 12,
                kind: ComponentKind::Light,
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentEnabled {
                ts: next_ts(&mut lamport),
                component_id: 200,
                enabled: false,
            })
            .is_success());

        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_entity_id: Some(11),
            ..Default::default()
        };

        // 1) Attach Logic component to Switch(11) via Inspector `+ Logic` menu action.
        let frame0 = FrameViewPair::new(None, Arc::new(store.clone()));
        let (_, act_attach) =
            state.handle_click_with_frame(INSPECT_ACTION_ATTACH_LOGIC, &frame0, &pending, &epoch);
        let switch_cid = match act_attach {
            Some(InspectorAction::AttachComponent {
                entity_id: 11,
                component_id,
                kind: ComponentKind::Logic,
            }) => {
                assert!(store
                    .apply_sparse(CrdtOp::AttachComponent {
                        ts: next_ts(&mut lamport),
                        component_id,
                        owner: 11,
                        kind: ComponentKind::Logic,
                    })
                    .is_success());
                component_id
            }
            other => panic!("expected AttachComponent(Logic), got {other:?}"),
        };

        // Locate Target Entity, Target Comp, and Trigger Pulse field indices from LOGIC_FIELD_SPECS.
        let logic_spec = ComponentSpec::lookup(ComponentKind::Logic);
        let target_e_fi = logic_spec
            .fields
            .iter()
            .position(|f| f.field_id == edit_field_id::LOGIC_TARGET_ENTITY)
            .expect("target entity field") as u16;
        let target_c_fi = logic_spec
            .fields
            .iter()
            .position(|f| f.field_id == edit_field_id::LOGIC_TARGET_COMPONENT)
            .expect("target component field") as u16;
        let pulse_fi = logic_spec
            .fields
            .iter()
            .position(|f| f.field_id == edit_field_id::LOGIC_PULSE)
            .expect("pulse field") as u16;

        // 2) Click [Bind] on Target Entity -> 3D laser click Lamp(12) -> binds EntityRef(12).
        let frame1 = FrameViewPair::new(None, Arc::new(store.clone()));
        let bind_e_btn = comp_field_binding(0, target_e_fi, COMP_FIELD_SUB_PRIMARY);
        let (consumed, act) = state.handle_click_with_frame(bind_e_btn, &frame1, &pending, &epoch);
        assert!(consumed && act.is_none());
        assert!(state.is_ref_bind_pending());

        let act_bind_e = state
            .try_complete_world_ref_bind(12, &frame1)
            .expect("laser EntityRef bind");
        assert!(!state.is_ref_bind_pending());
        assert_eq!(
            act_bind_e,
            InspectorAction::SetComponentField {
                entity_id: 11,
                component_id: switch_cid,
                field_id: edit_field_id::LOGIC_TARGET_ENTITY,
                value: PropValue::EntityRef(12),
            }
        );
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                ts: next_ts(&mut lamport),
                component_id: switch_cid,
                prop_key: edit_field_id::LOGIC_TARGET_ENTITY,
                value: PropValue::EntityRef(12),
            })
            .is_success());

        // 3) Test [Clr] clears reference back to 0, then re-bind via Hierarchy row click.
        let clr_e_btn = comp_field_binding(0, target_e_fi, COMP_FIELD_SUB_CLEAR);
        let (_, act_clr) = state.handle_click_with_frame(clr_e_btn, &frame1, &pending, &epoch);
        assert_eq!(
            act_clr,
            Some(InspectorAction::SetComponentField {
                entity_id: 11,
                component_id: switch_cid,
                field_id: edit_field_id::LOGIC_TARGET_ENTITY,
                value: PropValue::EntityRef(0),
            })
        );

        // 4) Click [Bind] on Target Comp -> click Lamp(12) in Hierarchy (keeps bind mode!) -> click Component Header [Pick] -> ComponentRef(200).
        let frame2 = FrameViewPair::new(None, Arc::new(store.clone()));
        let bind_c_btn = comp_field_binding(0, target_c_fi, COMP_FIELD_SUB_PRIMARY);
        let (consumed, _) = state.handle_click_with_frame(bind_c_btn, &frame2, &pending, &epoch);
        assert!(consumed && state.is_ref_bind_pending());
        // Click Lamp(12) row in Hierarchy via real UI binding; switches Inspector to 12 while keeping ComponentRef bind mode active!
        let lamp_vis_idx = state
            .ensure_hierarchy_cache(&frame2)
            .iter()
            .position(|r| r.entity_id == 12)
            .expect("Lamp(12) row in hierarchy") as u32;
        let (consumed_row, act_row) = state.handle_click_with_frame(
            encode_hierarchy_binding(lamp_vis_idx),
            &frame2,
            &pending,
            &epoch,
        );
        assert!(consumed_row && act_row.is_none());
        assert_eq!(state.selected_entity_id, Some(12));
        assert!(
            state.is_ref_bind_pending(),
            "selecting another entity via Hierarchy during ComponentRef bind must preserve pending mode for [Pick]"
        );
        // Verify packing emits the [Pick] button on Lamp(12)'s Light component header.
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack_personal_lens_with_frame(
            &mut state,
            &frame2,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
        );
        assert!(
            prims
                .iter()
                .any(|p| p.binding_id == comp_pick_ref_binding(0)),
            "ComponentRef pending mode must expose [Pick] button on component header"
        );
        let (_, act_pick_c) =
            state.handle_click_with_frame(comp_pick_ref_binding(0), &frame2, &pending, &epoch);
        assert_eq!(
            act_pick_c,
            Some(InspectorAction::SetComponentField {
                entity_id: 11,
                component_id: switch_cid,
                field_id: edit_field_id::LOGIC_TARGET_COMPONENT,
                value: PropValue::ComponentRef(200),
            })
        );
        assert!(!state.is_ref_bind_pending());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                ts: next_ts(&mut lamport),
                component_id: switch_cid,
                prop_key: edit_field_id::LOGIC_TARGET_COMPONENT,
                value: PropValue::ComponentRef(200),
            })
            .is_success());

        // 5) S11 Duplicate entire subtree (10 -> 11, 12) and verify independent driving via UI [Fire Pulse]!
        let prefab = export_subtree_prefab(&store, 10).expect("export subtree");
        let mut next_e = 100u32;
        let mut next_c = 1000u64;
        let plan = remap_subtree_prefab(
            &prefab,
            None,
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let id = next_c;
                next_c += 1;
                Some(id)
            },
            ExternalRefPolicy::Keep,
            next_ts(&mut lamport),
        )
        .expect("remap duplicate");
        let dup_switch_eid = plan
            .remap
            .entity_map
            .iter()
            .find(|&&(o, _)| o == 11)
            .map(|&(_, n)| n)
            .unwrap();
        let dup_switch_cid = plan
            .remap
            .component_map
            .iter()
            .find(|&&(o, _)| o == switch_cid)
            .map(|&(_, n)| n)
            .unwrap();
        let dup_light_cid = plan
            .remap
            .component_map
            .iter()
            .find(|&&(o, _)| o == 200)
            .map(|&(_, n)| n)
            .unwrap();
        assert!(apply_duplicate_plan_sparse(&mut store, &plan));

        let mut kernel = DualAstKernel::new();
        assert!(kernel.step(&store, 1.0 / 60.0).is_empty());

        // Click [Fire Pulse] on ORIGINAL Switch(11) via UI: drives ONLY original Light(200).
        state.selected_entity_id = Some(11);
        let frame_orig = FrameViewPair::new(None, Arc::new(store.clone()));
        let pulse_btn = comp_field_binding(0, pulse_fi, COMP_FIELD_SUB_PRIMARY);
        let (_, act_pulse_orig) =
            state.handle_click_with_frame(pulse_btn, &frame_orig, &pending, &epoch);
        assert_eq!(
            act_pulse_orig,
            Some(InspectorAction::SetComponentField {
                entity_id: 11,
                component_id: switch_cid,
                field_id: edit_field_id::LOGIC_PULSE,
                value: PropValue::U32(1),
            })
        );
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                ts: next_ts(&mut lamport),
                component_id: switch_cid,
                prop_key: edit_field_id::LOGIC_PULSE,
                value: PropValue::U32(1),
            })
            .is_success());
        assert_eq!(
            kernel.step(&store, 1.0 / 60.0),
            &[LogicEffect::SetComponentEnabled {
                component_id: 200,
                enabled: true,
            }]
        );

        // Click [Fire Pulse] on DUPLICATED Switch via UI: drives ONLY duplicated Light!
        state.selected_entity_id = Some(dup_switch_eid);
        let frame_dup = FrameViewPair::new(None, Arc::new(store.clone()));
        let (_, act_pulse_dup) =
            state.handle_click_with_frame(pulse_btn, &frame_dup, &pending, &epoch);
        assert_eq!(
            act_pulse_dup,
            Some(InspectorAction::SetComponentField {
                entity_id: dup_switch_eid,
                component_id: dup_switch_cid,
                field_id: edit_field_id::LOGIC_PULSE,
                value: PropValue::U32(1),
            })
        );
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                ts: next_ts(&mut lamport),
                component_id: dup_switch_cid,
                prop_key: edit_field_id::LOGIC_PULSE,
                value: PropValue::U32(1),
            })
            .is_success());
        assert_eq!(
            kernel.step(&store, 1.0 / 60.0),
            &[LogicEffect::SetComponentEnabled {
                component_id: dup_light_cid,
                enabled: true,
            }]
        );
    }

    #[test]
    fn spatial_lens_name_input_accepts_cjk_utf8_and_emits_set_node_field_s22() {
        let mut state = SpatialLensState::default();
        state.visible = true;
        state.selected_entity_id = Some(42);
        state.name_editing = true;
        state.on_name_text_input("照明_メイン");
        let action = state.finish_name_edit();
        assert_eq!(
            action,
            Some(InspectorAction::SetNodeField {
                entity_id: 42,
                field_id: NODE_PROP_NAME,
                value: PropValue::Bytes("照明_メイン".as_bytes().to_vec()),
            })
        );
    }

    #[test]
    fn s24_spatial_lens_cjk_name_emits_tier2_glyphs() {
        use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore};

        let mut store = SceneStore::new();
        assert!(store.seed_node(42, None));
        let _ = store.apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(1, 1),
            node: 42,
            prop_key: NODE_PROP_NAME,
            value: PropValue::Bytes("照明_メイン".as_bytes().to_vec()),
        });
        let frame = FrameViewPair::new(None, Arc::new(store));
        let pending = PendingEditOverlay::default();
        let epoch = EpochViewState::new();
        let mut state = SpatialLensState::default();
        state.visible = true;
        state.selected_entity_id = Some(42);
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        let mut atlas = alchemy_ui_text::Tier2Atlas::new();
        atlas.begin_frame();
        let _ = pack_personal_lens_with_frame_tier2(
            &mut state,
            &frame,
            &pending,
            &epoch,
            &mut headers,
            &mut prims,
            Some((&mut atlas, crate::spatial_lens::Tier2GpuSlot::Boards)),
        );
        assert!(
            prims.iter().any(|p| {
                ((p.panel_and_kind >> 24) as u8 & alchemy_ui_text::FLAG_TIER2_RASTER) != 0
            }),
            "CJK entity name must emit Tier-2 raster glyph prims when atlas is wired"
        );
    }
}
