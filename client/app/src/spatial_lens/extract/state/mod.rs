//! Spatial Lens UI state (`SpatialLensState`), scrub/lease chrome, and `InspectorAction` dispatch.
//!
//! Guarantees: deterministic state transitions for Hierarchy selection, Inspector scrub/edit,
//! Attach browser, Gizmo tool mode, and multi-selection.
//! Non-guarantees: GPU primitive emission (see `layout` / `inspector_fields`) or network I/O.

mod click;
mod click_component;
mod dynamic_param_scrub;
mod model;
mod ref_bind;
mod scalar_scrub;
mod selection;
mod shader_text_click;
mod text_edit;
mod u32_scrub;

pub(crate) use model::SharedSpawnPending;
pub(super) use model::{
    component_kind_title, inspector_max_scroll, left_pane_width, quat_to_euler_deg, PANE_GAP,
};
pub use model::{
    is_inspector_scalar_binding, InspectorAction, InspectorScalarScrub, InspectorScrub,
    SoftLeaseChrome, SpatialLensState,
};
#[cfg(test)]
pub(crate) use model::{
    DEFAULT_PANEL_HEIGHT_M, DEFAULT_PANEL_HEIGHT_PX, DEFAULT_PANEL_WIDTH_M, DEFAULT_PANEL_WIDTH_PX,
};
pub use ref_bind::{GrabbedRefPayload, HeldRefGrab};
