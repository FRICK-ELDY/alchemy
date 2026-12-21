//! Spatial Lens panel placement and 2-pane `AdaptedLayout` view builder (`build_lens_view`).
//!
//! Guarantees: viewport-window Hierarchy + Inspector pane layout, panel placement in front of
//! eye/ray, and selected-entity scrub when an entity is no longer live.
//! Non-guarantees: per-component Inspector field rows (see `inspector_fields`) or GPU upload.

mod attach_popup;
mod hierarchy_pane;
mod inspector_pane;
mod placement;
mod view;

#[cfg(test)]
pub(super) use attach_popup::push_attach_browser_popup;
pub(super) use placement::{content_pad, label_scale, layout_color, push_entity_label, ROW_H};
pub use placement::{place_in_front_of_ray, row_id_for_entity, scrub_selected_entity};
#[cfg(test)]
pub use view::build_lens_view;
pub use view::build_lens_view_with_held_ref;
