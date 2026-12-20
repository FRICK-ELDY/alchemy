//! Component-driven spatial UIX engine (`Canvas` / `RectTransform` / `VerticalLayout` /
//! `HorizontalLayout` / `LayoutElement` / `Mask` / `Image` / `Text` / `Button` / `Checkbox` /
//! `Slider` / `ScrollRect` / `InteractionBlock`).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Shared [`UixEngine`] drives both room-synced `SceneStore` (`UixPoseSource::Shared`)
//!   and local non-network `SceneStore` (`UixPoseSource::Fixed`) through a unified API.
//! - SoA pre-allocated scratch buffers eliminate inter-frame heap allocations during layout and bake.
//! - Per-canvas Layout Dirty and Visual/Hover Dirty separation: hover-only and `Slider` drag preview
//!   updates leave layout untouched (`layout_rebuild_count` unchanged).
//! - Local volatile preview (`WorldUiVolatileState`) handles `Slider` drag and `ScrollRect` 2D
//!   scrolling with 0 network bytes, emitting a single signed `EditSetField` Commit on release.
//! - Laser/mouse hits map 3D ray → canvas 2D UV → top-most unclipped widget (`Button`, `Checkbox`,
//!   `Slider`, `ScrollRect`, `InteractionBlock`) with `LaserCursorKind` affordances.
//!
//! Non-guarantees:
//! - CSS Flexbox wrapping (`flex-wrap`), `GridLayout`, stencil-buffer non-rectangular masking,
//!   `NestedCanvas` compositing, or room-wide synchronized scroll positions.

#![forbid(unsafe_code)]

mod arbitration;
mod bake;
mod dirty;
mod engine;
mod hit;
mod interaction;
mod layout;
mod pose;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use arbitration::world_hit_is_same_canvas_panel;
pub use arbitration::{
    grab_suppressed_by_world_ui, world_ui_allows_interaction, world_ui_occluded_by_world_hit,
    WorldUiGateInput,
};
pub use bake::{WorldUiHoverState, WorldUiWidgetKind};
pub use engine::{UixEngine, UixPoseSource};
#[cfg(test)]
pub use hit::{can_interact_with_canvas, pick_world_ui_widget};
pub use hit::{
    find_scroll_rect_on_canvas, has_interactable_canvas_for_user,
    pick_nearest_world_ui_canvas_for_user, pick_world_ui_canvas_uv, pick_world_ui_widget_at_uv,
    pick_world_ui_widget_for_user, publish_world_ui_commit, WorldUiHit,
};
pub use interaction::{WorldUiCommit, WorldUiVolatileState};
#[cfg(test)]
pub use layout::{
    compute_arc_sector, compute_canvas_layout, ArcLayoutSpec, LaidOutNodes, LayoutScratch,
    UiRectPx, MAX_NODES_PER_CANVAS,
};
