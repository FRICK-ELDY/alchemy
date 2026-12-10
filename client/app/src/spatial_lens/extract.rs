//! Hierarchy / Inspector → AdaptedLayout view → GpuUiPrim (x00bb–x00f4 / x0103 F5.1).
//!
//! Guarantees: viewport-window extract only; DirectNumber pose fields without String;
//! short ASCII MsdfGlyph labels (Tier-1 Static MSDF); selected_row scrub when row is not live;
//! scroll clamp to non-empty window; Inspector POS scrub draft preview (x00f2);
//! SoftLease chrome (`LK` + holder; mine/other color · x00f3);
//! multi-axis draft_xyz + 2D scrub (x00f4); paint keys carry `binding_id` for [`pick_panel`] (x0103).
//!
//! Paint contract types live in `system_ui::paint` (Dash + Lens consumer). Input remains
//! `GpuUiPrim.binding_id` / [`crate::spatial_lens::hit`]; AdaptedHit is not wired for Lens.
//!
//! Non-guarantees: CJK labels; Grab release pose Commit;
//! WorldRoot sync; Lens-side collapse toggle (collapse set is shared with Settings; Lens MVP reads only);
//! true UiBuilder stack layout; AdaptedHit-driven Lens input; XR Personal Lens wiring.

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

use super::glass::{
    card_payload, control_payload, shell_payload, shell_rect_inset, ACCENT, CARD_FILL, CHROME_FILL,
    CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, DANGER, MUTED, ROW_SELECT, SHELL_BORDER, SHELL_FILL,
    TEXT,
};
use super::lod::update_panel_lod;
use super::msdf::{push_ascii_glyphs, AsciiGlyphBlit, MSDF_ADVANCE_SCALE};
use super::prim::{
    pack_direct_number, pack_panel_kind, pack_rgba8, GpuPanelHeader, GpuUiPrim, UiPrimKind,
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

/// In-flight horizontal scalar scrub for Material / Light Float fields (R1-5).
#[derive(Clone, Copy, Debug)]
pub struct InspectorScalarScrub {
    pub field_binding: u32,
    pub start_u: f32,
    pub base_value: f32,
}

/// True when `binding` is a Material/Light Float slider binding editable by horizontal drag (R1-5).
pub fn is_inspector_mat_light_binding(binding: u32) -> bool {
    matches!(
        binding,
        INSPECT_FIELD_MAT_METALLIC | INSPECT_FIELD_MAT_ROUGHNESS | INSPECT_FIELD_LIGHT_RANGE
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
    pub hierarchy_scroll: usize,
    pub hierarchy_window: usize,
    pub selected_row: Option<u32>,
    pub hovered_binding: u32,
    /// In-flight POS scrub (None when idle).
    pub scrub: Option<InspectorScrub>,
    /// In-flight Material/Light scalar scrub (R1-5).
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

impl Default for SpatialLensState {
    fn default() -> Self {
        Self {
            visible: false,
            world_matrix: Mat4::from_translation(Vec3::new(0.0, 1.4, -1.5)),
            width_px: 420.0,
            height_px: 520.0,
            width_m: 0.84,
            height_m: 1.04,
            hierarchy_scroll: 0,
            hierarchy_window: 12,
            selected_row: None,
            hovered_binding: 0,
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
}

/// Binding id layout: `1 + row_id` for hierarchy rows; `0x8000_0000 | field` for inspector.
pub fn hierarchy_binding(row_id: u32) -> u32 {
    row_id.saturating_add(1)
}

pub fn decode_hierarchy_binding(binding: u32) -> Option<u32> {
    if binding == 0 || (binding & 0x8000_0000) != 0 {
        None
    } else {
        Some(binding - 1)
    }
}

pub const INSPECT_FIELD_POS_X: u32 = 0x8000_0001;
pub const INSPECT_FIELD_POS_Y: u32 = 0x8000_0002;
pub const INSPECT_FIELD_POS_Z: u32 = 0x8000_0003;
pub const INSPECT_FIELD_READY: u32 = 0x8000_0004;

/// Meters of world translation per Lens UV pixel while scrubbing (x00f2).
pub const INSPECTOR_SCRUB_M_PER_PX: f64 = 0.01;

/// UV px dead-zone for secondary-axis (Δv) dirty; primary uses only `f64::EPSILON` (x00f4).
pub const INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX: f64 = 2.0;

/// Built-in Transform Position schema descriptor (R0-3).
const TRANSFORM_POS_DESC: crate::spatial_lens::property_schema::PropertyDescriptor =
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_POS_X,
        label: "Pos",
        kind: crate::spatial_lens::property_schema::PropertyKind::Vec3 {
            decimals: 3,
            axis_labels: ["X", "Y", "Z"],
        },
        edit_field_ids: &[
            alchemy_protocol::edit_field_id::POS_X,
            alchemy_protocol::edit_field_id::POS_Y,
            alchemy_protocol::edit_field_id::POS_Z,
        ],
    };

/// Built-in Transform Readiness schema descriptor (read-only; R0-3).
const TRANSFORM_READY_DESC: crate::spatial_lens::property_schema::PropertyDescriptor =
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_READY,
        label: "R",
        kind: crate::spatial_lens::property_schema::PropertyKind::Float {
            decimals: 0,
            min: 0.0,
            max: f64::MAX,
        },
        edit_field_ids: &[],
    };

const TRANSFORM_SCHEMA: &[crate::spatial_lens::property_schema::PropertyDescriptor] =
    &[TRANSFORM_POS_DESC, TRANSFORM_READY_DESC];

/// Inspector binding IDs for Material component properties (R1-4; MSB `0x8000_0000` set).
pub const INSPECT_FIELD_MAT_SHADER: u32 = 0x8000_0100;
pub const INSPECT_FIELD_MAT_METALLIC: u32 = 0x8000_0101;
pub const INSPECT_FIELD_MAT_ROUGHNESS: u32 = 0x8000_0102;
pub const INSPECT_FIELD_MAT_EMISSIVE: u32 = 0x8000_0110;

/// Built-in Material component schema descriptors (R1-4).
pub const MATERIAL_SCHEMA: &[crate::spatial_lens::property_schema::PropertyDescriptor] = &[
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_SHADER,
        label: "Shader",
        kind: crate::spatial_lens::property_schema::PropertyKind::Enum {
            variants: &["PBS", "Toon"],
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_SHADER],
    },
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_METALLIC,
        label: "Metal",
        kind: crate::spatial_lens::property_schema::PropertyKind::Float {
            decimals: 2,
            min: 0.0,
            max: 1.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_METALLIC],
    },
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_ROUGHNESS,
        label: "Rough",
        kind: crate::spatial_lens::property_schema::PropertyKind::Float {
            decimals: 2,
            min: 0.04,
            max: 1.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_ROUGHNESS],
    },
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_EMISSIVE,
        label: "Emissive",
        kind: crate::spatial_lens::property_schema::PropertyKind::Color,
        edit_field_ids: &[
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
        ],
    },
];

/// Inspector binding IDs for Light component properties (R1-4; MSB `0x8000_0000` set).
pub const INSPECT_FIELD_LIGHT_KIND: u32 = 0x8000_0200;
pub const INSPECT_FIELD_LIGHT_RANGE: u32 = 0x8000_0201;
pub const INSPECT_FIELD_LIGHT_COLOR: u32 = 0x8000_0210;

/// Built-in Light component schema descriptors (R1-4).
pub const LIGHT_SCHEMA: &[crate::spatial_lens::property_schema::PropertyDescriptor] = &[
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_KIND,
        label: "Light",
        kind: crate::spatial_lens::property_schema::PropertyKind::Enum {
            variants: &["None", "Dir", "Point", "Spot"],
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::LIGHT_KIND],
    },
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_RANGE,
        label: "Range",
        kind: crate::spatial_lens::property_schema::PropertyKind::Float {
            decimals: 2,
            min: 0.1,
            max: 500.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::LIGHT_RANGE],
    },
    crate::spatial_lens::property_schema::PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_COLOR,
        label: "LColor",
        kind: crate::spatial_lens::property_schema::PropertyKind::Color,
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
    crate::spatial_lens::property_schema::decode_schema_edit_field(TRANSFORM_SCHEMA, binding)
}

/// Map any Inspector binding (Transform / Material / Light) → wire `edit_field_id::*` (R1-4).
#[allow(dead_code)] // Consumed by Inspector component panels.
pub fn decode_inspector_field_binding(binding: u32) -> Option<u32> {
    use crate::spatial_lens::property_schema::decode_schema_edit_field;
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

const ROW_H: f32 = 28.0;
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

/// Build Personal Lens paint+hit in canvas y-down (Dash-parity · x0103).
///
/// Clamps scroll inside the same walk: if the window is empty and scroll > 0,
/// decrements and retries. Returns how many hierarchy rows were emitted.
pub fn build_lens_view(
    out: &mut AdaptedLayout,
    state: &mut SpatialLensState,
    epoch: &EpochViewState,
) -> usize {
    out.clear();
    if !state.visible {
        return 0;
    }

    let rows: Vec<HierarchyRowView> = loop {
        let rows = hierarchy_panel_rows(epoch, state.hierarchy_scroll, state.hierarchy_window);
        if !rows.is_empty() || state.hierarchy_scroll == 0 {
            break rows;
        }
        state.hierarchy_scroll -= 1;
    };
    let row_count = rows.len();

    let border = SHELL_BORDER.packed();
    let pad = content_pad();
    let chrome_h = 32.0;
    let w = state.width_px;
    let h = state.height_px;
    // G0: active glow = laser/hover on this front-most board (Lens danger ②).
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

    let chrome_y = pad;
    let (chrome_fill, chrome_border, lease_label) = match state.soft_lease {
        Some(SoftLeaseChrome { is_mine: true, .. }) => (CHROME_FILL, ACCENT.packed(), ACCENT),
        Some(SoftLeaseChrome { is_mine: false, .. }) => (CONTROL_DANGER, DANGER.packed(), DANGER),
        None => (CHROME_FILL, border, MUTED),
    };
    let chrome_rect = LayoutRect::new(pad, chrome_y, w - 2.0 * pad, chrome_h);
    view.push_rect_bound(
        0,
        chrome_rect,
        layout_color(chrome_fill),
        Some(control_payload()),
        Some(chrome_border),
    );
    view.push_label_bound(
        0,
        LayoutRect::new(pad + 8.0, chrome_y + 6.0, 32.0, 20.0),
        LabelText::Static("ID"),
        layout_color(TEXT),
        label_scale(20.0),
        Some(MSDF_ADVANCE_SCALE),
    );
    let title_val = state
        .selected_row
        .and_then(|row| {
            epoch
                .snapshots
                .load_curr()
                .owner_scope
                .get(row as usize)
                .copied()
        })
        .map(f64::from)
        .unwrap_or(-1.0);
    view.push_direct_number(
        0,
        LayoutRect::new(pad + 40.0, chrome_y + 4.0, 120.0, 24.0),
        layout_color(TEXT),
        title_val,
        0,
    );
    if let Some(lease) = state.soft_lease {
        let lk_x = pad + 170.0;
        view.push_label_bound(
            0,
            LayoutRect::new(lk_x, chrome_y + 6.0, 32.0, 20.0),
            LabelText::Static("LK"),
            layout_color(lease_label),
            label_scale(20.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        // Zero-String: DirectNumber is f64-scaled int; chrome shows **lower 32 bits only**.
        // Distinct FNV actor_ids that collide in the low 32 bits look identical here
        // (full u64 / Presence name is non-guarantee · x00f3).
        let holder_lo = (lease.holder_actor_id & 0xffff_ffff) as f64;
        view.push_direct_number(
            0,
            LayoutRect::new(lk_x + 36.0, chrome_y + 4.0, 160.0, 24.0),
            layout_color(lease_label),
            holder_lo,
            0,
        );
    }

    let mut y = chrome_y + chrome_h + pad;
    for row in &rows {
        let binding = hierarchy_binding(row.row_id);
        let indent = pad + (row.depth as f32) * 14.0;
        let fill = if state.selected_row == Some(row.row_id) {
            ROW_SELECT
        } else if state.hovered_binding == binding {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        let row_rect = LayoutRect::new(indent, y, w - indent - pad, ROW_H - 2.0);
        view.push_rect_bound(
            binding,
            row_rect,
            layout_color(fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_direct_number(
            binding,
            LayoutRect::new(indent + 8.0, y + 2.0, 100.0, ROW_H - 6.0),
            layout_color(TEXT),
            f64::from(row.entity_id),
            0,
        );
        y += ROW_H;
    }

    y += pad;
    let card_bottom = h - pad;
    let card_h = (card_bottom - y).max(pad);
    view.push_rect_bound(
        0,
        LayoutRect::new(pad, y, w - 2.0 * pad, card_h),
        layout_color(CARD_FILL),
        Some(card_payload()),
        Some(border),
    );

    if let Some(row_id) = state.selected_row {
        let draft = state.scrub.as_ref().filter(|s| s.row == row_id);
        push_inspector_fields(
            &mut view,
            epoch,
            row_id,
            y,
            w,
            h,
            draft,
            &state.live_mat_light,
        );
    }

    row_count
}

#[allow(clippy::too_many_arguments)]
fn push_inspector_fields(
    view: &mut AdaptedViewBuilder<'_>,
    epoch: &EpochViewState,
    row_id: u32,
    card_top: f32,
    width_px: f32,
    height_px: f32,
    draft: Option<&InspectorScrub>,
    live: &LiveMaterialLightState,
) {
    let faces = epoch.snapshots.load_pair();
    let idx = row_id as usize;
    if !row_is_live(epoch, row_id) {
        return;
    }
    let Some(xf) = faces.curr.world_transforms.get(idx) else {
        return;
    };
    let ready = faces
        .curr
        .readiness
        .get(idx)
        .map(|m| m.0 as f64)
        .unwrap_or(0.0);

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

    use crate::spatial_lens::property_schema::{
        emit_schema_rows, PropertyRow, PropertyValue, SchemaLayoutMetrics,
    };
    let rows = [
        PropertyRow {
            desc: &TRANSFORM_POS_DESC,
            value: PropertyValue::Vec3([px, py, pz]),
        },
        PropertyRow {
            desc: &TRANSFORM_READY_DESC,
            value: PropertyValue::Float(ready),
        },
        PropertyRow {
            desc: &MATERIAL_SCHEMA[0], // Shader (PBS / Toon)
            value: PropertyValue::Enum(live.shader_kind as usize),
        },
        PropertyRow {
            desc: &MATERIAL_SCHEMA[1], // Metallic
            value: PropertyValue::Float(live.metallic as f64),
        },
        PropertyRow {
            desc: &MATERIAL_SCHEMA[2], // Roughness
            value: PropertyValue::Float(live.roughness as f64),
        },
        PropertyRow {
            desc: &LIGHT_SCHEMA[0], // Light (None / Dir / Point / Spot)
            value: PropertyValue::Enum(live.light_kind as usize),
        },
        PropertyRow {
            desc: &LIGHT_SCHEMA[1], // Range
            value: PropertyValue::Float(live.light_range as f64),
        },
    ];
    emit_schema_rows(
        view,
        &rows,
        SchemaLayoutMetrics {
            card_top,
            width_px,
            height_px,
            pad: content_pad(),
            row_h: ROW_H,
            text_color: layout_color(TEXT),
            label_scale: label_scale(ROW_H - 8.0),
            advance_scale: MSDF_ADVANCE_SCALE,
        },
    );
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
    fn pack_lens_emits_hierarchy_and_inspector_numbers() {
        let epoch = epoch_with_one_row();
        let mut state = SpatialLensState {
            visible: true,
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
            selected_row: Some(0),
            ..Default::default()
        };
        let mut view = AdaptedLayout::default();
        let n = build_lens_view(&mut view, &mut state, &epoch);
        assert_eq!(n, 1);
        let pad = content_pad();
        let chrome_h = 32.0;
        assert_eq!(
            view.paint
                .prims
                .iter()
                .find(|p| {
                    p.kind == PaintKind::Rect && p.rect[1] == pad && p.rect[3] == chrome_h
                })
                .map(|p| p.rect[1]),
            Some(pad),
            "chrome top = content pad (canvas y-down)"
        );
        let first_row_y = pad + chrome_h + pad;
        assert!(
            view.paint.prims.iter().any(|p| {
                p.kind == PaintKind::Rect
                    && p.key.0 == hierarchy_binding(0)
                    && (p.rect[1] - first_row_y).abs() < 1e-3
            }),
            "hierarchy row Y should sit below chrome"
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
        let inspect_y0 = first_row_y + ROW_H + pad + pad;
        assert!(
            view.paint.prims.iter().any(|p| {
                p.kind == PaintKind::DirectNumber
                    && p.key.0 == INSPECT_FIELD_POS_X
                    && (p.rect[1] - inspect_y0).abs() < 1e-3
            }),
            "Inspector X field Y regression"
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
        // Selection alone keeps idle glow; inset always active-sized (no hover jump).
        assert_eq!(shell.payload, shell_payload(false));
        // Symmetric inset: canvas→board flip is nearly bit-identical; measured y drift ~3e-5.
        const SHELL_EPS: f32 = 1e-4;
        for i in 0..4 {
            assert!(
                (shell.rect[i] - expected_rect[i]).abs() < SHELL_EPS,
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
        for i in 0..4 {
            assert!(
                (shell.rect[i] - expected_rect[i]).abs() < SHELL_EPS,
                "active shell.rect[{i}] drift"
            );
        }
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
            selected_row: Some(0),
            ..Default::default()
        };
        let mut headers = Vec::new();
        let mut prims = Vec::new();
        pack_personal_lens(&mut state, &epoch, &mut headers, &mut prims);
        let msdf: Vec<_> = prims.iter().filter(|p| unpack_is_msdf(p)).collect();
        // "ID" (2) + X/Y/Z/R labels (4) minimum when inspector open.
        assert!(msdf.len() >= 6, "msdf_n={}", msdf.len());
        // Decoration must not steal laser hits from DirectNumber fields.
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
        let msdf: Vec<_> = prims.iter().filter(|p| unpack_is_msdf(p)).collect();
        // "ID" (2) + "LK" (2) + inspector labels.
        assert!(msdf.len() >= 8, "msdf_n={}", msdf.len());
        // Lower 32 bits of holder as DirectNumber.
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
        // yaw=0,pitch=0 → forward=-Z → face=+Z (parallel to local +Z).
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
        // Shortest-arc facing would tilt local +X off the horizon; we must not.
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
        // Out-of-range offsets must not match.
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_MAT_EMISSIVE + 4),
            None
        );
        assert_eq!(
            decode_inspector_field_binding(INSPECT_FIELD_LIGHT_COLOR + 4),
            None
        );
        // Inspector bindings must never collide with hierarchy row bindings (MSB 0x8000_0000).
        for id in [
            INSPECT_FIELD_MAT_SHADER,
            INSPECT_FIELD_MAT_METALLIC,
            INSPECT_FIELD_MAT_ROUGHNESS,
            INSPECT_FIELD_MAT_EMISSIVE,
            INSPECT_FIELD_LIGHT_KIND,
            INSPECT_FIELD_LIGHT_RANGE,
            INSPECT_FIELD_LIGHT_COLOR,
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
