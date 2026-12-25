//! Shared low-level paint primitives & GPU packing (`PaintList` → `GpuUiPrim`).
//!
//! Guarantees: pure conversion; Rect / Label / Icon; **scissor `clip` preserved** into GPU
//! `clip_rect`; ASCII Tier-1 via `alchemy_ui_text`; Tier2 when given a
//! [`alchemy_ui_text::Tier2Atlas`] (x00fe); GPU prim spans for S4 partial upload.
//!
//! Since `s-1120`, Dash (`system_ui/dash/` & `system_ui/dash_panel/`) no longer uses
//! [`AdaptedLayout`] or [`AdaptedViewBuilder`]; Dash builds `DashLayer` and runs through
//! `world_ui::UixEngine`, calling only [`pack_slices_to_gpu`] from this module.
//! [`AdaptedLayout`] / [`AdaptedViewBuilder`] / [`pack_board_layout`] /
//! [`pack_screen_overlay_layout`] remain isolated here strictly for non-Dash tools and overlays
//! (`spatial_lens/`, `code_editor/`, `node_browser/`, `hud_{help,toast}.rs`,
//! `virtual_keyboard/paint.rs`, `nameplate/mod.rs`, `ime_candidates.rs`, `overlay_ime.rs`).
//!
//! Non-guarantees:
//! - **PNG icon atlas** — only mapped icon names (`close` / `link` / `server` / …)
//!   get MSDF; other PNG names stay muted flat rect placeholders
//! - PaintList `PrimRange` == GPU prim count (GlyphRun expands; see [`GpuPrimSpan`])
//!
//! Dash and non-Dash boards use separate Tier2 atlases so KB/tool `begin_frame`
//! cannot unpin Dash CJK. Non-Dash boards pack every time they draw.
//!
//! # Coordinates
//! Canvas space is **top-left / y-down**. `GpuUiPrim` boards are **bottom-left / y-up**.
//! [`pack_slices_to_gpu`] / [`pack_paint_to_gpu`] flip Y with panel size.
//!
//! # Radii
//! [`AdaptedViewBuilder::push_rect`] uses **radius 0** (flat). Prefer
//! [`AdaptedViewBuilder::push_rect_styled`] with G0 `card_payload` / `control_payload`
//! for Dash content glass (x0130).

#![forbid(unsafe_code)]

#[cfg(test)]
mod adapt_test;
mod board_pack;
mod builder;
mod gpu_pack;
mod model;

#[cfg(test)]
pub use self::adapt_test::adapt_layout_tree;
pub use self::board_pack::{pack_board_layout, pack_screen_overlay_layout};
pub use self::builder::AdaptedViewBuilder;
pub use self::gpu_pack::{pack_paint_to_gpu, pack_slices_to_gpu};
pub(crate) use self::model::to_ui_color;
#[cfg(test)]
pub use self::model::{append_adapted_layout, snap_adapted_layout_pixels};
#[allow(unused_imports)] // public re-export matching pre-split paint surface
pub use self::model::{
    flip_y, snap_xywh_pixels, AdaptedHit, AdaptedLayout, DirectNumberRun, DrawMeta, GpuPrimSpan,
    LabelRun, LabelText,
};

#[cfg(test)]
mod tests;
