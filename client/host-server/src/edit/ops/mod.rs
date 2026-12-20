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

pub(super) use component::{
    apply_attach_component, apply_detach_component, apply_set_component_enabled,
};
pub(super) use field::{
    apply_set_field, apply_set_fields_pos, check_legacy_blake3_provenance,
    check_static_mesh_uri_provenance, validate_and_decode_set_field,
};
pub(super) use lifecycle::{
    apply_despawn, apply_reparent, apply_spawn, spawn_payload_ok, spawn_world_reject_reason,
};
pub(super) use node::{
    apply_create_node, apply_duplicate, apply_restore_from_trash, max_scene_entity_id,
    validate_create_node_payload, MAX_DUPLICATE_OFFSET_M,
};
