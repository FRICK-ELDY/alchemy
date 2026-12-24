//! Per-canvas cached state (`BakedCanvas`) and interactive hit / hover structures.
//!
//! Guarantees:
//! - Retains laid-out SoA columns, emitted GPU primitives, widget hit rects, dirty signatures,
//!   and distance LOD hysteresis state per `Canvas` entity for zero-allocation reuse.

use alchemy_shared_sim::{ComponentId, EntityId};

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::LaserCursorKind;

use super::super::layout::{LaidOutNodes, SliderDirection, UiRectPx};

/// Hard ceiling on emitted [`GpuUiPrim`] items per `Canvas`.
pub const MAX_PRIMS_PER_CANVAS: usize = 4096;

/// Currently hovered / pressed UI widget state (for hover/press color feedback).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldUiHoverState {
    pub hovered_widget: Option<ComponentId>,
    pub pressed_widget: Option<ComponentId>,
}

impl WorldUiHoverState {
    /// True if either `hovered_widget` or `pressed_widget` matches `cid`.
    #[inline]
    pub fn references(self, cid: ComponentId) -> bool {
        self.hovered_widget == Some(cid) || self.pressed_widget == Some(cid)
    }
}

/// Interactive UIX widget kind stored in [`WidgetHitRect`] (s-868).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WorldUiWidgetKind {
    Button {
        current_pulse: u32,
    },
    Checkbox {
        checked: bool,
    },
    Slider {
        value: f32,
        min: f32,
        max: f32,
        whole_numbers: bool,
        direction: SliderDirection,
    },
    ScrollRect {
        horizontal: bool,
        vertical: bool,
        content_w: f32,
        content_h: f32,
        sensitivity: f32,
    },
    InteractionBlock {
        cursor_kind: LaserCursorKind,
    },
    /// Interactive single-line text input field (s-1119).
    TextField {
        read_only: bool,
        is_password: bool,
    },
    /// Full-canvas backdrop of an active `ModalOverlay` that blocks all rays behind it (s-1119).
    ModalBackdrop {
        close_on_backdrop: bool,
        z_order: u32,
    },
}

impl WorldUiWidgetKind {
    /// Context-sensitive 3D laser tip cursor affordance for this widget (s-868).
    #[inline]
    pub const fn cursor_kind(self) -> LaserCursorKind {
        match self {
            Self::Button { .. }
            | Self::Checkbox { .. }
            | Self::TextField { .. }
            | Self::ModalBackdrop { .. } => LaserCursorKind::Interaction,
            Self::Slider { .. } | Self::ScrollRect { .. } => LaserCursorKind::Slider,
            Self::InteractionBlock { cursor_kind } => cursor_kind,
        }
    }
}

/// Polar annular sector hit region in canvas virtual pixels (top-left origin, Y-down · s-869).
///
/// Angles follow the visual Y-up convention (`0 = +X right`, `PI/2 = +Y up / 12 o'clock`),
/// matching `instanced_prim.wgsl` (`UiPrimKind::OutlinedArc`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolarArcHit {
    pub center_x: f32,
    pub center_y: f32,
    pub inner_r_px: f32,
    pub outer_r_px: f32,
    pub mid_angle_rad: f32,
    pub half_sweep_rad: f32,
}

impl PolarArcHit {
    /// Full-circle half-sweep threshold matching `instanced_prim.wgsl` (`sd_outlined_arc`).
    const FULL_CIRCLE_HALF_SWEEP_RAD: f32 = 3.14149;

    /// True when canvas point `(u, v)` lies within the annular sector `[inner_r_px, outer_r_px]`
    /// and angular span `mid_angle_rad ± half_sweep_rad`.
    #[inline]
    pub fn contains(self, u: f32, v: f32) -> bool {
        if !u.is_finite()
            || !v.is_finite()
            || !self.center_x.is_finite()
            || !self.center_y.is_finite()
            || !self.mid_angle_rad.is_finite()
            || !self.inner_r_px.is_finite()
            || !self.outer_r_px.is_finite()
            || !self.half_sweep_rad.is_finite()
            || self.outer_r_px <= self.inner_r_px
            || self.inner_r_px < 0.0
            || self.half_sweep_rad <= 0.0
            || self.half_sweep_rad > core::f32::consts::PI + 1e-4
        {
            return false;
        }
        let dx = u - self.center_x;
        let dy = -(v - self.center_y);
        let r_sq = dx * dx + dy * dy;
        let min_sq = self.inner_r_px * self.inner_r_px;
        let max_sq = self.outer_r_px * self.outer_r_px;
        if r_sq < min_sq || r_sq > max_sq {
            return false;
        }
        if self.half_sweep_rad >= Self::FULL_CIRCLE_HALF_SWEEP_RAD || r_sq <= 1e-12 {
            return true;
        }
        let (sin_m, cos_m) = self.mid_angle_rad.sin_cos();
        let qx = dx * cos_m + dy * sin_m;
        let qy = (-dx * sin_m + dy * cos_m).abs();
        let (sin_h, cos_h) = self.half_sweep_rad.sin_cos();
        qy * cos_h <= qx * sin_h
    }
}

/// Interactive widget hit rectangle in canvas virtual pixels (top-left origin, Y-down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetHitRect {
    pub entity_id: EntityId,
    pub component_id: ComponentId,
    pub rect: UiRectPx,
    pub clip: UiRectPx,
    pub kind: WorldUiWidgetKind,
    /// Optional polar annular sector hit region (`OutlinedArc` + `Button` · s-869).
    pub polar_arc: Option<PolarArcHit>,
    /// Optional index into [`BakedCanvas::prims`] for O(1) hover/press color patching.
    pub prim_index: Option<usize>,
    /// Optional sibling `Image` component on the same entity (for restoring normal color).
    pub image_cid: Option<ComponentId>,
    /// Optional sibling `OutlinedArc` component on the same entity (for restoring normal color).
    pub outlined_arc_cid: Option<ComponentId>,
    /// Nearest enclosing `ScrollRect` component ID (for wheel scroll routing).
    pub scroll_parent: Option<ComponentId>,
}

/// Cached baked output and dirty/LOD state for one `Canvas` entity.
#[derive(Clone, Debug)]
pub struct BakedCanvas {
    pub entity_id: EntityId,
    pub interactable: bool,
    pub has_valid_pose: bool,
    pub base_width_m: f32,
    pub base_height_m: f32,
    /// Current distance LOD level (`0`, `1`, or `2`) with hysteresis retained across frames.
    pub lod_level: u32,
    pub layout_sig: u64,
    pub visual_sig: u64,
    pub has_layout_cache: bool,
    pub has_visual_cache: bool,
    pub has_tier2_glyphs: bool,
    pub header: GpuPanelHeader,
    pub layout: LaidOutNodes,
    pub prims: Vec<GpuUiPrim>,
    pub widgets: Vec<WidgetHitRect>,
}

impl Default for BakedCanvas {
    fn default() -> Self {
        Self {
            entity_id: 0,
            interactable: true,
            has_valid_pose: false,
            base_width_m: 0.0,
            base_height_m: 0.0,
            lod_level: 0,
            layout_sig: 0,
            visual_sig: 0,
            has_layout_cache: false,
            has_visual_cache: false,
            has_tier2_glyphs: false,
            header: GpuPanelHeader::default(),
            layout: LaidOutNodes::with_capacity(32),
            prims: Vec::with_capacity(64),
            widgets: Vec::with_capacity(16),
        }
    }
}

impl BakedCanvas {
    /// Reset logical state while retaining heap capacities for pooling reuse.
    pub(crate) fn reset_for_reuse(&mut self, entity_id: EntityId) {
        self.entity_id = entity_id;
        self.interactable = true;
        self.has_valid_pose = false;
        self.base_width_m = 0.0;
        self.base_height_m = 0.0;
        self.lod_level = 0;
        self.layout_sig = 0;
        self.visual_sig = 0;
        self.has_layout_cache = false;
        self.has_visual_cache = false;
        self.has_tier2_glyphs = false;
        self.header = GpuPanelHeader::default();
        self.layout.clear();
        self.prims.clear();
        self.widgets.clear();
    }

    /// True if any widget in this canvas is referenced by either `prev` or `next` hover state.
    #[inline]
    pub(crate) fn hover_affects_canvas(
        &self,
        prev: WorldUiHoverState,
        next: WorldUiHoverState,
    ) -> bool {
        self.widgets
            .iter()
            .any(|w| prev.references(w.component_id) || next.references(w.component_id))
    }

    /// True if this canvas contains a `Slider` or `ScrollRect` matching `cid`.
    #[inline]
    pub(crate) fn contains_widget(&self, cid: ComponentId) -> bool {
        self.widgets.iter().any(|w| w.component_id == cid)
    }
}
