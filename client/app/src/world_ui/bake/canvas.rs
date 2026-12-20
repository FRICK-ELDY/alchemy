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
pub const MAX_PRIMS_PER_CANVAS: usize = 1024;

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
}

impl WorldUiWidgetKind {
    /// Context-sensitive 3D laser tip cursor affordance for this widget (s-868).
    #[inline]
    pub const fn cursor_kind(self) -> LaserCursorKind {
        match self {
            Self::Button { .. } | Self::Checkbox { .. } => LaserCursorKind::Interaction,
            Self::Slider { .. } | Self::ScrollRect { .. } => LaserCursorKind::Slider,
            Self::InteractionBlock { cursor_kind } => cursor_kind,
        }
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
    /// Optional index into [`BakedCanvas::prims`] for O(1) hover/press color patching.
    pub prim_index: Option<usize>,
    /// Optional sibling `Image` component on the same entity (for restoring normal color).
    pub image_cid: Option<ComponentId>,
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
