//! World-space component-driven UI (`UiCanvas` / `UiRect` / `UiLayout` / `UiImage` / `UiText` / `UiButton`).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Each live enabled `UiCanvas` bakes into a single `GpuPanelHeader` (1 OBB board = 1 DrawCall)
//!   with dirty-gated 2D layout and fail-closed resource ceilings (`MAX_WORLD_UI_CANVASES`,
//!   `MAX_NODES_PER_CANVAS`, `MAX_UI_TREE_DEPTH`, `MAX_PRIMS_PER_CANVAS`).
//! - Laser/mouse hits map 3D ray → canvas 2D UV → `UiButton` (`entity_id`, `component_id`,
//!   `current_pulse`) for signed `EditSetField(UI_BUTTON_PULSE)` submission.
//!
//! Non-guarantees:
//! - Full CSS Flexbox wrapping, scrolling (`UiScroll`), or arbitrary sprite textures (Phase 2+).

#![forbid(unsafe_code)]

mod bake;
mod hit;
mod layout;

#[cfg(test)]
mod tests;

pub use bake::{WorldUiCache, WorldUiHoverState};
pub use hit::{pick_world_ui_button, publish_world_ui_button_click, WorldUiButtonHit};
#[cfg(test)]
pub use layout::{compute_canvas_layout, UiRectPx, MAX_NODES_PER_CANVAS};
