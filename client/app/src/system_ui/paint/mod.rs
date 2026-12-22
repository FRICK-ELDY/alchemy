//! Dash / LayoutTree paint → PaintList → GpuUiPrim (x00f8 S2 / foundation F2·F4 / x00ff / x0100).
//!
//! Guarantees: pure conversion; Rect / Label / Icon; **scissor `clip` preserved** into GPU
//! `clip_rect`; ASCII Tier-1 via `alchemy_ui_text`; Tier2 when given a
//! [`alchemy_ui_text::Tier2Atlas`] (x00fe); GPU prim spans for S4 partial upload;
//! [`append_adapted_layout`] to compose chrome + page (x00ff).
//!
//! Dash chrome / enter / page and Context radial build [`AdaptedLayout`] directly via
//! [`AdaptedViewBuilder`] (x0100). Spatial Lens uses the same path with DirectNumber /
//! glass payload sidecars (x0103). [`adapt_layout_tree`] remains for tests / LayoutTree fixtures.
//!
//! Non-guarantees:
//! - **PNG icon atlas** — only mapped icon names (`close` / `link` / `server` / …)
//!   get MSDF; other Dash PNG names stay muted flat rect placeholders
//! - PaintList `PrimRange` == GPU prim count (GlyphRun expands; see [`GpuPrimSpan`])
//!
//! Dash chrome+page GPU pack skips CPU paint on clean frames via [`crate::system_ui::DashPackKey`]
//! (issue #316). Dash and boards use separate Tier2 atlases so KB/Context `begin_frame`
//! cannot unpin Dash CJK. Context / KB / candidates still pack every time they draw.
//!
//! # Hit input (F4 / x00ff)
//! Dash chrome / enter / page: [`AdaptedHit`] on [`AdaptedLayout`]. [`crate::system_ui::SystemUi`]
//! merges page then chrome (reverse within each); enter clears the page overlay so Cancel stays
//! on top.
//!
//! # Coordinates
//! Canvas space is **top-left / y-down**. `GpuUiPrim` boards are **bottom-left / y-up**.
//! [`pack_paint_to_gpu`] flips Y with panel size.
//!
//! # Radii
//! [`AdaptedViewBuilder::push_rect`] uses **radius 0** (flat). Prefer
//! [`AdaptedViewBuilder::push_rect_styled`] with G0 `card_payload` / `control_payload`
//! for Dash content glass (x0130).

#![forbid(unsafe_code)]

#[cfg(test)]
mod adapt_test;
mod builder;
mod gpu_pack;
mod model;

#[cfg(test)]
pub use self::adapt_test::adapt_layout_tree;
pub use self::builder::AdaptedViewBuilder;
pub use self::gpu_pack::pack_paint_to_gpu;
pub(crate) use self::model::to_ui_color;
#[allow(unused_imports)] // public re-export matching pre-split paint surface
pub use self::model::{
    append_adapted_layout, flip_y, snap_adapted_layout_pixels, snap_xywh_pixels, AdaptedHit,
    AdaptedLayout, DirectNumberRun, DrawMeta, GpuPrimSpan, LabelRun, LabelText,
};

#[cfg(test)]
mod tests;
