//! Cached canvas baking, 64B `GpuUiPrim` emission, and O(1) hover visual patching.
//!
//! Guarantees:
//! - Reuses per-canvas SoA `LaidOutNodes`, `GpuUiPrim`, and `ButtonHitRect` buffers across frames.
//! - Hover/press transitions patch only affected button primitive colors in place without
//!   re-running layout or re-emitting unrelated primitives.
//! - Caps emitted primitives per canvas at [`MAX_PRIMS_PER_CANVAS`].
//! - Supports Tier-1 ASCII MSDF and Tier-2 CJK dynamic atlas with fail-closed omission handling.
//!
//! Non-guarantees:
//! - Multi-line text wrapping or stencil-buffer masking.

mod arc;
mod canvas;
mod emit;
mod phase_b;
mod text;
mod widgets;

#[cfg(test)]
pub(crate) use canvas::PolarArcHit;
pub use canvas::{BakedCanvas, WorldUiHoverState, WorldUiWidgetKind};
pub(crate) use emit::{apply_hover_patch, emit_canvas_prims, read_f32_range, read_rgba};
