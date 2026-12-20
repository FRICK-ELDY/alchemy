//! Component-driven spatial UIX engine (`Canvas` / `RectTransform` / `VerticalLayout` /
//! `HorizontalLayout` / `LayoutElement` / `Mask` / `Image` / `Text` / `Button`).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Shared [`UixEngine`] drives both room-synced `SceneStore` (`UixPoseSource::DisplayFrame`)
//!   and local non-network `SceneStore` (`UixPoseSource::Fixed`) through a unified API.
//! - SoA pre-allocated scratch buffers eliminate inter-frame heap allocations during layout and bake.
//! - Per-canvas Layout Dirty and Visual/Hover Dirty separation: hover-only changes patch affected
//!   button primitives in place with zero layout recomputation.
//! - 2-pass `VerticalLayout` / `HorizontalLayout` + `LayoutElement` (Min/Preferred/Flexible/`IgnoreLayout`),
//!   0-DrawCall `Mask` (`clip_rect` intersection + `ShowMaskGraphic`), and 3-tier distance LOD
//!   (`LOD0` / `LOD1` / `LOD2`) with fail-closed resource ceilings.
//! - Laser/mouse hits map 3D ray → canvas 2D UV → `Button` for signed `EditSetField(UI_BUTTON_PULSE)`.
//!
//! Non-guarantees:
//! - CSS Flexbox wrapping (`flex-wrap`), `GridLayout`, stencil-buffer non-rectangular masking,
//!   `NestedCanvas` compositing, scrolling (`ScrollRect`), or arbitrary sprite textures.

#![forbid(unsafe_code)]

mod bake;
mod dirty;
mod engine;
mod hit;
mod layout;

#[cfg(test)]
mod tests;

pub use bake::WorldUiHoverState;
pub use engine::{UixEngine, UixPoseSource};
pub use hit::{pick_world_ui_button, publish_world_ui_button_click, WorldUiButtonHit};
#[cfg(test)]
pub use layout::{
    compute_canvas_layout, LaidOutNodes, LayoutScratch, UiRectPx, MAX_NODES_PER_CANVAS,
};
