//! Zero-SubSlot 3D instanced renderer for Unpacked `FormulaRoot` / `FormulaNode` graphs (s-913).
//!
//! Guarantees:
//! - Renders Unpacked `FormulaNode` child Slots in at most 3 constant draw calls per eye
//!   (3D node cards & port dots, non-coplanar 3D cubic Bezier wire ribbons, and shared-atlas
//!   Tier-1 MSDF labels) without creating any UI sub-Slots in `SceneStore`.
//! - Packed graphs (`FORMULA_ROOT_UNPACKED == false`) and visibility toggle OFF emit 0 instances
//!   and 0 draw calls; steady frames skip repacking and GPU buffer uploads.
//! - Colors all 7 `FormulaValueType` variants and the Impulse lane distinctly, and flags
//!   quarantined/cyclic/missing-reference nodes visually.
//!
//! Non-guarantees:
//! - Interactive node grabbing, port wiring, or Pack/Unpack toggle UI (see s-914).
//! - 60Hz live runtime value streaming over the network.

#![forbid(unsafe_code)]

mod colors;
mod extract;
mod gpu;
mod instances;
mod label_pack;
mod pack;
mod pose;
mod renderer;
mod shaders;

#[cfg(test)]
mod tests;

pub use pose::PoseSource;
pub use renderer::DualEditorRenderer;
