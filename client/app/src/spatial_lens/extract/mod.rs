//! Hierarchy / Inspector → AdaptedLayout view → GpuUiPrim (x00bb–x00f4 / x0103 F5.1 / I-1).
//!
//! Guarantees: Resonite-style 2-pane layout (Hierarchy left, Inspector right);
//! Home button opens Root hierarchy; Clear (`×`) resets pane to blank;
//! Hierarchy search filter (name / decimal EntityId substring · S28) via left-pane field;
//! viewport-window extract only; DirectNumber pose fields without String;
//! short ASCII MsdfGlyph labels (Tier-1 Static MSDF) + Tier-1 MSDF icons;
//! Attach browser footer / Back use CJK `LabelText::Shared` (Tier-2 when available · s-716);
//! selected_entity_id scrub when entity is not live; scroll clamp; Inspector POS scrub draft preview (x00f2);
//! SoftLease chrome (`LK` + holder; mine/other color · x00f3);
//! multi-axis draft_xyz + 2D scrub (x00f4); paint keys carry `binding_id` for [`pick_panel`] (x0103);
//! Node CRUD / Attach / SetField Commit over `…/edit` (S6–S15).
//!
//! Paint contract types live in `system_ui::paint` (Dash + Lens consumer). Input remains
//! `GpuUiPrim.binding_id` / [`crate::spatial_lens::hit`]; AdaptedHit is not wired for Lens.
//!
//! Non-guarantees: CJK glyph coverage beyond Tier-1 MSDF; client-proposed peer EntityId on
//! `CreateNode` (`make_peer_entity_id` — host assigns `new_entity_id`; P2-2 scope-out).

#![forbid(unsafe_code)]

mod bindings;
mod inspector_fields;
mod layout;
mod state;

pub use bindings::{
    decode_hierarchy_binding, decode_hierarchy_collapse_binding, decode_inspector_pos_binding,
    inspector_pos_axis, inspector_secondary_axis, pos_field_id_for_axis, world_pos_xyz,
    world_pos_xyz_for_entity, world_trs_for_entities, INSPECTOR_SCRUB_M_PER_PX,
    INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX,
};
pub use inspector_fields::{
    pack_personal_lens_with_frame, pack_personal_lens_with_frame_tier2_with_held_ref,
};
pub use layout::{place_in_front_of_ray, row_id_for_entity, scrub_selected_entity};
pub(crate) use state::SharedSpawnPending;
pub use state::{
    is_inspector_scalar_binding, GrabbedRefPayload, HeldRefGrab, InspectorAction,
    InspectorScalarScrub, InspectorScrub, SoftLeaseChrome, SpatialLensState,
};
#[cfg(test)]
pub(crate) use state::{
    DEFAULT_PANEL_HEIGHT_M, DEFAULT_PANEL_HEIGHT_PX, DEFAULT_PANEL_WIDTH_M, DEFAULT_PANEL_WIDTH_PX,
};

#[cfg(test)]
pub use bindings::{
    INSPECT_ACTION_CLEAR_SELECTION, INSPECT_ACTION_CLOSE_PANEL, INSPECT_ACTION_REPARENT_ROOT,
    INSPECT_FIELD_POS_X,
};

#[cfg(test)]
mod dynamic_shader_params_tests;
#[cfg(test)]
mod mesh_material_slots_tests;
#[cfg(test)]
mod tests;
