//! GPU pipelines and offline naga shader validation for `dual_editor` (s-913).
//!
//! Guarantees:
//! - Constant at most 3 instanced draw calls per eye (cards/ports -> wires -> MSDF labels).
//! - 0 draw calls (no render pass opened) when no Unpacked instances are active.
//! - Shares the existing Tier-1 MSDF atlas texture & sampler from `SpatialLensGpu`.
//!
//! Non-guarantees:
//! - Depth sorting between translucent cards (depth-tested `Less` with premultiplied alpha).

#![forbid(unsafe_code)]

mod pipeline;
mod validate;

pub use pipeline::DualEditorGpu;
#[cfg(test)]
pub use validate::{validate_card_wgsl, validate_label_wgsl, validate_wire_wgsl};
