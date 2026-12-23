//! Single-operation edit appliers: spawn, despawn, reparent, set-field, component ops,
//! duplicate, create-node, and restore-from-trash.
//!
//! Guarantees: validates payloads and enforces SoftLease and SceneStore invariants; ops that
//! require HostLoop/physics barrier application defer tip advance + accept Commit until the
//! barrier succeeds, while sparse component ops commit immediately after ledger application.
//! Non-guarantees: compound Prefab/Batch orchestration (`super::prefab`, `super::batch`) or
//! Save (`super::save`).
//!
//! ## Submodules
//!
//! - `lifecycle`: spawn, despawn, and reparent appliers + spawn payload/reject helpers
//! - `field`: node/component SetField, POS/transform batch, CAS/LWW validation, and provenance guards
//! - `component`: attach, detach, and enable/disable component appliers
//! - `node`: duplicate subtree, create-node, and restore-from-trash appliers

mod component;
mod field;
mod lifecycle;
mod node;

#[cfg(test)]
pub(super) use component::{
    apply_attach_component, apply_detach_component, apply_set_component_enabled,
};
pub(super) use component::{
    apply_attach_component_with_author, apply_detach_component_with_author,
    apply_set_component_enabled_with_author,
};
#[cfg(test)]
pub(super) use field::apply_set_field;
pub(super) use field::{
    apply_set_field_with_author, apply_set_fields_pos, check_asset_uri_provenance,
    check_legacy_blake3_provenance, is_asset_uri_field_id, validate_and_decode_set_field,
};
#[cfg(test)]
pub(super) use lifecycle::{apply_despawn, apply_reparent};
pub(super) use lifecycle::{
    apply_despawn_with_author, apply_reparent_with_author, apply_spawn, spawn_payload_ok,
    spawn_world_reject_reason,
};
#[cfg(test)]
pub(super) use node::{apply_create_node, apply_duplicate, apply_restore_from_trash};
pub(super) use node::{
    apply_create_node_with_author, apply_duplicate_with_author,
    apply_restore_from_trash_with_author, max_scene_entity_id, validate_create_node_payload,
    MAX_DUPLICATE_OFFSET_M,
};
