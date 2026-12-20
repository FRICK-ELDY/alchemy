//! Per-canvas cached state (`BakedCanvas`) and interactive hit / hover structures.
//!
//! Guarantees:
//! - Retains laid-out SoA columns, emitted GPU primitives, button hit rects, dirty signatures,
//!   and distance LOD hysteresis state per `Canvas` entity for zero-allocation reuse.

use alchemy_shared_sim::{ComponentId, EntityId};

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};

use super::super::layout::{LaidOutNodes, UiRectPx};

/// Hard ceiling on emitted [`GpuUiPrim`] items per `Canvas`.
pub const MAX_PRIMS_PER_CANVAS: usize = 1024;

/// Currently hovered / pressed UI button state (for button color feedback).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldUiHoverState {
    pub hovered_button: Option<ComponentId>,
    pub pressed_button: Option<ComponentId>,
}

impl WorldUiHoverState {
    /// True if either `hovered_button` or `pressed_button` matches `cid`.
    #[inline]
    pub fn references(self, cid: ComponentId) -> bool {
        self.hovered_button == Some(cid) || self.pressed_button == Some(cid)
    }
}

/// Interactive `Button` hit rectangle in canvas virtual pixels (top-left origin, Y-down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonHitRect {
    pub entity_id: EntityId,
    pub component_id: ComponentId,
    pub rect: UiRectPx,
    pub clip: UiRectPx,
    pub current_pulse: u32,
    /// Optional index into [`BakedCanvas::prims`] for O(1) hover/press color patching.
    pub prim_index: Option<usize>,
    /// Optional sibling `Image` component on the same entity (for restoring normal color).
    pub image_cid: Option<ComponentId>,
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
    pub buttons: Vec<ButtonHitRect>,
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
            buttons: Vec::with_capacity(8),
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
        self.buttons.clear();
    }

    /// True if any button in this canvas is referenced by either `prev` or `next` hover state.
    #[inline]
    pub(crate) fn hover_affects_canvas(
        &self,
        prev: WorldUiHoverState,
        next: WorldUiHoverState,
    ) -> bool {
        self.buttons
            .iter()
            .any(|b| prev.references(b.component_id) || next.references(b.component_id))
    }
}
