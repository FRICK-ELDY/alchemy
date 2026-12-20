//! Applying [`DuplicatePlan`] operations to [`SceneStore`].

use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId, OpTimestamp};
use super::export::export_subtree_prefab;
use super::remap::{remap_subtree_prefab, DuplicateIdRemap, DuplicatePlan, ExternalRefPolicy};

/// Apply all ops in a [`DuplicatePlan`] to `store` via [`SceneStore::apply`].
///
/// Returns `true` if every op applied cleanly.
pub fn apply_duplicate_plan(store: &mut SceneStore, plan: &DuplicatePlan) -> bool {
    plan.ops
        .iter()
        .all(|op| store.apply(op.clone()).is_success())
}

/// Apply all ops in a [`DuplicatePlan`] to `store` via [`SceneStore::apply_sparse`]
/// (host facade path; does not enqueue SimPatches).
///
/// Returns `true` if every op applied cleanly.
pub fn apply_duplicate_plan_sparse(store: &mut SceneStore, plan: &DuplicatePlan) -> bool {
    plan.ops
        .iter()
        .all(|op| store.apply_sparse(op.clone()).is_success())
}

/// Convenience helper: export `root`, deterministically remap with allocators,
/// and apply the resulting ops to `store`.
pub fn duplicate_subtree_in_store<FE, FC>(
    store: &mut SceneStore,
    root: EntityId,
    new_root_parent: Option<Option<EntityId>>,
    alloc_entity: FE,
    alloc_component: FC,
    policy: ExternalRefPolicy,
    ts: OpTimestamp,
) -> Option<DuplicateIdRemap>
where
    FE: FnMut() -> Option<EntityId>,
    FC: FnMut() -> Option<ComponentId>,
{
    let prefab = export_subtree_prefab(store, root)?;
    let plan = remap_subtree_prefab(
        &prefab,
        new_root_parent,
        alloc_entity,
        alloc_component,
        policy,
        ts,
    )?;
    if !apply_duplicate_plan(store, &plan) {
        return None;
    }
    Some(plan.remap)
}
