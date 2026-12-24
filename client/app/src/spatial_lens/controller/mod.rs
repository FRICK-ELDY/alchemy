//! Device-agnostic Spatial Lens input & interaction controller (S10).
//!
//! Guarantees:
//! - Both Desktop (`surface/desktop`) and OpenXR (`surface/xr`) operate on [`SpatialLensState`]
//!   exclusively through [`SpatialLensController`].
//! - Pure command emission: no Zenoh / wgpu / winit / OpenXR dependency inside this module;
//!   callers dispatch [`SpatialLensCommand`] through their transport owner.
//! - SoftLease chrome (`LK` + holder) and POS 2D scrub press-time `expected_hash` preservation
//!   behave identically across Desktop and OpenXR.
//! - [`SpatialLensController::append_panels_to`] safely rebases `prim_start_index` and
//!   `GpuUiPrim::panel_and_kind` low 16-bit panel indices so XR / Desktop can merge Lens panels
//!   with other UI boards (e.g. Virtual Keyboard) into a single GPU upload batch.
//!
//! Non-guarantees:
//! - Transport dispatch (Zenoh / Undo stack recording lives in the Desktop/App transport layer).
//! - Coordinate-space selection (Desktop uses world space; XR uses stage space matching
//!   `spatial_lens_gpu.draw(..., view_stage, proj)`).

#![forbid(unsafe_code)]

mod gizmo;
mod multi_slot;
mod open_target;
mod rebase;
mod ref_grab;
mod session;
mod shared_slot;
mod tick;
mod xr_text_apply;

#[cfg(test)]
pub use rebase::append_rebased_panels;
pub use ref_grab::HeldRefReleaseOutcome;
pub use session::{SpatialLensCommand, SpatialLensController, SpatialLensPointerInput};
pub use xr_text_apply::{XrTextApplyKind, XrTextApplyPayload, XrTextApplyPublishResult};

#[cfg(test)]
mod tests;
