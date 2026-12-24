//! Zero-SubSlot 3D instanced renderer and spatial interaction controller for Unpacked
//! `FormulaRoot` / `FormulaNode` and `ShaderRoot` / `ShaderNode` graphs (s-913, s-914, s-1052).
//!
//! Guarantees:
//! - Renders Unpacked `FormulaNode` and `ShaderNode` child Slots in at most 3 constant draw calls
//!   per eye (3D node cards & port dots, non-coplanar 3D cubic Bezier wire ribbons, and
//!   shared-atlas Tier-1 MSDF labels) without creating any UI sub-Slots in `SceneStore`.
//! - Packed graphs (`FORMULA_ROOT_UNPACKED == false` / `SHADER_ROOT_UNPACKED == false`) and
//!   visibility toggle OFF emit 0 instances, 0 draw calls, and 0 pick hits; steady frames skip
//!   repacking and GPU buffer uploads.
//! - Colors all 7 `FormulaValueType` variants, all 7 `ShaderValueType` variants, and the Impulse
//!   lane distinctly, and flags quarantined/cyclic/type-mismatch/missing-reference nodes visually.
//! - Node moves, port-to-port wiring/disconnect, `s-905` `HeldRefGrab` binding, and Pack/Unpack
//!   keep previews local and only emit signed `EditProposal` batches on release/confirm.
//!
//! Non-guarantees:
//! - 60Hz live runtime value streaming over the network, multi-node box selection, macro subgraphs,
//!   or per-node real-time GPU shader preview thumbnails.

#![forbid(unsafe_code)]

mod arbitration;
mod colors;
mod extract;
mod gpu;
mod instances;
mod interact;
mod label_pack;
mod pack;
mod pick;
mod pose;
mod renderer;
mod shaders;

#[cfg(test)]
mod shader_tests;
#[cfg(test)]
mod tests;

pub use arbitration::{
    arbitrate_desktop_lmb_with_flux, arbitrate_desktop_rmb_with_wire, arbitrate_xr_grip_with_wire,
    arbitrate_xr_trigger_with_flux, DesktopLmbTarget, DesktopRmbTarget, XrGripTarget,
    XrTriggerTarget,
};
pub use interact::{
    build_component_field_pair_batch_ops, build_node_move_pos_batch_ops,
    build_toggle_pack_unpack_command, DualEditorCommand, DualEditorInteraction,
};
pub use pick::DualEditorHitKind;
pub use pose::PoseSource;
pub use renderer::DualEditorRenderer;
