//! Hierarchy / Inspector → AdaptedLayout view → GpuUiPrim (x00bb–x00f4 / x0103 F5.1 / I-1).
//!
//! Guarantees: Resonite-style 2-pane layout (Hierarchy left, Inspector right);
//! Home button opens Root hierarchy; Clear (`×`) resets pane to blank;
//! viewport-window extract only; DirectNumber pose fields without String;
//! short ASCII MsdfGlyph labels (Tier-1 Static MSDF) + Tier-1 MSDF icons;
//! selected_row scrub when row is not live; scroll clamp; Inspector POS scrub draft preview (x00f2);
//! SoftLease chrome (`LK` + holder; mine/other color · x00f3);
//! multi-axis draft_xyz + 2D scrub (x00f4); paint keys carry `binding_id` for [`pick_panel`] (x0103).
//!
//! Paint contract types live in `system_ui::paint` (Dash + Lens consumer). Input remains
//! `GpuUiPrim.binding_id` / [`crate::spatial_lens::hit`]; AdaptedHit is not wired for Lens.
//!
//! Non-guarantees: CJK labels; WorldRoot CRDT sync for Name/Active/Rotation/Scale/Attach (local
//! state in I-1; protocol sync follows in C-0..C-3); XR Personal Lens wiring.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};

use super::binding::{
    action_binding, comp_field_binding, comp_header_binding, decode_inspector_binding,
    encode_hierarchy_binding, slot_attr_binding, InspectorSection, ACTION_ATTACH_LIGHT,
    ACTION_ATTACH_MATERIAL, ACTION_ATTACH_MENU_BG, ACTION_CLEAR_HIERARCHY, ACTION_CLEAR_SELECTION,
    ACTION_CLOSE_PANEL, ACTION_OPEN_ROOT, ACTION_TOGGLE_ATTACH_MENU, COMP_HEADER_COLLAPSE,
    COMP_HEADER_REMOVE, SLOT_ATTR_ACTIVE, SLOT_ATTR_NAME, SLOT_ATTR_POS, SLOT_ATTR_READY,
    SLOT_ATTR_ROT, SLOT_ATTR_SCALE,
};
use super::frame_view::{FrameViewPair, InspectorDraft};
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
use crate::epoch_view::{hierarchy_panel_rows, EpochViewState, HierarchyRowView};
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

/// Fixed component kinds attachable in Inspector (I-1; protocol registry follows in C-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorComponentKind {
    Material,
    Light,
}

impl InspectorComponentKind {
    #[inline]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Material => "Material",
            Self::Light => "Light",
        }
    }
}

/// One component card attached to an entity in local Inspector state (I-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttachedComponent {
    pub kind: InspectorComponentKind,
    pub collapsed: bool,
}

/// Client-local per-entity Inspector fields (Name / Active / Rotation / Scale / Components · I-1).
#[derive(Clone, Debug, PartialEq)]
pub struct LocalEntityInspectorState {
    /// Shared so per-frame pack clones a refcount, not the string (edits rebuild this Arc).
    pub name: Arc<str>,
    pub active: bool,
    pub rotation_deg: [f32; 3],
    pub scale: [f32; 3],
    pub components: Vec<AttachedComponent>,
}

impl Default for LocalEntityInspectorState {
    fn default() -> Self {
        Self {
            name: Arc::from(""),
            active: true,
            rotation_deg: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            components: Vec::new(),
        }
    }
}

/// Live client-local Material / Light values driven by Inspector edits (R1-5).
#[derive(Clone, Debug, PartialEq)]
pub struct LiveMaterialLightState {
    /// `0 = PBS`, `1 = Toon` (with Outline pass).
    pub shader_kind: u32,
    /// PBS metallic `[0.0, 1.0]`.
    pub metallic: f32,
    /// PBS roughness `[0.04, 1.0]`.
    pub roughness: f32,
    /// `0 = None`, `1 = Directional`, `2 = Point`, `3 = Spot`.
    pub light_kind: u32,
    /// Point / Spot range in meters `[0.5, 100.0]`.
    pub light_range: f32,
    /// Entity whose world position drives the Point / Spot light (None = fallback above origin).
    pub light_entity_id: Option<u32>,
}

impl Default for LiveMaterialLightState {
    fn default() -> Self {
        Self {
            shader_kind: 0,
            metallic: 0.0,
            roughness: 0.5,
            light_kind: 1,
            light_range: 12.0,
            light_entity_id: None,
        }
    }
}

impl LiveMaterialLightState {
    /// Handle click on an Enum binding (`Shader` / `Light`). Returns true if handled.
    pub fn apply_enum_click(&mut self, binding: u32, selected_entity: Option<u32>) -> bool {
        match binding {
            INSPECT_FIELD_MAT_SHADER => {
                self.shader_kind = (self.shader_kind + 1) % 2;
                true
            }
            INSPECT_FIELD_LIGHT_KIND => {
                self.light_kind = (self.light_kind + 1) % 4;
                self.light_entity_id = if self.light_kind >= 2 {
                    selected_entity
                } else {
                    None
                };
                true
            }
            _ => false,
        }
    }

    /// Read current scalar value for a Material / Light Float binding.
    pub fn scalar_value(&self, binding: u32) -> Option<f32> {
        match binding {
            INSPECT_FIELD_MAT_METALLIC => Some(self.metallic),
            INSPECT_FIELD_MAT_ROUGHNESS => Some(self.roughness),
            INSPECT_FIELD_LIGHT_RANGE => Some(self.light_range),
            _ => None,
        }
    }

    /// Apply horizontal drag delta (in panel pixels) to a Material / Light Float binding.
    pub fn apply_scalar_drag(&mut self, binding: u32, base_value: f32, du_px: f32) -> bool {
        if !base_value.is_finite() || !du_px.is_finite() {
            return false;
        }
        match binding {
            INSPECT_FIELD_MAT_METALLIC => {
                self.metallic = (base_value + du_px * 0.005).clamp(0.0, 1.0);
                true
            }
            INSPECT_FIELD_MAT_ROUGHNESS => {
                self.roughness = (base_value + du_px * 0.005).clamp(0.04, 1.0);
                true
            }
            INSPECT_FIELD_LIGHT_RANGE => {
                self.light_range = (base_value + du_px * 0.1).clamp(0.5, 100.0);
                true
            }
            _ => false,
        }
    }
}

/// In-flight horizontal scalar scrub for Material / Light / Rotation / Scale Float fields (R1-5 / I-1).
#[derive(Clone, Copy, Debug)]
pub struct InspectorScalarScrub {
    pub field_binding: u32,
    pub start_u: f32,
    pub base_value: f32,
}

/// True when `binding` is a Float slider binding editable by horizontal drag (R1-5 / I-1).
pub fn is_inspector_scalar_binding(binding: u32) -> bool {
    matches!(
        binding,
        INSPECT_FIELD_MAT_METALLIC
            | INSPECT_FIELD_MAT_ROUGHNESS
            | INSPECT_FIELD_LIGHT_RANGE
            | INSPECT_FIELD_ROT_X
            | INSPECT_FIELD_ROT_Y
            | INSPECT_FIELD_ROT_Z
            | INSPECT_FIELD_SCALE_X
            | INSPECT_FIELD_SCALE_Y
            | INSPECT_FIELD_SCALE_Z
    )
}

/// Personal spatial lens runtime (local only).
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
    pub selected_row: Option<u32>,
    /// Selected entity ID (SSoT for selection across hierarchy refreshes · S3).
    pub selected_entity_id: Option<u32>,
    /// Active unsubmitted UI edit draft (never mutates Published `SceneStore` · S3).
    pub draft: Option<InspectorDraft>,
    /// UI-only collapsed component IDs (S3).
    #[allow(dead_code)]
    pub collapsed_components: std::collections::HashSet<u64>,
    pub hovered_binding: u32,
    /// Last panel-space hover UV (px) for left/right pane wheel scroll routing (I-1).
    pub last_hover_uv: Option<[f32; 2]>,
    /// True while the Name input field has desktop keyboard focus (I-1).
    pub name_editing: bool,
    /// True while the `+ Attach Component` picker menu is open (I-1).
    pub attach_menu_open: bool,
    /// Local per-entity Inspector state keyed by `entity_id` (I-1).
    pub local_entities: HashMap<u32, LocalEntityInspectorState>,
    /// In-flight POS scrub (None when idle).
    pub scrub: Option<InspectorScrub>,
    /// In-flight Material/Light/Rotation/Scale scalar scrub (R1-5 / I-1).
    pub scalar_scrub: Option<InspectorScalarScrub>,
    /// Live Material/Light parameters mirrored to SceneGpu every frame (R1-5).
    pub live_mat_light: LiveMaterialLightState,
    /// SoftLease hint for current selection (None = unlocked / unknown).
    pub soft_lease: Option<SoftLeaseChrome>,
    /// Distance LOD hysteresis (x0104). Dash / head-lock boards do not use this.
    pub lod_level: u32,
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
            selected_row: None,
            selected_entity_id: None,
            draft: None,
            collapsed_components: std::collections::HashSet::new(),
            hovered_binding: 0,
            last_hover_uv: None,
            name_editing: false,
            attach_menu_open: false,
            local_entities: HashMap::new(),
            scrub: None,
            scalar_scrub: None,
            live_mat_light: LiveMaterialLightState::default(),
            soft_lease: None,
            lod_level: 0,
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

    /// True when the Name field is actively capturing desktop keyboard input.
    #[inline]
    pub fn is_editing_name(&self) -> bool {
        self.visible && self.name_editing && self.selected_row.is_some()
    }

    /// Finish editing the Name field.
    #[inline]
    pub fn finish_name_edit(&mut self) {
        self.name_editing = false;
    }

    /// Append printable ASCII text to the selected entity's Name field (I-1).
    pub fn on_name_text_input(&mut self, text: &str, epoch: &EpochViewState) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self
            .selected_row
            .and_then(|row| entity_id_for_row(epoch, row))
        else {
            self.name_editing = false;
            return;
        };
        let entry = self.local_entities.entry(eid).or_default();
        let mut next = String::from(&*entry.name);
        for ch in text.chars() {
            if next.len() >= MAX_ENTITY_NAME_LEN {
                break;
            }
            if ch.is_ascii() && !ch.is_ascii_control() {
                next.push(ch);
            }
        }
        // Edit-time allocation only; pack reads the Arc without copying.
        entry.name = Arc::from(next);
    }

    /// Delete one character from the selected entity's Name field (I-1).
    pub fn on_name_backspace(&mut self, epoch: &EpochViewState) {
        if !self.is_editing_name() {
            return;
        }
        let Some(eid) = self
            .selected_row
            .and_then(|row| entity_id_for_row(epoch, row))
        else {
            self.name_editing = false;
            return;
        };
        if let Some(entry) = self.local_entities.get_mut(&eid) {
            let mut next = String::from(&*entry.name);
            next.pop();
            entry.name = Arc::from(next);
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

    /// Read current scalar value for a Rotation / Scale / Material / Light Float binding.
    pub fn scalar_value_for_binding(&self, binding: u32, entity_id: Option<u32>) -> Option<f32> {
        if let Some(v) = self.live_mat_light.scalar_value(binding) {
            return Some(v);
        }
        let eid = entity_id?;
        let state = self.local_entities.get(&eid);
        match binding {
            INSPECT_FIELD_ROT_X => Some(state.map_or(0.0, |s| s.rotation_deg[0])),
            INSPECT_FIELD_ROT_Y => Some(state.map_or(0.0, |s| s.rotation_deg[1])),
            INSPECT_FIELD_ROT_Z => Some(state.map_or(0.0, |s| s.rotation_deg[2])),
            INSPECT_FIELD_SCALE_X => Some(state.map_or(1.0, |s| s.scale[0])),
            INSPECT_FIELD_SCALE_Y => Some(state.map_or(1.0, |s| s.scale[1])),
            INSPECT_FIELD_SCALE_Z => Some(state.map_or(1.0, |s| s.scale[2])),
            _ => None,
        }
    }

    /// Apply horizontal drag delta (px) to Rotation / Scale / Material / Light Float binding.
    pub fn apply_scalar_drag_for_binding(
        &mut self,
        binding: u32,
        entity_id: Option<u32>,
        base_value: f32,
        du_px: f32,
    ) -> bool {
        if self
            .live_mat_light
            .apply_scalar_drag(binding, base_value, du_px)
        {
            return true;
        }
        if !base_value.is_finite() || !du_px.is_finite() {
            return false;
        }
        let Some(eid) = entity_id else {
            return false;
        };
        let entry = self.local_entities.entry(eid).or_default();
        match binding {
            INSPECT_FIELD_ROT_X => {
                entry.rotation_deg[0] = (base_value + du_px * 0.5).clamp(-360.0, 360.0);
                true
            }
            INSPECT_FIELD_ROT_Y => {
                entry.rotation_deg[1] = (base_value + du_px * 0.5).clamp(-360.0, 360.0);
                true
            }
            INSPECT_FIELD_ROT_Z => {
                entry.rotation_deg[2] = (base_value + du_px * 0.5).clamp(-360.0, 360.0);
                true
            }
            INSPECT_FIELD_SCALE_X => {
                entry.scale[0] = (base_value + du_px * 0.01).clamp(0.01, 100.0);
                true
            }
            INSPECT_FIELD_SCALE_Y => {
                entry.scale[1] = (base_value + du_px * 0.01).clamp(0.01, 100.0);
                true
            }
            INSPECT_FIELD_SCALE_Z => {
                entry.scale[2] = (base_value + du_px * 0.01).clamp(0.01, 100.0);
                true
            }
            _ => false,
        }
    }

    /// Select a hierarchy row and reset right-pane transient state (scroll, Name edit, Attach popup).
    /// Shared by mouse click and the F-key activation path so both behave the same (I-1 / S3).
    pub fn select_row(&mut self, row: u32, epoch: &EpochViewState) {
        self.selected_row = Some(row);
        self.selected_entity_id = entity_id_for_row(epoch, row);
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
        epoch.set_xray_row(Some(row));
    }

    /// Drop transient Name typing, Attach popup, active draft, and scalar scrub. Used on row change
    /// and when the Lens hides, so nothing carries over to the next open / selection (I-1 / S3).
    pub fn reset_transient_ui(&mut self) {
        self.name_editing = false;
        self.attach_menu_open = false;
        self.scalar_scrub = None;
        self.draft = None;
    }

    /// Clear the right-pane target: drop selection, X-Ray, scrubs, and transient edit/menu state.
    fn clear_selection(&mut self, epoch: &EpochViewState) {
        self.selected_row = None;
        self.selected_entity_id = None;
        self.inspector_scroll = 0.0;
        self.reset_transient_ui();
        epoch.set_xray_row(None);
    }

    /// Attach one component of `kind` to `eid`.
    ///
    /// I-1 constraint: at most one card per kind per entity, because Material / Light values are
    /// a single shared `live_mat_light` state (duplicates would move in lock-step). Returns true
    /// when the click was consumed (including the no-op duplicate case).
    fn attach_component(&mut self, eid: u32, kind: InspectorComponentKind) -> bool {
        let entry = self.local_entities.entry(eid).or_default();
        if entry.components.len() >= MAX_COMPONENT_BINDINGS as usize {
            return true;
        }
        if entry.components.iter().any(|c| c.kind == kind) {
            return true;
        }
        entry.components.push(AttachedComponent {
            kind,
            collapsed: false,
        });
        true
    }

    /// Handle a primary click on a Lens binding (buttons, hierarchy rows, toggles, attach menu).
    ///
    /// Returns `true` if the click was consumed as a discrete UI action.
    pub fn handle_click(&mut self, binding: u32, epoch: &EpochViewState) -> bool {
        if binding == 0 {
            self.name_editing = false;
            self.attach_menu_open = false;
            return false;
        }
        // Any click outside Name field commits name editing.
        if binding != INSPECT_FIELD_NAME {
            self.name_editing = false;
        }
        // Attach popup stays open only for clicks on its own parts (toggle / items / background).
        if !matches!(
            binding,
            INSPECT_ACTION_TOGGLE_ATTACH_MENU
                | INSPECT_ACTION_ATTACH_MENU_BG
                | INSPECT_ACTION_ATTACH_MATERIAL
                | INSPECT_ACTION_ATTACH_LIGHT
        ) {
            self.attach_menu_open = false;
        }

        if let Some(row) = decode_hierarchy_binding(binding) {
            if row_is_live(epoch, row) {
                self.select_row(row, epoch);
                return true;
            }
            return false;
        }

        let selected_entity = self
            .selected_row
            .and_then(|row| entity_id_for_row(epoch, row));

        match binding {
            INSPECT_ACTION_CLOSE_PANEL => {
                self.visible = false;
                self.reset_transient_ui();
                return true;
            }
            INSPECT_ACTION_CLEAR_HIERARCHY => {
                self.hierarchy_root_open = false;
                self.hierarchy_scroll = 0;
                self.clear_selection(epoch);
                return true;
            }
            INSPECT_ACTION_OPEN_ROOT => {
                self.hierarchy_root_open = true;
                self.hierarchy_scroll = 0;
                return true;
            }
            INSPECT_ACTION_CLEAR_SELECTION => {
                self.clear_selection(epoch);
                return true;
            }
            // Popup background: swallow the click so it does not reach controls behind it.
            INSPECT_ACTION_ATTACH_MENU_BG => return true,
            INSPECT_FIELD_NAME => {
                if selected_entity.is_some() {
                    self.name_editing = true;
                    self.attach_menu_open = false;
                    return true;
                }
                return false;
            }
            INSPECT_FIELD_ACTIVE => {
                if let Some(eid) = selected_entity {
                    let entry = self.local_entities.entry(eid).or_default();
                    entry.active = !entry.active;
                    return true;
                }
                return false;
            }
            INSPECT_ACTION_TOGGLE_ATTACH_MENU => {
                if selected_entity.is_some() {
                    self.attach_menu_open = !self.attach_menu_open;
                    return true;
                }
                return false;
            }
            INSPECT_ACTION_ATTACH_MATERIAL => {
                self.attach_menu_open = false;
                return selected_entity.is_some_and(|eid| {
                    self.attach_component(eid, InspectorComponentKind::Material)
                });
            }
            INSPECT_ACTION_ATTACH_LIGHT => {
                self.attach_menu_open = false;
                return selected_entity
                    .is_some_and(|eid| self.attach_component(eid, InspectorComponentKind::Light));
            }
            _ => {}
        }

        if let Some(idx) = decode_comp_toggle_binding(binding) {
            if let Some(eid) = selected_entity {
                if let Some(entry) = self.local_entities.get_mut(&eid) {
                    if let Some(comp) = entry.components.get_mut(idx) {
                        comp.collapsed = !comp.collapsed;
                        return true;
                    }
                }
            }
            return false;
        }
        if let Some(idx) = decode_comp_remove_binding(binding) {
            if let Some(eid) = selected_entity {
                if let Some(entry) = self.local_entities.get_mut(&eid) {
                    if idx < entry.components.len() {
                        entry.components.remove(idx);
                        return true;
                    }
                }
            }
            return false;
        }

        self.live_mat_light
            .apply_enum_click(binding, selected_entity)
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
pub const INSPECT_FIELD_ROT_Y: u32 = slot_attr_binding(SLOT_ATTR_ROT, 1);
pub const INSPECT_FIELD_ROT_Z: u32 = slot_attr_binding(SLOT_ATTR_ROT, 2);
pub const INSPECT_FIELD_SCALE_X: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 0);
pub const INSPECT_FIELD_SCALE_Y: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 1);
pub const INSPECT_FIELD_SCALE_Z: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 2);

/// Panel / pane chrome action bindings (structured S3 · §7.2).
pub const INSPECT_ACTION_CLOSE_PANEL: u32 = action_binding(ACTION_CLOSE_PANEL);
pub const INSPECT_ACTION_CLEAR_HIERARCHY: u32 = action_binding(ACTION_CLEAR_HIERARCHY);
pub const INSPECT_ACTION_OPEN_ROOT: u32 = action_binding(ACTION_OPEN_ROOT);
pub const INSPECT_ACTION_CLEAR_SELECTION: u32 = action_binding(ACTION_CLEAR_SELECTION);
pub const INSPECT_ACTION_TOGGLE_ATTACH_MENU: u32 = action_binding(ACTION_TOGGLE_ATTACH_MENU);
pub const INSPECT_ACTION_ATTACH_MATERIAL: u32 = action_binding(ACTION_ATTACH_MATERIAL);
pub const INSPECT_ACTION_ATTACH_LIGHT: u32 = action_binding(ACTION_ATTACH_LIGHT);
/// Attach popup background (non-zero so clicks do not fall through to controls behind it).
pub const INSPECT_ACTION_ATTACH_MENU_BG: u32 = action_binding(ACTION_ATTACH_MENU_BG);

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
fn decode_comp_toggle_binding(binding: u32) -> Option<usize> {
    let dec = decode_inspector_binding(binding)?;
    (dec.section == InspectorSection::ComponentHeader && dec.sub_slot == COMP_HEADER_COLLAPSE)
        .then_some(dec.comp_slot as usize)
}

#[inline]
fn decode_comp_remove_binding(binding: u32) -> Option<usize> {
    let dec = decode_inspector_binding(binding)?;
    (dec.section == InspectorSection::ComponentHeader && dec.sub_slot == COMP_HEADER_REMOVE)
        .then_some(dec.comp_slot as usize)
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

/// Wire `entity_id` for a live tape row (`owner_scope`), if present.
pub fn entity_id_for_row(epoch: &EpochViewState, row: u32) -> Option<u32> {
    let curr = epoch.snapshots.load_curr();
    let eid = *curr.owner_scope.get(row as usize)?;
    (eid != 0).then_some(eid)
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

/// Whether `row` is live on Curr (not TOMBSTONE / missing).
pub fn row_is_live(epoch: &EpochViewState, row: u32) -> bool {
    let curr = epoch.snapshots.load_curr();
    let idx = row as usize;
    curr.readiness
        .get(idx)
        .is_some_and(|m| !m.contains(alchemy_shared_sim::tape::ReadinessMask::TOMBSTONE))
}

/// Clear Lens selection when the row is tombstoned / gone (mirror [`crate::epoch_view::scrub_xray_row`]).
///
/// Returns `entity_id` of a dropped Inspector scrub so the caller can clear
/// [`crate::pending_local_ops::PendingLocalGate`] (extract has no SharedState).
pub fn scrub_selected_row(state: &mut SpatialLensState, epoch: &EpochViewState) -> Option<u32> {
    if let Some(row) = state.selected_row {
        if !row_is_live(epoch, row) {
            state.selected_row = None;
            state.selected_entity_id = None;
            state.name_editing = false;
            state.attach_menu_open = false;
            state.draft = None;
        }
    }
    let drop_scrub = state
        .scrub
        .as_ref()
        .is_some_and(|s| state.selected_row != Some(s.row) || !row_is_live(epoch, s.row));
    if drop_scrub {
        state.scrub.take().map(|s| s.entity_id)
    } else {
        None
    }
}

/// Snap panel ~`distance_m` along the Desktop look ray (same forward as `desktop_look_ray`).
///
/// Position follows full pitch so aim and board stay aligned. Orientation is
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] —
/// same contract as Desktop Dash plates.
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
    name: Option<&Arc<str>>,
    entity_id: u32,
    color: LayoutColor,
    scale: f32,
) {
    let [x, y, w, h] = rect;
    match name.filter(|n| !n.is_empty()) {
        Some(n) => view.push_label_bound(
            0,
            LayoutRect::new(x, y, w, h),
            LabelText::Shared(Arc::clone(n)),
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

/// Build Personal Lens paint+hit in canvas y-down (Resonite-style 2-pane layout · I-1).
///
/// Clamps hierarchy scroll inside the same walk when Root is open.
/// Returns how many hierarchy rows were emitted.
pub fn build_lens_view(
    out: &mut AdaptedLayout,
    state: &mut SpatialLensState,
    epoch: &EpochViewState,
) -> usize {
    out.clear();
    if !state.visible {
        return 0;
    }

    let rows: Vec<HierarchyRowView> = if state.hierarchy_root_open {
        loop {
            let rows = hierarchy_panel_rows(epoch, state.hierarchy_scroll, state.hierarchy_window);
            if !rows.is_empty() || state.hierarchy_scroll == 0 {
                break rows;
            }
            state.hierarchy_scroll -= 1;
        }
    } else {
        Vec::new()
    };
    let row_count = rows.len();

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

    // Left toolbar: Home icon button (opens Root hierarchy)
    let home_w = 28.0;
    let home_x = left_x + left_w - home_w - 6.0;
    let home_y = left_card_y + 4.0;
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
            // Root header line
            view.push_label_bound(
                0,
                LayoutRect::new(left_x + 10.0, y + 4.0, left_w - 20.0, 16.0),
                LabelText::Static("* Root"),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            y += ROW_H;

            for row in &rows {
                if y + ROW_H > left_body_y + left_body_h {
                    break;
                }
                let binding = hierarchy_binding(row.row_id);
                let indent = left_x + 12.0 + (row.depth as f32) * 12.0;
                let fill = if state.selected_row == Some(row.row_id) {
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
                push_entity_label(
                    view,
                    binding,
                    [indent + 8.0, y + 5.0, (row_w - 14.0).max(8.0), 16.0],
                    state.local_entities.get(&row.entity_id).map(|e| &e.name),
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
        .selected_row
        .and_then(|row| entity_id_for_row(epoch, row));
    // Right target bar (`None` / selected entity + `×` clear selection)
    view.push_rect_bound(
        0,
        LayoutRect::new(right_x, pane_top, right_w, BAR_H),
        layout_color(FIELD_IDLE),
        Some(control_payload()),
        Some(border),
    );
    match selected_entity {
        Some(eid) => push_entity_label(
            &mut view,
            0,
            [right_x + 8.0, pane_top + 5.0, right_w - 36.0, 16.0],
            state.local_entities.get(&eid).map(|e| &e.name),
            eid,
            layout_color(TEXT),
            label_scale(16.0),
        ),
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

    // Right body (above footer)
    let footer_y = right_card_y + right_card_h - FOOTER_H - 4.0;
    let right_body_y = right_card_y + 4.0;
    let right_body_h = (footer_y - right_body_y - 4.0).max(0.0);

    // Clamp with last frame's content height before painting, so an overshoot never shows a
    // blank pane for a frame; the measured height below refreshes the bound for the next frame.
    state.inspector_scroll = state.inspector_scroll.clamp(
        0.0,
        inspector_max_scroll(state.inspector_content_h, right_body_h),
    );

    let mut inspector_content_h = 0.0_f32;
    if let (Some(row_id), Some(eid)) = (state.selected_row, selected_entity) {
        let draft = state.scrub.as_ref().filter(|s| s.row == row_id);
        let local = state.local_entities.get(&eid);
        let clip = LayoutRect::new(right_x + 2.0, right_body_y, right_w - 4.0, right_body_h);
        view.with_clip(clip, |view| {
            inspector_content_h = push_inspector_fields(
                view,
                epoch,
                row_id,
                eid,
                right_x,
                right_body_y,
                right_body_y + right_body_h,
                right_w,
                state.inspector_scroll,
                state.hovered_binding,
                state.name_editing,
                draft,
                local,
                &state.live_mat_light,
            );
        });
    }
    state.inspector_content_h = inspector_content_h;
    state.inspector_scroll = state
        .inspector_scroll
        .clamp(0.0, inspector_max_scroll(inspector_content_h, right_body_h));

    // Attach Component popup menu (above footer)
    if state.attach_menu_open && selected_entity.is_some() {
        let menu_h = 64.0;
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
    epoch: &EpochViewState,
    row_id: u32,
    entity_id: u32,
    pane_x: f32,
    clip_top: f32,
    clip_bottom: f32,
    pane_w: f32,
    scroll_y: f32,
    hovered_binding: u32,
    name_editing: bool,
    draft: Option<&InspectorScrub>,
    local: Option<&LocalEntityInspectorState>,
    live: &LiveMaterialLightState,
) -> f32 {
    // One Curr load for both liveness and pose (was: load_pair + row_is_live → 2 loads).
    let curr = epoch.snapshots.load_curr();
    let idx = row_id as usize;
    let is_live = curr
        .readiness
        .get(idx)
        .is_some_and(|m| !m.contains(alchemy_shared_sim::tape::ReadinessMask::TOMBSTONE));
    if !is_live {
        return 0.0;
    }
    let Some(xf) = curr.world_transforms.get(idx) else {
        return 0.0;
    };

    let mut px = xf.position[0];
    let mut py = xf.position[1];
    let mut pz = xf.position[2];
    if let Some(s) = draft {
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
        let name = local.map(|l| &l.name);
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

    // 2. Active + Position / Rotation / Scale
    let active = local.is_none_or(|l| l.active);
    let rot = local.map_or([0.0, 0.0, 0.0], |l| l.rotation_deg);
    let scale = local.map_or([1.0, 1.0, 1.0], |l| l.scale);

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
            value: PropertyValue::Vec3([rot[0] as f64, rot[1] as f64, rot[2] as f64]),
        },
        PropertyRow {
            desc: &TRANSFORM_SCALE_DESC,
            value: PropertyValue::Vec3([scale[0] as f64, scale[1] as f64, scale[2] as f64]),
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

    // 4. Attached component cards
    let components = local.map(|l| l.components.as_slice()).unwrap_or(&[]);
    for (ci, comp) in components.iter().enumerate() {
        let toggle_b = comp_toggle_binding(ci);
        let remove_b = comp_remove_binding(ci);
        // Component header bar
        if y + ROW_H > clip_top && y < clip_bottom {
            let hdr_fill = if hovered_binding == toggle_b {
                CONTROL_HOT
            } else {
                CHROME_FILL
            };
            view.push_rect_bound(
                toggle_b,
                LayoutRect::new(label_x, y, pane_w - 2.0 * pad - 26.0, ROW_H - 2.0),
                layout_color(hdr_fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_icon_bound(
                0,
                LayoutRect::new(label_x + 6.0, y + 5.0, 14.0, 14.0),
                if comp.collapsed {
                    "chevron_right"
                } else {
                    "chevron_down"
                },
                layout_color(ACCENT),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(label_x + 24.0, y + 5.0, pane_w - 80.0, 16.0),
                LabelText::Static(comp.kind.title()),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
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

        if !comp.collapsed {
            let mut m = base_metrics;
            m.start_y = y;
            match comp.kind {
                InspectorComponentKind::Material => {
                    let rows = [
                        PropertyRow {
                            desc: &MATERIAL_SCHEMA[0],
                            value: PropertyValue::Enum(live.shader_kind as usize),
                        },
                        PropertyRow {
                            desc: &MATERIAL_SCHEMA[1],
                            value: PropertyValue::Float(live.metallic as f64),
                        },
                        PropertyRow {
                            desc: &MATERIAL_SCHEMA[2],
                            value: PropertyValue::Float(live.roughness as f64),
                        },
                    ];
                    y = emit_schema_rows(view, &rows, m) + 4.0;
                }
                InspectorComponentKind::Light => {
                    let rows = [
                        PropertyRow {
                            desc: &LIGHT_SCHEMA[0],
                            value: PropertyValue::Enum(live.light_kind as usize),
                        },
                        PropertyRow {
                            desc: &LIGHT_SCHEMA[1],
                            value: PropertyValue::Float(live.light_range as f64),
                        },
                    ];
                    y = emit_schema_rows(view, &rows, m) + 4.0;
                }
            }
        }
    }
    // Content height independent of scroll (used for the scroll upper bound).
    y - (clip_top + 4.0 - scroll_y)
}

/// Pack Hierarchy window + optional Inspector into prims (panel 0) using a frozen [`FrameViewPair`].
pub fn pack_personal_lens_with_frame(
    state: &mut SpatialLensState,
    _frame: &FrameViewPair,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) -> usize {
    pack_personal_lens(state, epoch, out_headers, out_prims)
}

/// Pack Hierarchy window + optional Inspector into prims (panel 0).
///
/// Thin wrapper: [`build_lens_view`] → [`pack_paint_to_gpu`] (x0103).
///
/// Returns how many hierarchy rows were emitted (for scroll UX).
pub fn pack_personal_lens(
    state: &mut SpatialLensState,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) -> usize {
    out_headers.clear();
    out_prims.clear();
    if !state.visible {
        return 0;
    }

    // Take view only while building (overlaps `&mut state`). Restore before pack so a
    // pack panic does not drop the reused scratch buffers.
    let mut view = std::mem::take(&mut state.pack_view);
    let row_count = build_lens_view(&mut view, state, epoch);
    state.pack_view = view;
    pack_paint_to_gpu(
        &state.pack_view,
        state.width_px,
        state.height_px,
        0,
        out_prims,
        &mut state.pack_spans,
        None,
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
    use crate::epoch_view::{sync_topology_flat_roots, EpochViewState};
    use alchemy_shared_sim::tape::{EpochSheet, ReadinessMask, WorldTransformf64};
    use alchemy_ui_core::PaintKind;
    use std::sync::Arc;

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

    #[test]
    fn initial_state_is_blank_until_home_clicked_and_clear_resets() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();

        // Initially blank: no hierarchy rows, no selected object fields.
        let n0 = pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert_eq!(n0, 0);
        assert!(!prims.iter().any(|p| p.binding_id == hierarchy_binding(0)));
        assert!(!prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));

        // Click Home button → Root hierarchy appears.
        assert!(state.handle_click(INSPECT_ACTION_OPEN_ROOT, &epoch));
        assert!(state.hierarchy_root_open);
        let n1 = pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert_eq!(n1, 1);
        assert!(prims.iter().any(|p| p.binding_id == hierarchy_binding(0)));

        // Click hierarchy row → right pane shows object details.
        assert!(state.handle_click(hierarchy_binding(0), &epoch));
        assert_eq!(state.selected_row, Some(0));
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_NAME));
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_ACTIVE));
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_ROT_X));
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_SCALE_X));

        // Click left Clear (`×`) → resets to blank state.
        assert!(state.handle_click(INSPECT_ACTION_CLEAR_HIERARCHY, &epoch));
        assert!(!state.hierarchy_root_open);
        assert_eq!(state.selected_row, None);
        let n2 = pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert_eq!(n2, 0);
        assert!(!prims.iter().any(|p| p.binding_id == INSPECT_FIELD_POS_X));
    }

    #[test]
    fn inspector_scroll_clamps_to_content_and_popup_closes_on_other_click() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();

        // Wheel far past the end, after the content height was measured. Content (a few rows) fits
        // the pane, so the scroll must settle back to 0 and the Name row must still be painted
        // (no blank pane after overshoot).
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(state.inspector_content_h > 0.0);
        state.inspector_scroll = 5000.0;
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert_eq!(state.inspector_scroll, 0.0);
        assert!(prims.iter().any(|p| p.binding_id == INSPECT_FIELD_NAME));

        // Attach popup closes on a click outside its own parts (e.g. Active toggle).
        assert!(state.handle_click(INSPECT_ACTION_TOGGLE_ATTACH_MENU, &epoch));
        assert!(state.attach_menu_open);
        assert!(state.handle_click(INSPECT_FIELD_ACTIVE, &epoch));
        assert!(!state.attach_menu_open);

        // Selecting a row resets right-pane scroll (shared with the F-key path).
        state.inspector_scroll = 80.0;
        state.select_row(0, &epoch);
        assert_eq!(state.inspector_scroll, 0.0);
    }

    #[test]
    fn inspector_scroll_upper_bound_applies_when_content_overflows() {
        let epoch = epoch_with_one_row();
        // Short panel so the right-pane body is smaller than the field rows.
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            height_px: 200.0,
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();

        // First build measures the content height; the wheel then overshoots on a later frame.
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(state.inspector_content_h > 0.0);
        state.inspector_scroll = 5000.0;
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(
            state.inspector_scroll > 0.0 && state.inspector_scroll < 5000.0,
            "scroll should clamp to a positive overflow bound, got {} (content_h={}, height_px={})",
            state.inspector_scroll,
            state.inspector_content_h,
            state.height_px
        );
    }

    #[test]
    fn attach_component_toggle_remove_and_name_edit() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            ..Default::default()
        };

        // Name typing
        assert!(state.handle_click(INSPECT_FIELD_NAME, &epoch));
        assert!(state.is_editing_name());
        state.on_name_text_input("Cube01", &epoch);
        state.on_name_backspace(&epoch);
        state.on_name_text_input("2", &epoch);
        assert_eq!(&*state.local_entities.get(&42).unwrap().name, "Cube02");

        // Active toggle
        assert!(state.handle_click(INSPECT_FIELD_ACTIVE, &epoch));
        assert!(!state.is_editing_name());
        assert!(!state.local_entities.get(&42).unwrap().active);

        // Attach Material + Light
        assert!(state.handle_click(INSPECT_ACTION_TOGGLE_ATTACH_MENU, &epoch));
        assert!(state.attach_menu_open);
        assert!(state.handle_click(INSPECT_ACTION_ATTACH_MATERIAL, &epoch));
        assert!(!state.attach_menu_open);
        assert!(state.handle_click(INSPECT_ACTION_ATTACH_LIGHT, &epoch));
        assert_eq!(state.local_entities.get(&42).unwrap().components.len(), 2);

        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(prims
            .iter()
            .any(|p| p.binding_id == INSPECT_FIELD_MAT_SHADER));
        assert!(prims
            .iter()
            .any(|p| p.binding_id == INSPECT_FIELD_LIGHT_KIND));

        // Collapse Material → its fields disappear
        assert!(state.handle_click(comp_toggle_binding(0), &epoch));
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(!prims
            .iter()
            .any(|p| p.binding_id == INSPECT_FIELD_MAT_SHADER));
        assert!(prims
            .iter()
            .any(|p| p.binding_id == INSPECT_FIELD_LIGHT_KIND));

        // Remove Material → only Light remains
        assert!(state.handle_click(comp_remove_binding(0), &epoch));
        assert_eq!(state.local_entities.get(&42).unwrap().components.len(), 1);
        assert_eq!(
            state.local_entities.get(&42).unwrap().components[0].kind,
            InspectorComponentKind::Light
        );
    }

    #[test]
    fn two_pane_columns_do_not_overlap() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            ..Default::default()
        };
        let mut view = AdaptedLayout::default();
        let n = build_lens_view(&mut view, &mut state, &epoch);
        assert_eq!(n, 1);
        let pad = content_pad();
        let left_right = pad + LEFT_PANE_W;
        let right_left = left_right + PANE_GAP;

        let hier_rect = view
            .paint
            .prims
            .iter()
            .find(|p| p.kind == PaintKind::Rect && p.key.0 == hierarchy_binding(0))
            .expect("hierarchy row");
        assert!(
            hier_rect.rect[0] + hier_rect.rect[2] <= left_right + 1e-3,
            "hierarchy row overflows left pane"
        );

        let pos_rect = view
            .paint
            .prims
            .iter()
            .find(|p| p.kind == PaintKind::DirectNumber && p.key.0 == INSPECT_FIELD_POS_X)
            .expect("inspector pos_x");
        assert!(
            pos_rect.rect[0] >= right_left,
            "inspector field intrudes into left pane"
        );
    }

    #[test]
    fn pack_lens_emits_hierarchy_and_inspector_numbers() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        let n = pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert_eq!(n, 1);
        assert_eq!(headers.len(), 1);
        assert!(prims.len() >= 3);
        assert!(prims
            .iter()
            .any(|p| unpack_is_number(p) && p.binding_id == hierarchy_binding(0)));
        assert!(prims
            .iter()
            .any(|p| p.binding_id == INSPECT_FIELD_POS_X && unpack_is_number(p)));
        state.hovered_binding = hierarchy_binding(0);
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert_eq!(headers[0].prim_count as usize, prims.len());
    }

    #[test]
    fn lens_view_binding_keys_match_direct_number_paint() {
        // Production hit SSoT is GpuUiPrim.binding_id (pick_panel), not AdaptedHit.
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            ..Default::default()
        };
        let mut view = AdaptedLayout::default();
        let n = build_lens_view(&mut view, &mut state, &epoch);
        assert_eq!(n, 1);
        let pad = content_pad();
        assert!(
            view.paint
                .prims
                .iter()
                .any(|p| p.kind == PaintKind::Rect && p.rect[1] == pad && p.rect[3] == TITLE_H),
            "title bar top = content pad (canvas y-down)"
        );

        // Left pane: first hierarchy row sits below the Root header line.
        let pane_top = pad + TITLE_H + 6.0;
        let left_card_y = pane_top + BAR_H + 4.0;
        let left_body_y = left_card_y + TOOL_H + 2.0;
        let first_row_y = left_body_y + 2.0 + ROW_H;
        assert!(
            view.paint.prims.iter().any(|p| {
                p.kind == PaintKind::Rect
                    && p.key.0 == hierarchy_binding(0)
                    && (p.rect[1] - first_row_y).abs() < 1e-3
            }),
            "hierarchy row Y should sit below Root header"
        );

        let mut spans = Vec::new();
        let mut prims = Vec::new();
        pack_paint_to_gpu(
            &view,
            state.width_px,
            state.height_px,
            0,
            &mut prims,
            &mut spans,
            None,
        );
        for (prim, meta) in view.paint.prims.iter().zip(&view.meta) {
            if prim.kind != PaintKind::DirectNumber {
                continue;
            }
            assert!(meta.direct_number.is_some());
            assert!(
                prims
                    .iter()
                    .any(|g| { unpack_is_number(g) && g.binding_id == prim.key.0 }),
                "DirectNumber key={} missing on GPU",
                prim.key.0
            );
        }

        // Right pane: Position X follows Name + Active rows inside the right card body.
        let right_card_y = pane_top + BAR_H + 4.0;
        let right_body_y = right_card_y + 4.0;
        let pos_row_y = right_body_y + 4.0 + 2.0 * ROW_H;
        assert!(
            view.paint.prims.iter().any(|p| {
                p.kind == PaintKind::DirectNumber
                    && p.key.0 == INSPECT_FIELD_POS_X
                    && (p.rect[1] - (pos_row_y + 2.0)).abs() < 1e-3
            }),
            "Inspector Position X Y regression"
        );
    }

    #[test]
    fn pack_lens_shell_insets_for_glow_and_idle_until_hover() {
        use super::super::glass::{
            shell_board_inset_pad, shell_payload, shell_rect_inset, SHELL_FILL, SHELL_GLOW_ACTIVE,
        };
        use super::super::prim::unpack_kind;

        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            hovered_binding: 0,
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        let shell = prims
            .iter()
            .find(|p| {
                unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox
                    && p.binding_id == 0
                    && p.color_rgba == SHELL_FILL.packed()
            })
            .expect("shell RoundedBox");
        let expected_rect = shell_rect_inset(state.width_px, state.height_px);
        assert_eq!(shell.payload, shell_payload(false));
        const SHELL_EPS: f32 = 1e-4;
        for (i, &want) in expected_rect.iter().enumerate() {
            assert!(
                (shell.rect[i] - want).abs() < SHELL_EPS,
                "shell.rect[{i}]={} expected={}",
                shell.rect[i],
                expected_rect[i]
            );
        }
        let pad = shell_board_inset_pad();
        assert!((shell.rect[0] - pad).abs() < SHELL_EPS);
        assert!(shell.rect[0] + shell.rect[2] + pad <= state.width_px + SHELL_EPS);

        state.hovered_binding = hierarchy_binding(0);
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        let shell = prims
            .iter()
            .find(|p| {
                unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox
                    && p.binding_id == 0
                    && p.color_rgba == SHELL_FILL.packed()
            })
            .expect("shell RoundedBox active");
        assert_eq!(shell.payload, shell_payload(true));
        assert_eq!(f32::from_bits(shell.payload[2]), SHELL_GLOW_ACTIVE);
    }

    #[test]
    fn secondary_axis_cycles_and_world_pos_helpers() {
        assert_eq!(inspector_secondary_axis(0), 1);
        assert_eq!(inspector_secondary_axis(1), 2);
        assert_eq!(inspector_secondary_axis(2), 0);
        assert_eq!(
            pos_field_id_for_axis(0),
            Some(alchemy_protocol::edit_field_id::POS_X)
        );
        let epoch = epoch_with_one_row();
        assert_eq!(world_pos_xyz(&epoch, 0), Some([1.25, 2.5, -3.0]));
        assert_eq!(entity_id_for_row(&epoch, 0), Some(42));
    }

    #[test]
    fn scrub_selected_row_clears_tombstone() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            selected_row: Some(0),
            ..Default::default()
        };
        {
            let mut live = (*epoch.snapshots.load_curr()).clone();
            live.readiness[0] = ReadinessMask(ReadinessMask::TOMBSTONE);
            epoch
                .snapshots
                .publish_arcs(Arc::new(live.clone()), Arc::new(live), 2);
        }
        assert_eq!(scrub_selected_row(&mut state, &epoch), None);
        assert_eq!(state.selected_row, None);
    }

    #[test]
    fn scrub_selected_row_returns_entity_when_scrub_dropped() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            selected_row: Some(0),
            scrub: Some(InspectorScrub {
                field_binding: INSPECT_FIELD_POS_X,
                row: 0,
                entity_id: 42,
                start_uv: [0.0, 0.0],
                last_uv: [10.0, 20.0],
                base_xyz: [0.0, 0.0, 0.0],
                draft_xyz: [0.0, 0.0, 0.0],
                dirty: [false; 3],
                expected_hash: [[0; 32]; 3],
            }),
            ..Default::default()
        };
        {
            let mut live = (*epoch.snapshots.load_curr()).clone();
            live.readiness[0] = ReadinessMask(ReadinessMask::TOMBSTONE);
            epoch
                .snapshots
                .publish_arcs(Arc::new(live.clone()), Arc::new(live), 2);
        }
        assert_eq!(scrub_selected_row(&mut state, &epoch), Some(42));
        assert!(state.scrub.is_none());
    }

    fn unpack_is_number(p: &GpuUiPrim) -> bool {
        super::super::prim::unpack_kind(p.panel_and_kind) == UiPrimKind::DirectNumber
    }

    #[test]
    fn demo_panel_has_direct_number() {
        let mut h = Vec::new();
        let mut p = Vec::new();
        pack_demo_panel(12.345, &mut h, &mut p);
        assert_eq!(h.len(), 1);
        assert!(p.iter().any(unpack_is_number));
        assert!(p.iter().any(unpack_is_msdf));
    }

    fn unpack_is_msdf(p: &GpuUiPrim) -> bool {
        super::super::prim::unpack_kind(p.panel_and_kind) == UiPrimKind::MsdfGlyph
    }

    #[test]
    fn pack_lens_emits_msdf_title_and_inspector_labels() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        let msdf: Vec<_> = prims.iter().filter(|p| unpack_is_msdf(p)).collect();
        assert!(msdf.len() >= 10, "msdf_n={}", msdf.len());
        assert!(
            msdf.iter().all(|p| p.binding_id == 0),
            "MsdfGlyph labels must use binding_id=0"
        );
    }

    #[test]
    fn pack_lens_soft_lease_chrome_emits_lk_and_danger_fill() {
        use super::super::glass::CONTROL_DANGER;
        use super::super::prim::unpack_kind;

        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
            hierarchy_root_open: true,
            selected_row: Some(0),
            soft_lease: Some(SoftLeaseChrome {
                holder_actor_id: 0x1234_5678_9abc_def0,
                is_mine: false,
            }),
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        assert!(
            prims.iter().any(|p| {
                unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox
                    && p.color_rgba == CONTROL_DANGER.packed()
            }),
            "other SoftLease chrome uses CONTROL_DANGER"
        );
        let holder_lo = 0x9abc_def0u32 as f64;
        assert!(
            prims.iter().any(|p| {
                unpack_is_number(p)
                    && p.binding_id == 0
                    && (super::super::prim::unpack_direct_number(p.payload) - holder_lo).abs() < 0.5
            }),
            "holder DirectNumber missing"
        );
    }

    fn eye_at_origin() -> EntityPose {
        EntityPose::default()
    }

    fn panel_center(state: &SpatialLensState) -> Vec3 {
        let m = state.world_matrix;
        m.transform_point3(Vec3::ZERO)
    }

    fn panel_face_normal(state: &SpatialLensState) -> Vec3 {
        state
            .world_matrix
            .transform_vector3(Vec3::Z)
            .normalize_or_zero()
    }

    #[test]
    fn place_in_front_look_along_neg_z_uses_degenerate_basis() {
        let mut state = SpatialLensState::default();
        let look = CameraLook {
            yaw: 0.0,
            pitch: 0.0,
        };
        place_in_front_of_eye(&mut state, eye_at_origin(), look, 1.4);
        let center = panel_center(&state);
        assert!(
            (center - Vec3::new(0.0, 0.0, -1.4)).length() < 1e-4,
            "center={center:?}"
        );
        let n = panel_face_normal(&state);
        assert!(
            (n - Vec3::Z).length() < 1e-3 || (n + Vec3::Z).length() < 1e-3,
            "normal={n:?}"
        );
        assert!(state.world_matrix.is_finite());
    }

    #[test]
    fn place_in_front_look_along_pos_z_uses_degenerate_basis() {
        // yaw=π → forward=+Z → face=-Z.
        let mut state = SpatialLensState::default();
        let look = CameraLook {
            yaw: std::f32::consts::PI,
            pitch: 0.0,
        };
        place_in_front_of_eye(&mut state, eye_at_origin(), look, 1.4);
        let center = panel_center(&state);
        assert!(
            (center - Vec3::new(0.0, 0.0, 1.4)).length() < 1e-3,
            "center={center:?}"
        );
        assert!(state.world_matrix.is_finite());
        let n = panel_face_normal(&state);
        assert!(n.is_finite() && n.length() > 0.9, "normal={n:?}");
    }

    #[test]
    fn place_in_front_near_zenith_stays_on_look_ray() {
        let mut state = SpatialLensState::default();
        let look = CameraLook {
            yaw: 0.3,
            pitch: 1.54,
        };
        place_in_front_of_eye(&mut state, eye_at_origin(), look, 1.4);
        let forward = Vec3::new(
            look.yaw.sin() * look.pitch.cos(),
            look.pitch.sin(),
            -look.yaw.cos() * look.pitch.cos(),
        )
        .normalize_or_zero();
        let center = panel_center(&state);
        let along = center.dot(forward);
        assert!(
            (along - 1.4).abs() < 1e-3,
            "along={along} center={center:?}"
        );
        assert!((center - forward * along).length() < 1e-3);
        assert!(state.world_matrix.is_finite());
    }

    #[test]
    fn place_in_front_pitched_has_no_world_roll() {
        let mut state = SpatialLensState::default();
        let look = CameraLook {
            yaw: 0.7,
            pitch: 0.55,
        };
        place_in_front_of_eye(&mut state, eye_at_origin(), look, 1.4);
        let right = state
            .world_matrix
            .transform_vector3(Vec3::X)
            .normalize_or_zero();
        assert!(
            right.y.abs() < 1e-4,
            "local +X must stay horizontal (no roll), right={right:?}"
        );
    }

    #[test]
    fn place_in_front_near_nadir_stays_on_look_ray() {
        let mut state = SpatialLensState::default();
        let look = CameraLook {
            yaw: -0.5,
            pitch: -1.54,
        };
        place_in_front_of_eye(&mut state, eye_at_origin(), look, 1.4);
        let forward = Vec3::new(
            look.yaw.sin() * look.pitch.cos(),
            look.pitch.sin(),
            -look.yaw.cos() * look.pitch.cos(),
        )
        .normalize_or_zero();
        let center = panel_center(&state);
        let along = center.dot(forward);
        assert!((along - 1.4).abs() < 1e-3, "along={along}");
        assert!(state.world_matrix.is_finite());
    }

    #[test]
    fn material_and_light_schemas_decode_to_protocol_edit_field_ids() {
        use alchemy_protocol::edit_field_id;
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_POS_X),
            Some(edit_field_id::POS_X)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_MAT_SHADER),
            Some(edit_field_id::MATERIAL_SHADER)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_MAT_METALLIC),
            Some(edit_field_id::MATERIAL_METALLIC)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_MAT_ROUGHNESS),
            Some(edit_field_id::MATERIAL_ROUGHNESS)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_MAT_EMISSIVE + 2),
            Some(edit_field_id::MATERIAL_EMISSIVE_RGBA)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_LIGHT_KIND),
            Some(edit_field_id::LIGHT_KIND)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_LIGHT_RANGE),
            Some(edit_field_id::LIGHT_RANGE)
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_LIGHT_COLOR + 3),
            Some(edit_field_id::LIGHT_COLOR_RGBA)
        );
        assert_eq!(decode_inspector_field_binding(INSPECT_FIELD_READY), None);
        for id in [
            INSPECT_FIELD_MAT_SHADER,
            INSPECT_FIELD_MAT_METALLIC,
            INSPECT_FIELD_MAT_ROUGHNESS,
            INSPECT_FIELD_MAT_EMISSIVE,
            INSPECT_FIELD_LIGHT_KIND,
            INSPECT_FIELD_LIGHT_RANGE,
            INSPECT_FIELD_LIGHT_COLOR,
            INSPECT_ACTION_OPEN_ROOT,
            INSPECT_ACTION_CLEAR_HIERARCHY,
            INSPECT_FIELD_NAME,
            INSPECT_FIELD_ACTIVE,
        ] {
            assert_eq!(decode_hierarchy_binding(id), None);
        }
    }

    #[test]
    fn live_material_light_enum_click_and_scalar_drag_clamp() {
        let mut live = LiveMaterialLightState::default();
        assert_eq!(live.shader_kind, 0);
        assert!(live.apply_enum_click(INSPECT_FIELD_MAT_SHADER, Some(10)));
        assert_eq!(live.shader_kind, 1);
        assert!(live.apply_enum_click(INSPECT_FIELD_MAT_SHADER, Some(10)));
        assert_eq!(live.shader_kind, 0);

        assert_eq!(live.light_kind, 1);
        assert!(live.apply_enum_click(INSPECT_FIELD_LIGHT_KIND, Some(42)));
        assert_eq!(live.light_kind, 2);
        assert_eq!(live.light_entity_id, Some(42));

        assert!(live.apply_scalar_drag(INSPECT_FIELD_MAT_METALLIC, 0.5, 200.0));
        assert_eq!(live.metallic, 1.0);
        assert!(live.apply_scalar_drag(INSPECT_FIELD_MAT_ROUGHNESS, 0.2, -500.0));
        assert_eq!(live.roughness, 0.04);
        assert!(live.apply_scalar_drag(INSPECT_FIELD_LIGHT_RANGE, 10.0, -500.0));
        assert_eq!(live.light_range, 0.5);
        assert!(!live.apply_scalar_drag(INSPECT_FIELD_MAT_METALLIC, 0.5, f32::NAN));
    }
}
