//! Subtree Duplicate / Prefab export & deterministic ID remapper (S11 / S13 / S19).
//!
//! Guarantees:
//! - [`export_subtree_prefab`] walks a live, non-trashed subtree in deterministic
//!   topological order (parent before children; siblings sorted by [`super::EntityId`])
//!   and captures node properties + attached components in deterministic order.
//! - [`remap_subtree_prefab`] allocates new [`super::EntityId`] / [`super::ComponentId`] values
//!   before rewriting links so forward, backward, and mutual [`super::PropValue::EntityRef`]
//!   / [`super::PropValue::ComponentRef`] references within the duplicated subtree all
//!   resolve to the newly allocated IDs while leaving the source subtree untouched.
//! - External references pointing outside the duplicated subtree follow
//!   [`ExternalRefPolicy`] (`Keep` preserves the external ID; `Clear` rewrites to `0`).
//! - [`remap_subtree_with_fixed_map`] reproduces the exact same [`DuplicatePlan`]
//!   from a host-allocated `(old, new)` table (bijection + non-zero validated) for
//!   deterministic client-side mirror replay of `EditCommit`.
//!
//! Non-guarantees:
//! - Physics body cloning, Zenoh wire framing, RBAC, or host `EditCommit` broadcast
//!   (handled by `host-server` and `client`).

#![forbid(unsafe_code)]

mod apply;
mod document;
mod export;
mod remap;
mod wire;

#[cfg(test)]
mod tests;

pub use apply::{apply_duplicate_plan, apply_duplicate_plan_sparse, duplicate_subtree_in_store};
pub use document::{export_subtree_prefab_document, PrefabNodeTrs, SubtreePrefabDocument};
pub use export::{export_subtree_prefab, PrefabComponent, PrefabNode, SubtreePrefab};
pub use remap::{
    remap_prop_value, remap_prop_value_for_field, remap_subtree_prefab,
    remap_subtree_with_fixed_map, DuplicateIdRemap, DuplicatePlan, ExternalRefPolicy,
};
pub use wire::{
    prop_value_from_spawn_proto, prop_value_to_spawn_proto, subtree_prefab_from_edit_spawn_prefab,
};
