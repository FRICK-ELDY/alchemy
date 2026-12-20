//! Entity lifecycle operations on [`super::PhysicsWorld`]: spawn, despawn, trash/restore, prefab, and duplicate.
//!
//! Guarantees: trash backups, prefab subtree spawns, and duplicate subtree spawns keep
//! `entity_rows`, `SlotGraph`, `CuboidBoxes`, `meshes`, and `empty_nodes` in lockstep
//! and mark `publish_dirty` on mutation.
//! Non-guarantees: SceneStore commit authorization or edit-ledger ACL checks.

mod duplicate;
mod prefab;
mod spawn;
mod trash;
