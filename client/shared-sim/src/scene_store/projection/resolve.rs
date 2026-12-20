//! Role- and kind-based `ComponentRef` resolution and enabled-component predicates.

use super::super::registry::{ComponentKind, ComponentRole};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};

/// Resolve an explicit `ComponentRef` by [`ComponentRole`] (fail-closed · s-770).
///
/// - `explicit_ref == 0` (unset sentinel) always returns `None` (no implicit fallback;
///   use [`entity_first_enabled_component_by_role`] when scanning an entity's own components).
/// - Non-zero `explicit_ref`: resolves iff the target component is attached, enabled,
///   its owner is live, and `accepts.is_none_or(|r| rec.kind.role() == r)` (cross-entity
///   asset slots supported). Missing / detached / disabled / wrong role / trashed owner
///   all return `None`.
pub fn resolve_component_ref_by_role(
    store: &SceneStore,
    accepts: Option<ComponentRole>,
    explicit_ref: u64,
) -> Option<ComponentId> {
    if explicit_ref == 0 {
        return None;
    }
    let rec = store.component(explicit_ref)?;
    let role_ok = accepts.is_none_or(|role| rec.kind.role() == role);
    (rec.attached && rec.enabled && store.is_live(rec.owner) && role_ok).then_some(explicit_ref)
}

/// Resolve an explicit `ComponentRef` by [`ComponentRole`] restricted to `owner` (s-770).
///
/// Fails closed on `explicit_ref == 0`, cross-entity owner, wrong role, disabled, detached,
/// or trashed owner.
pub fn resolve_same_entity_component_ref_by_role(
    store: &SceneStore,
    owner: EntityId,
    accepts: Option<ComponentRole>,
    explicit_ref: u64,
) -> Option<ComponentId> {
    let id = resolve_component_ref_by_role(store, accepts, explicit_ref)?;
    let rec = store.component(id)?;
    (rec.owner == owner).then_some(id)
}

/// Find the minimum enabled attached `ComponentId` on live `owner` matching `accepts` (s-770).
///
/// Distinct from [`resolve_component_ref_by_role`] so explicit `ComponentRef(0)` sentinels
/// cannot silently fall back to same-entity implicit lookup.
pub fn entity_first_enabled_component_by_role(
    store: &SceneStore,
    owner: EntityId,
    accepts: Option<ComponentRole>,
) -> Option<ComponentId> {
    if !store.is_live(owner) {
        return None;
    }
    store
        .entity_components(owner)
        .filter(|c| c.attached && c.enabled && accepts.is_none_or(|role| c.kind.role() == role))
        .map(|c| c.id)
        .min()
}

/// Resolve `ComponentRef` for a specific concrete [`ComponentKind`] (s-733 / design §5.2).
///
/// Prefer [`resolve_component_ref_by_role`] for role-abstract asset links.
pub fn resolve_component_ref(
    store: &SceneStore,
    owner: EntityId,
    kind: ComponentKind,
    explicit_ref: u64,
) -> Option<ComponentId> {
    if explicit_ref != 0 {
        let rec = store.component(explicit_ref)?;
        return (rec.attached && rec.enabled && rec.kind == kind && store.is_live(rec.owner))
            .then_some(explicit_ref);
    }
    if !store.is_live(owner) {
        return None;
    }
    store
        .entity_components(owner)
        .filter(|c| c.attached && c.enabled && c.kind == kind)
        .map(|c| c.id)
        .min()
}

/// Resolve `ComponentRef` restricted to the same `owner` and concrete [`ComponentKind`].
pub fn resolve_same_entity_component_ref(
    store: &SceneStore,
    owner: EntityId,
    kind: ComponentKind,
    explicit_ref: u64,
) -> Option<ComponentId> {
    let id = resolve_component_ref(store, owner, kind, explicit_ref)?;
    if explicit_ref == 0 {
        return Some(id);
    }
    let rec = store.component(id)?;
    (rec.owner == owner).then_some(id)
}

/// True when `owner` is live and has at least one attached & enabled component of `kind`.
#[inline]
pub fn entity_has_enabled_kind(store: &SceneStore, owner: EntityId, kind: ComponentKind) -> bool {
    store.is_live(owner)
        && store
            .entity_components(owner)
            .any(|c| c.attached && c.enabled && c.kind == kind)
}

/// True when `owner` is live and has at least one attached & enabled component with `role` (s-770).
#[inline]
pub fn entity_has_enabled_role(store: &SceneStore, owner: EntityId, role: ComponentRole) -> bool {
    store.is_live(owner)
        && store
            .entity_components(owner)
            .any(|c| c.attached && c.enabled && c.kind.role() == role)
}

/// True when `owner` has any enabled spatial object-authoring role (`Mesh` / `Material` /
/// `Renderer` / `Collider` / `Grab` / `Marker`), suppressing legacy node `FLAGS` Grab (s-737 / s-770).
#[inline]
pub fn entity_has_component_authoring_role(store: &SceneStore, owner: EntityId) -> bool {
    store.is_live(owner)
        && store
            .entity_components(owner)
            .any(|c| c.attached && c.enabled && c.kind.role().is_spatial_authoring())
}
