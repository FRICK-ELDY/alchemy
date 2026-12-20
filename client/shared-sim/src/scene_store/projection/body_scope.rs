//! `RigidBody` / `ObjectRoot` scope mediation, collider promotion, and Grab gate projections.

use super::super::registry::{ColliderAssetView, ComponentKind, ComponentRole};
use super::super::store::{SceneStore, MAX_PARENT_HOPS};
use super::super::EntityId;
use super::asset_views::{entity_collider_asset_view, entity_rigid_body_view};
use super::resolve::{entity_has_enabled_kind, entity_has_enabled_role};

/// Nearest live ancestor-or-self that has a valid, enabled `RigidBody` (`ComponentRole::PhysicsBody` · s-788).
///
/// Walks parents up to [`MAX_PARENT_HOPS`]. Fails closed on disabled / detached /
/// invalid `RigidBody` components (via [`entity_rigid_body_view`]).
pub fn entity_enclosing_rigid_body(store: &SceneStore, owner: EntityId) -> Option<EntityId> {
    if owner == 0 || !store.is_live(owner) {
        return None;
    }
    let mut cur = owner;
    for _ in 0..=MAX_PARENT_HOPS {
        if entity_rigid_body_view(store, cur).is_some() {
            return Some(cur);
        }
        match store.parent(cur) {
            Some(p) if p != 0 && store.is_live(p) => cur = p,
            _ => return None,
        }
    }
    None
}

/// Nearest live ancestor-or-self that has an enabled `ObjectRoot` (s-735).
///
/// Walks parents up to [`MAX_PARENT_HOPS`]. Returns `None` when no ObjectRoot
/// is found (Phase1 same-entity Grab fallback applies).
pub fn entity_enclosing_object_root(store: &SceneStore, owner: EntityId) -> Option<EntityId> {
    if owner == 0 || !store.is_live(owner) {
        return None;
    }
    let mut cur = owner;
    for _ in 0..=MAX_PARENT_HOPS {
        if entity_has_enabled_kind(store, cur, ComponentKind::ObjectRoot) {
            return Some(cur);
        }
        match store.parent(cur) {
            Some(p) if p != 0 && store.is_live(p) => cur = p,
            _ => return None,
        }
    }
    None
}

/// Nearest body/object scope root for `owner` (s-788: `RigidBody` first, `ObjectRoot` fallback).
///
/// Follows the Unity / Resonite body-root rule: each entity belongs to the nearest live
/// ancestor-or-self with a valid, enabled `RigidBody`. Only when no enclosing `RigidBody`
/// exists does resolution fall back to [`entity_enclosing_object_root`]. Shared by host
/// physics projection (`CuboidBoxes`), Grab move-target selection, and client hit/highlight
/// mediation so dual bodies and Grab target splits cannot occur.
#[inline]
pub fn entity_enclosing_body_or_object_root(
    store: &SceneStore,
    owner: EntityId,
) -> Option<EntityId> {
    entity_enclosing_rigid_body(store, owner).or_else(|| entity_enclosing_object_root(store, owner))
}

/// Live entities in `root`'s **exclusive** `RigidBody` or `ObjectRoot` scope (BFS; s-735 / s-788).
///
/// Dual to [`entity_enclosing_body_or_object_root`]:
/// - When `root` carries a valid, enabled `RigidBody`, descends into all live descendants
///   except subtrees rooted at another live entity with a valid, enabled `RigidBody`
///   (nested `RigidBody` boundary cut).
/// - Otherwise (`ObjectRoot` fallback scope), descends into live descendants except subtrees
///   rooted at either a valid, enabled `RigidBody` or an enabled `ObjectRoot`.
fn body_or_object_root_exclusive_entity_ids(store: &SceneStore, root: EntityId) -> Vec<EntityId> {
    if root == 0 || !store.is_live(root) {
        return Vec::new();
    }
    let is_rigid_body_scope = entity_rigid_body_view(store, root).is_some();
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root);
    while let Some(eid) = queue.pop_front() {
        out.push(eid);
        for &child in store.children_of(Some(eid)) {
            if !store.is_live(child) {
                continue;
            }
            if entity_rigid_body_view(store, child).is_some() {
                continue;
            }
            if !is_rigid_body_scope
                && entity_has_enabled_kind(store, child, ComponentKind::ObjectRoot)
            {
                continue;
            }
            queue.push_back(child);
        }
    }
    out
}

/// First enabled [`ColliderAssetView`] with finite positive extent in the enclosing
/// `RigidBody` (preferred) or `ObjectRoot` exclusive scope (or on `owner` for Phase1;
/// s-735 / s-770 / s-788).
pub fn entity_object_root_collider_view(
    store: &SceneStore,
    owner: EntityId,
) -> Option<ColliderAssetView> {
    if let Some(scope_root) = entity_enclosing_body_or_object_root(store, owner) {
        return body_or_object_root_exclusive_entity_ids(store, scope_root)
            .into_iter()
            .find_map(|eid| {
                let view = entity_collider_asset_view(store, eid)?;
                let he = view.uniform_half_extent();
                (he.is_finite() && he > 0.0).then_some(view)
            });
    }
    let view = entity_collider_asset_view(store, owner)?;
    let he = view.uniform_half_extent();
    (he.is_finite() && he > 0.0).then_some(view)
}

/// Uniform half-extent from the first sized `Collider`-role component in the enclosing
/// `RigidBody` / `ObjectRoot` exclusive scope (or on `owner` for Phase1). Shared by client
/// hit and host Cuboid Size.
pub fn entity_object_root_collider_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    entity_object_root_collider_view(store, owner).map(ColliderAssetView::uniform_half_extent)
}

/// Grab gate (s-735 / s-770 / s-788 / design §5.2).
///
/// - With an enclosing `RigidBody` (preferred) or `ObjectRoot`: **only the scope root entity**
///   is grabbable, and only when its **exclusive** scope has both an enabled `Grab`-role component
///   and a valid, sized `Collider`-role component (`entity_collider_asset_view`; nested child
///   `RigidBody` / `ObjectRoot` subtrees are separate bodies/objects).
/// - Without enclosing `RigidBody` or `ObjectRoot` (Phase1): same-entity `Grab` + valid `Collider`.
pub fn entity_component_grabbable(store: &SceneStore, owner: EntityId) -> bool {
    if let Some(root) = entity_enclosing_body_or_object_root(store, owner) {
        if owner != root {
            return false;
        }
        let mut has_grab = false;
        let mut has_collider = false;
        for eid in body_or_object_root_exclusive_entity_ids(store, root) {
            if !has_grab && entity_has_enabled_role(store, eid, ComponentRole::Grab) {
                has_grab = true;
            }
            if !has_collider && entity_collider_asset_view(store, eid).is_some() {
                has_collider = true;
            }
            if has_grab && has_collider {
                return true;
            }
        }
        return false;
    }
    entity_has_enabled_role(store, owner, ComponentRole::Grab)
        && entity_collider_asset_view(store, owner).is_some()
}

/// Cuboid / Grab **move** target for a collider-bearing entity (s-735 / s-770 / s-788).
///
/// Prefers nearest enclosing valid `RigidBody`, else enclosing `ObjectRoot`, else
/// `collider_owner` (Phase1).
#[inline]
pub fn entity_collider_promote_target(store: &SceneStore, collider_owner: EntityId) -> EntityId {
    entity_enclosing_body_or_object_root(store, collider_owner).unwrap_or(collider_owner)
}

/// Compatibility alias for [`entity_collider_promote_target`].
#[inline]
pub fn entity_procedural_box_promote_target(
    store: &SceneStore,
    collider_owner: EntityId,
) -> EntityId {
    entity_collider_promote_target(store, collider_owner)
}

/// Uniform half-extent for Grab / client hit when `owner` is the Grab move target (s-735 / s-770 / s-788).
///
/// Reads size from an enabled `Collider`-role component in the exclusive `RigidBody` (preferred)
/// or `ObjectRoot` fallback scope (or on `owner` for Phase1). Independent of `Renderer` draw
/// projection so a body / `ObjectRoot` can carry hit size without a local `Renderer`.
pub fn entity_grab_hit_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    entity_grab_hit_collider_view(store, owner).map(ColliderAssetView::uniform_half_extent)
}

/// Full [`ColliderAssetView`] (anisotropic `half_extents` + local `offset` for `BoxCollider`,
/// or `radius` for `SphereCollider`) for Grab / client OBB ray-pick when `owner` is the Grab
/// move target (s-883).
pub fn entity_grab_hit_collider_view(
    store: &SceneStore,
    owner: EntityId,
) -> Option<ColliderAssetView> {
    if !entity_component_grabbable(store, owner) {
        return None;
    }
    entity_object_root_collider_view(store, owner)
}
