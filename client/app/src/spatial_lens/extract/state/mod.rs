//! Spatial Lens UI state (`SpatialLensState`), scrub/lease chrome, and `InspectorAction` dispatch.
//!
//! Guarantees: deterministic state transitions for Hierarchy selection, Inspector scrub/edit,
//! Attach browser, Gizmo tool mode, and multi-selection.
//! Non-guarantees: GPU primitive emission (see `layout` / `inspector_fields`) or network I/O.

mod click;
mod click_component;
mod model;
mod ref_bind;
mod scalar_scrub;
mod selection;
mod text_edit;

pub(crate) use model::SharedSpawnPending;
pub(super) use model::{
    component_kind_title, inspector_max_scroll, left_pane_width, quat_to_euler_deg, PANE_GAP,
};
pub use model::{
    is_inspector_scalar_binding, InspectorAction, InspectorScalarScrub, InspectorScrub,
    SoftLeaseChrome, SpatialLensState,
};
pub use ref_bind::RefBindPending;
#[cfg(test)]
pub use ref_bind::RefBindTarget;
