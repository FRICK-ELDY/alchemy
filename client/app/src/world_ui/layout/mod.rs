//! Pure-Rust SoA 2-pass 2D layout solver for `Canvas` subtrees (Canvas space: top-left origin, Y-down).
//!
//! Guarantees:
//! - Deterministic DFS traversal sorted by `EntityId` with cycle protection and hard ceilings
//!   ([`MAX_NODES_PER_CANVAS`], [`MAX_UI_TREE_DEPTH`]).
//! - Zero inter-frame heap allocation when callers reuse [`LayoutScratch`] and [`LaidOutNodes`].
//! - Respects `NODE_ACTIVE = false` by skipping inactive subtrees and skips nested `Canvas` roots.
//! - Resolves `RectTransform` anchors/offsets, 2-pass `VerticalLayout` / `HorizontalLayout` with
//!   `LayoutElement` (Min / Preferred / Flexible / `IgnoreLayout`), deterministic `GridLayout`,
//!   `ContentSizeFitter`, `ModalOverlay` Z-order propagation, and `Mask` (`clip_rect`
//!   intersection propagation + `ShowMaskGraphic`).
//!
//! Non-guarantees:
//! - CSS Flexbox multi-line wrapping (`flex-wrap`) or stencil-buffer non-rectangular masking.

mod arc;
mod grid;
mod phase_b_spec;
mod soa;
mod solver;
mod spec;
mod stack;

pub use arc::ResolvedArcSector;
#[cfg(test)]
pub use arc::{compute_arc_sector, ArcLayoutSpec};
pub use phase_b_spec::compute_slider_value;
pub(crate) use phase_b_spec::{read_modal_overlay_spec_by_cid, read_text_field_spec_by_cid};
pub use soa::{
    LaidOutNodes, LayoutScratch, SliderDirection, UiRectPx, MAX_NODES_PER_CANVAS,
    MAX_UI_TREE_DEPTH, MAX_WORLD_UI_CANVASES,
};
#[cfg(test)]
pub use solver::compute_canvas_layout;
pub use solver::compute_canvas_layout_with_scroll;
pub(crate) use spec::{
    first_enabled_component, is_node_active, read_interaction_block_spec_by_cid,
    read_scroll_rect_spec_by_cid, read_slider_spec_by_cid,
};
