//! Dirty-gated `UiCanvas` baker producing `GpuPanelHeader` + `GpuUiPrim` slices for `SpatialLensGpu`.
//!
//! Guarantees:
//! - Skips layout and primitive rebuild when `(scene.mutation_rev(), scene.len(), max_lamport, first_canvas_id)`
//!   and [`WorldUiHoverState`] are unchanged (and no Tier-2 atlas re-pin is required), updating only
//!   `world_matrix` and entity scale from the per-frame `DisplayFrame` poses.
//! - Re-pins Tier-2 glyphs whenever `boards_tier2_begun` advances the `Tier2Atlas` epoch and any
//!   baked canvas contains Tier-2 glyphs; omits partially-missing glyph runs fail-closed when
//!   `layout.omitted_glyphs > 0`.
//! - Omits canvases that lack a valid pose in `DisplayFrame` (fail-closed; never flashes at origin).
//! - Caps baked canvases at `MAX_WORLD_UI_CANVASES` and prims per canvas at
//!   `cache::MAX_PRIMS_PER_CANVAS`.
//! - Supports both Tier-1 ASCII MSDF (`push_ascii_glyphs`) and Tier-2 CJK dynamic atlas
//!   (`Tier2Atlas::layout_glyphs`) with Left/Center/Right alignment.
//!
//! Non-guarantees:
//! - Multi-line text wrapping or DirectNumber shader expansion (Phase 2+).

mod cache;
mod emit;

pub use cache::{BakedWorldCanvas, WorldUiCache, WorldUiHoverState};
