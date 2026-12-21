//! Inspector POS scrub & Grab release → `…/scrub` volatile + `…/edit` SetField Commit (x00f2 / x00f4 / x012a / #565).
//!
//! Guarantees: build signed SetField(s) from Epoch expected hash; one Commit per release;
//! dirty axes only in one proposal (1..=3 POS ops · x00f4); drag-time `…/scrub` put
//! (throttled by caller · x012a) without touching SoftLease / CRDT; Desktop/XR Grab release
//! commits dirty `POS_{X,Y,Z}` once via the same multi-axis proposal path (#565).
//! Non-guarantees: SoftLease chrome (→ extract / x00f3); XR scrub; Save pose fold;
//! host-side auto-commit on client disconnect or post-throw resting pose.

#![forbid(unsafe_code)]

mod component;
mod formula;
mod gizmo_commit;
mod node_fields;
mod node_lifecycle;
mod pos_scrub;
mod procedural_box;
mod signing;
mod undo_redo;

pub use component::{
    publish_attach_component, publish_detach_component, publish_set_component_enabled,
    publish_set_component_field,
};
pub use formula::{publish_formula_batch, publish_formula_spawn_prefab};
pub use gizmo_commit::{
    filter_topmost_selected, publish_gizmo_commit, publish_inspector_transform_volatile,
};
pub use node_fields::{
    publish_reparent_node, publish_reparent_node_for_parent_create, publish_set_node_field,
    publish_set_node_rotation, publish_set_node_scale,
};
pub use node_lifecycle::{
    publish_create_node, publish_create_node_then_reparent, publish_create_node_with_light,
    publish_despawn_node, publish_despawn_node_no_undo, publish_despawn_nodes_batch,
    publish_duplicate_entity, publish_duplicate_nodes_multi,
};
pub use pos_scrub::{
    has_dirty_pos_delta, publish_grab_release_pos_commit, publish_inspector_pos_commit,
    publish_inspector_pos_volatile, GrabReleasePosCommit, PosAxisCommit, GRAB_RELEASE_COMMIT_EPS_M,
};
pub use procedural_box::{
    procedural_box_empty_child, procedural_box_macro_next_child,
    publish_create_node_procedural_box_step, publish_create_node_with_procedural_box,
    publish_procedural_box_finalize_batch, ProceduralBoxMacroAwait, PROCEDURAL_BOX_ATTACH_KINDS,
    PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES,
};
pub use signing::expected_hash_for_axis;
pub use undo_redo::{publish_redo, publish_undo};

#[cfg(test)]
pub use gizmo_commit::{build_gizmo_commit_ops, chunk_gizmo_commit_ops};
#[cfg(test)]
pub use pos_scrub::{dirty_pos_commits, dirty_pos_commits_from_delta};
#[cfg(test)]
use procedural_box::procedural_box_finalize_plan;
#[cfg(test)]
pub use procedural_box::{
    PROCEDURAL_BOX_MATERIAL_KINDS, PROCEDURAL_BOX_MESH_KINDS, PROCEDURAL_BOX_RENDER_KINDS,
    PROCEDURAL_BOX_ROOT_KINDS,
};
#[cfg(test)]
pub use signing::sign_inspector_pos_for_test;

#[cfg(test)]
mod tests;
