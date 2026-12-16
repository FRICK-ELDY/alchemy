//! Procedural Box runtime projection helpers (s-715 / s-733 / s-735 / s-737 / design §5 / §8).
//!
//! Guarantees: ComponentRef resolve — explicit wins across entities when
//! attached/enabled/correct kind/live owner (s-733); MeshRenderer mesh/material
//! require **non-zero** explicit refs (s-734; `0`/unset = unresolved = no draw);
//! other kinds keep `0` → min enabled same-entity id; ObjectRoot-subtree
//! Grabbable+BoxCollider grab gate (s-735; Cuboid/Grab move target =
//! enclosing ObjectRoot); Material-only `HALF_EXTENT` draw fallback **removed**
//! (s-737; see [`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`]).
//! Non-guarantees: multi-Material lists; BakeMesh; anisotropic host CuboidBoxes
//! (uniform max-axis half-extent mirror); unlimited ancestor Collider scan
//! outside ObjectRoot; auto-upgrade of Manifest-only cuboids to MeshRenderer.

use alchemy_protocol::edit_field_id;

use super::op::PropValue;
use super::registry::ComponentKind;
use super::store::SceneStore;
use super::{ComponentId, EntityId};

/// Marker for Material-only (`HALF_EXTENT`) draw fallback retention (design §5.4 / §8 / s-737).
///
/// Value `"removed"`: Material-only entities never project draw half-extent from node
/// `HALF_EXTENT`. Component-less Manifest / primitive nodes may still read
/// `HALF_EXTENT` via [`entity_projected_draw_half_extent`] (not this fallback).
pub const MATERIAL_ONLY_DRAW_FALLBACK_RETENTION: &str = "removed";

/// Resolve `ComponentRef` for Mesh／Material style asset links (s-733 / design §5.2).
///
/// - Non-zero explicit id: attached + enabled + correct `kind` + **live owner** →
///   resolve even when `rec.owner != owner` (cross-entity asset slots).
/// - `0`: min enabled attached `ComponentId` of `kind` on **`owner` only**
///   (still used by BoxMesh／BoxCollider／MeshRenderer-self lookups).
///   **MeshRenderer mesh／material draw** rejects `0` before calling this
///   ([`entity_mesh_renderer_draw_half_extent`], s-734).
///
/// Missing / detached / disabled / wrong kind / trashed asset owner → `None`
/// (fail-closed; no silent fallback from a bad explicit id to implicit).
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
    store
        .entity_components(owner)
        .filter(|c| c.attached && c.enabled && c.kind == kind)
        .map(|c| c.id)
        .min()
}

/// Resolve `ComponentRef` restricted to the same `owner` (Phase1 / local kinds).
///
/// Explicit ref that is missing, detached, disabled, **wrong owner**, or wrong kind
/// → `None` (fail-closed; no silent fallback to implicit).
///
/// Prefer [`resolve_component_ref`] for MeshRenderer mesh/material links that may
/// point at child asset slots.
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

/// True when `owner` has at least one attached & enabled component of `kind`.
#[inline]
pub fn entity_has_enabled_kind(store: &SceneStore, owner: EntityId, kind: ComponentKind) -> bool {
    store
        .entity_components(owner)
        .any(|c| c.attached && c.enabled && c.kind == kind)
}

fn f32x3_size_or_default(value: Option<&PropValue>, default: [f32; 3]) -> Option<[f32; 3]> {
    match value {
        Some(PropValue::F32x3(a)) if a.iter().all(|&x| x.is_finite() && x > 0.0) => Some(*a),
        None => {
            if default.iter().all(|&x| x.is_finite() && x > 0.0) {
                Some(default)
            } else {
                None
            }
        }
        Some(_) => None,
    }
}

/// Local half-extents from an enabled `BoxMesh` on `owner` (FieldSpec default when unset).
pub fn entity_box_mesh_half_extents(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    let cid = resolve_same_entity_component_ref(store, owner, ComponentKind::BoxMesh, 0)?;
    f32x3_size_or_default(
        store.component_property(cid, edit_field_id::BOX_MESH_SIZE),
        [0.5, 0.5, 0.5],
    )
}

/// Local half-extents from an enabled `BoxCollider` on `owner` (FieldSpec default when unset).
pub fn entity_box_collider_half_extents(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    let cid = resolve_same_entity_component_ref(store, owner, ComponentKind::BoxCollider, 0)?;
    f32x3_size_or_default(
        store.component_property(cid, edit_field_id::BOX_COLLIDER_SIZE),
        [0.5, 0.5, 0.5],
    )
}

/// Prefer BoxCollider Size, else BoxMesh Size (SimPatch / host cuboid mirror).
pub fn entity_procedural_box_half_extents(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    entity_box_collider_half_extents(store, owner)
        .or_else(|| entity_box_mesh_half_extents(store, owner))
}

/// Uniform half-extent mirror for legacy `BoxDefs` / host `CuboidBoxes` (max axis).
#[inline]
pub fn uniform_half_extent(half_extents: [f32; 3]) -> f32 {
    half_extents[0].max(half_extents[1]).max(half_extents[2])
}

fn mesh_renderer_refs(store: &SceneStore, renderer_id: ComponentId) -> (u64, u64) {
    let mesh = match store.component_property(renderer_id, edit_field_id::MESH_RENDERER_MESH) {
        Some(PropValue::ComponentRef(r)) => *r,
        _ => 0,
    };
    let material =
        match store.component_property(renderer_id, edit_field_id::MESH_RENDERER_MATERIAL) {
            Some(PropValue::ComponentRef(r)) => *r,
            _ => 0,
        };
    (mesh, material)
}

/// Canonical draw half-extent when an enabled MeshRenderer resolves BoxMesh + Material.
///
/// Mesh／Material must be **explicit** non-zero `ComponentRef`s (s-734). `0` / unset is
/// unresolved (= no draw); no same-entity implicit fill. Resolved ids may live on other
/// entities ([`resolve_component_ref`], s-733).
///
/// Returns `None` when MeshRenderer is present but unresolved (no Material-only fallback).
pub fn entity_mesh_renderer_draw_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    let renderer_id =
        resolve_same_entity_component_ref(store, owner, ComponentKind::MeshRenderer, 0)?;
    let (mesh_ref, mat_ref) = mesh_renderer_refs(store, renderer_id);
    if mesh_ref == 0 || mat_ref == 0 {
        return None;
    }
    let mesh_id = resolve_component_ref(store, owner, ComponentKind::BoxMesh, mesh_ref)?;
    let _mat_id = resolve_component_ref(store, owner, ComponentKind::Material, mat_ref)?;
    let size = f32x3_size_or_default(
        store.component_property(mesh_id, edit_field_id::BOX_MESH_SIZE),
        [0.5, 0.5, 0.5],
    )?;
    Some(uniform_half_extent(size))
}

/// Material-only legacy draw path — **removed** (s-737).
///
/// Always returns `None`. Kept as a named API so retention tests can pin
/// [`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`] without resurrecting the shortcut.
pub fn entity_material_only_fallback_half_extent(
    _store: &SceneStore,
    _owner: EntityId,
) -> Option<f32> {
    None
}

/// Draw half-extent: MeshRenderer path first; else node `HALF_EXTENT` when
/// MeshRenderer is not enabled **and** Material is not enabled (Manifest /
/// primitive nodes, including intermediate BoxMesh-only slots).
///
/// s-737 removes **Material-only** draw from `HALF_EXTENT`. Other enabled kinds
/// (BoxMesh / ObjectRoot / …) do **not** by themselves suppress node
/// `HALF_EXTENT` draw — Grab FLAGS suppression is a separate, wider gate in
/// the client `project_render_defs_from_scene_store`.
pub fn entity_projected_draw_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    if entity_has_enabled_kind(store, owner, ComponentKind::MeshRenderer) {
        return entity_mesh_renderer_draw_half_extent(store, owner);
    }
    // s-737: Material without MeshRenderer is fail-closed (no HALF_EXTENT draw).
    if entity_has_enabled_kind(store, owner, ComponentKind::Material) {
        return None;
    }
    store.node_half_extent(owner)
}

/// Nearest live ancestor-or-self that has an enabled `ObjectRoot` (s-735).
///
/// Walks parents up to [`super::MAX_PARENT_HOPS`]. Returns `None` when no ObjectRoot
/// is found (Phase1 same-entity Grab fallback applies).
pub fn entity_enclosing_object_root(store: &SceneStore, owner: EntityId) -> Option<EntityId> {
    if owner == 0 || !store.is_live(owner) {
        return None;
    }
    let mut cur = owner;
    for _ in 0..=super::MAX_PARENT_HOPS {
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

/// Live entities in `root`'s **exclusive** ObjectRoot scope (BFS; s-735).
///
/// Includes `root`. Does **not** descend into a child that itself has enabled
/// `ObjectRoot` (nested object boundary). Used so Grab / Size / promote stay
/// aligned with nearest-enclosing-root rules.
fn object_root_exclusive_entity_ids(store: &SceneStore, root: EntityId) -> Vec<EntityId> {
    if root == 0 || !store.is_live(root) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root);
    while let Some(eid) = queue.pop_front() {
        out.push(eid);
        for &child in store.children_of(Some(eid)) {
            if !store.is_live(child) {
                continue;
            }
            if entity_has_enabled_kind(store, child, ComponentKind::ObjectRoot) {
                continue;
            }
            queue.push_back(child);
        }
    }
    out
}

/// Uniform half-extent from the first sized `BoxCollider` in an ObjectRoot exclusive
/// scope (or on `owner` for Phase1). Shared by client hit and host Cuboid Size.
pub fn entity_object_root_collider_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    let scope_root = entity_enclosing_object_root(store, owner).unwrap_or(owner);
    object_root_exclusive_entity_ids(store, scope_root)
        .into_iter()
        .find_map(|eid| {
            if !entity_has_enabled_kind(store, eid, ComponentKind::BoxCollider) {
                return None;
            }
            entity_procedural_box_half_extents(store, eid)
                .map(uniform_half_extent)
                .filter(|he| he.is_finite() && *he > 0.0)
        })
}

/// Grab gate (s-735 / design §5.2).
///
/// - With an enclosing `ObjectRoot`: **only the ObjectRoot entity** is grabbable, and
///   only when its **exclusive** ObjectRoot scope has both enabled `Grabbable` and
///   enabled `BoxCollider` (nested child ObjectRoots are separate objects).
/// - Without ObjectRoot (Phase1): same-entity `Grabbable` + `BoxCollider`.
pub fn entity_component_grabbable(store: &SceneStore, owner: EntityId) -> bool {
    if let Some(root) = entity_enclosing_object_root(store, owner) {
        if owner != root {
            return false;
        }
        let mut has_grabbable = false;
        let mut has_collider = false;
        for eid in object_root_exclusive_entity_ids(store, root) {
            if !has_grabbable && entity_has_enabled_kind(store, eid, ComponentKind::Grabbable) {
                has_grabbable = true;
            }
            if !has_collider && entity_has_enabled_kind(store, eid, ComponentKind::BoxCollider) {
                has_collider = true;
            }
            if has_grabbable && has_collider {
                return true;
            }
        }
        return false;
    }
    entity_has_enabled_kind(store, owner, ComponentKind::Grabbable)
        && entity_has_enabled_kind(store, owner, ComponentKind::BoxCollider)
}

/// Cuboid / Grab **move** target for a collider-bearing entity (s-735).
///
/// Prefers enclosing ObjectRoot; otherwise the collider owner (Phase1).
#[inline]
pub fn entity_procedural_box_promote_target(
    store: &SceneStore,
    collider_owner: EntityId,
) -> EntityId {
    entity_enclosing_object_root(store, collider_owner).unwrap_or(collider_owner)
}

/// Uniform half-extent for Grab / client hit when `owner` is the Grab move target (s-735).
///
/// Reads Size from an enabled `BoxCollider` in the exclusive ObjectRoot scope (or on
/// `owner` for Phase1). Independent of MeshRenderer draw projection so ObjectRoot
/// can carry hit size without a local MeshRenderer.
pub fn entity_grab_hit_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    if !entity_component_grabbable(store, owner) {
        return None;
    }
    entity_object_root_collider_half_extent(store, owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::{CrdtOp, OpTimestamp, PropValue};

    fn ts(l: u64) -> OpTimestamp {
        OpTimestamp::new(l, 0)
    }

    fn spawn(store: &mut SceneStore, id: EntityId, lamport: u64) {
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node: id,
                parent: None,
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    fn spawn_under(store: &mut SceneStore, id: EntityId, parent: EntityId, lamport: u64) {
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node: id,
                parent: Some(parent),
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    fn attach(
        store: &mut SceneStore,
        lamport: u64,
        cid: ComponentId,
        owner: EntityId,
        kind: ComponentKind,
    ) {
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(lamport),
                component_id: cid,
                owner,
                kind,
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    fn set_component_ref(
        store: &mut SceneStore,
        lamport: u64,
        component_id: ComponentId,
        prop_key: u32,
        target: ComponentId,
    ) {
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(lamport),
                component_id,
                prop_key,
                value: PropValue::ComponentRef(target),
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    #[test]
    fn implicit_ref_picks_min_enabled_component_id() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 200, 10, ComponentKind::BoxMesh);
        attach(&mut store, 3, 100, 10, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_same_entity_component_ref(&store, 10, ComponentKind::BoxMesh, 0),
            Some(100)
        );
    }

    #[test]
    fn explicit_invalid_ref_does_not_fall_back() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 100, 10, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_same_entity_component_ref(&store, 10, ComponentKind::BoxMesh, 999),
            None
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 999),
            None
        );
    }

    /// s-733: explicit ComponentRef resolves across entity owners.
    #[test]
    fn resolve_component_ref_allows_cross_entity_explicit() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        spawn(&mut store, 20, 2);
        attach(&mut store, 3, 100, 20, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_same_entity_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            None,
            "same-entity resolver must reject other owner"
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            Some(100)
        );
    }

    /// s-733: missing / disabled / wrong kind stay fail-closed (no implicit fallback).
    #[test]
    fn resolve_component_ref_explicit_fail_closed() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        spawn(&mut store, 20, 2);
        attach(&mut store, 3, 100, 20, ComponentKind::BoxMesh);
        attach(&mut store, 4, 200, 20, ComponentKind::Material);
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(5),
                component_id: 100,
                enabled: false,
            })
            .is_success());
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            None,
            "disabled"
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 200),
            None,
            "wrong kind"
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 999),
            None,
            "missing"
        );
        // Local BoxMesh exists but must not rescue a bad explicit id.
        attach(&mut store, 6, 300, 10, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            None
        );
        // Detached explicit ref stays fail-closed.
        attach(&mut store, 7, 400, 20, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 400),
            Some(400)
        );
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: ts(8),
                component_id: 400,
            })
            .is_success());
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 400),
            None,
            "detached"
        );
        // Trashed asset owner stays fail-closed (component row may remain).
        attach(&mut store, 9, 500, 20, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 500),
            Some(500)
        );
        store
            .move_to_trash_sparse(20, ts(10))
            .expect("trash asset entity");
        assert!(!store.is_live(20));
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 500),
            None,
            "trashed owner"
        );
    }

    /// s-733: MeshRenderer on draw entity + assets on sibling entity → draw half-extent.
    #[test]
    fn mesh_renderer_draw_reads_cross_entity_mesh_and_material() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1); // render (MeshRenderer)
        spawn(&mut store, 20, 2); // mesh asset
        spawn(&mut store, 30, 3); // material asset
        attach(&mut store, 4, 1, 20, ComponentKind::BoxMesh);
        attach(&mut store, 5, 2, 30, ComponentKind::Material);
        attach(&mut store, 6, 3, 10, ComponentKind::MeshRenderer);
        // s-734: unset (0) refs → no draw even before cross-entity resolve runs.
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), None);
        set_component_ref(&mut store, 7, 3, edit_field_id::MESH_RENDERER_MESH, 1);
        set_component_ref(&mut store, 8, 3, edit_field_id::MESH_RENDERER_MATERIAL, 2);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), Some(0.5));
        // Custom BoxMesh size on the asset entity feeds draw half-extent.
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(9),
                component_id: 1,
                prop_key: edit_field_id::BOX_MESH_SIZE,
                value: PropValue::F32x3([0.25, 0.4, 0.1]),
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), Some(0.4));
    }

    /// s-734: unset (`0`) mesh/material refs do not draw even when assets share the entity.
    #[test]
    fn mesh_renderer_draw_requires_explicit_refs_not_implicit_zero() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
        attach(&mut store, 3, 2, 10, ComponentKind::Material);
        attach(&mut store, 4, 3, 10, ComponentKind::MeshRenderer);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), None);
        set_component_ref(&mut store, 5, 3, edit_field_id::MESH_RENDERER_MESH, 1);
        assert_eq!(
            entity_mesh_renderer_draw_half_extent(&store, 10),
            None,
            "material still unset"
        );
        set_component_ref(&mut store, 6, 3, edit_field_id::MESH_RENDERER_MATERIAL, 2);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), Some(0.5));
        assert_eq!(
            store.summary_enabled_bits(10) & crate::sim_arena::COMP_MESH_RENDER,
            crate::sim_arena::COMP_MESH_RENDER
        );
        assert_eq!(
            store.summary_enabled_bits(10) & crate::sim_arena::COMP_COLLIDER,
            0
        );
    }

    #[test]
    fn material_alone_does_not_set_mesh_render_bit() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Material);
        assert_eq!(
            store.summary_enabled_bits(10) & crate::sim_arena::COMP_MESH_RENDER,
            0
        );
    }

    #[test]
    fn grab_requires_collider_and_grabbable() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Grabbable);
        assert!(!entity_component_grabbable(&store, 10));
        attach(&mut store, 3, 2, 10, ComponentKind::BoxCollider);
        assert!(entity_component_grabbable(&store, 10));
        assert_eq!(
            store.summary_enabled_bits(10)
                & (crate::sim_arena::COMP_COLLIDER | crate::sim_arena::COMP_GRABBABLE),
            crate::sim_arena::COMP_COLLIDER | crate::sim_arena::COMP_GRABBABLE
        );
    }

    /// s-737: Material-only `HALF_EXTENT` draw fallback is removed (always `None`).
    #[test]
    fn material_only_fallback_removed_never_projects_half_extent() {
        assert_eq!(MATERIAL_ONLY_DRAW_FALLBACK_RETENTION, "removed");
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Material);
        let _ = store.apply(CrdtOp::SetProperty {
            ts: ts(3),
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.4),
        });
        assert_eq!(entity_material_only_fallback_half_extent(&store, 10), None);
        assert_eq!(
            entity_projected_draw_half_extent(&store, 10),
            None,
            "Material-only must not draw from node HALF_EXTENT"
        );
        attach(&mut store, 4, 2, 10, ComponentKind::MeshRenderer);
        assert_eq!(entity_projected_draw_half_extent(&store, 10), None);
    }

    /// s-737: component-less Manifest / primitive nodes still project node HALF_EXTENT.
    #[test]
    fn component_less_node_half_extent_still_projects() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        let _ = store.apply(CrdtOp::SetProperty {
            ts: ts(2),
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.35),
        });
        assert_eq!(entity_projected_draw_half_extent(&store, 10), Some(0.35));
    }

    /// s-737: +B / hierarchy path draws and grabs without node HALF_EXTENT / FLAGS.
    #[test]
    fn s737_hierarchy_projects_draw_and_grab_without_half_extent_or_flags() {
        let mut store = SceneStore::new();
        spawn(&mut store, 100, 1); // box ObjectRoot
        spawn_under(&mut store, 101, 100, 2); // assets
        spawn_under(&mut store, 102, 100, 3); // view
        spawn_under(&mut store, 103, 101, 4); // mesh
        spawn_under(&mut store, 104, 101, 5); // material
        spawn_under(&mut store, 105, 102, 6); // render
        attach(&mut store, 10, 1, 100, ComponentKind::ObjectRoot);
        attach(&mut store, 11, 2, 100, ComponentKind::Grabbable);
        attach(&mut store, 12, 3, 103, ComponentKind::BoxMesh);
        attach(&mut store, 13, 4, 104, ComponentKind::Material);
        attach(&mut store, 14, 5, 105, ComponentKind::MeshRenderer);
        attach(&mut store, 15, 6, 105, ComponentKind::BoxCollider);
        set_component_ref(&mut store, 16, 5, edit_field_id::MESH_RENDERER_MESH, 3);
        set_component_ref(&mut store, 17, 5, edit_field_id::MESH_RENDERER_MATERIAL, 4);
        assert!(store.node_half_extent(100).is_none());
        assert!(store.node_half_extent(105).is_none());
        assert_eq!(entity_projected_draw_half_extent(&store, 105), Some(0.5));
        assert!(entity_component_grabbable(&store, 100));
        assert!(!entity_component_grabbable(&store, 105));
        assert_eq!(entity_grab_hit_half_extent(&store, 100), Some(0.5));
    }

    #[test]
    fn attach_box_mesh_enqueues_set_procedural_box() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        let _ = store.drain_patches();
        attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            crate::scene_store::SimPatch::SetProceduralBox {
                slot: 10,
                half_extents: [0.5, 0.5, 0.5],
                ..
            }
        )));
    }

    /// s-718 + s-734: SpawnNode + Attach 6 種 + 明示 Mesh/Material Ref で描画・Grab。
    #[test]
    fn s718_spawn_attach_six_kinds_projects_draw_and_grab() {
        let mut store = SceneStore::new();
        spawn(&mut store, 718, 1);
        attach(&mut store, 2, 1, 718, ComponentKind::ObjectRoot);
        attach(&mut store, 3, 2, 718, ComponentKind::Grabbable);
        attach(&mut store, 4, 3, 718, ComponentKind::BoxMesh);
        attach(&mut store, 5, 4, 718, ComponentKind::Material);
        attach(&mut store, 6, 5, 718, ComponentKind::MeshRenderer);
        attach(&mut store, 7, 6, 718, ComponentKind::BoxCollider);
        assert_eq!(
            entity_projected_draw_half_extent(&store, 718),
            None,
            "s-734: attach alone is not enough"
        );
        set_component_ref(&mut store, 8, 5, edit_field_id::MESH_RENDERER_MESH, 3);
        set_component_ref(&mut store, 9, 5, edit_field_id::MESH_RENDERER_MATERIAL, 4);
        assert_eq!(entity_projected_draw_half_extent(&store, 718), Some(0.5));
        assert!(entity_component_grabbable(&store, 718));
        assert_eq!(
            store.summary_enabled_bits(718)
                & (crate::sim_arena::COMP_MESH_RENDER
                    | crate::sim_arena::COMP_COLLIDER
                    | crate::sim_arena::COMP_GRABBABLE),
            crate::sim_arena::COMP_MESH_RENDER
                | crate::sim_arena::COMP_COLLIDER
                | crate::sim_arena::COMP_GRABBABLE
        );
    }

    /// s-735: Grabbable on ObjectRoot + BoxCollider on descendant → only ObjectRoot is grabbable.
    #[test]
    fn s735_object_root_subtree_separates_grabbable_and_collider() {
        let mut store = SceneStore::new();
        spawn(&mut store, 100, 1);
        spawn_under(&mut store, 101, 100, 2);
        attach(&mut store, 10, 3, 100, ComponentKind::ObjectRoot);
        attach(&mut store, 11, 4, 100, ComponentKind::Grabbable);
        attach(&mut store, 12, 5, 101, ComponentKind::BoxCollider);
        assert_eq!(entity_enclosing_object_root(&store, 101), Some(100));
        assert_eq!(entity_procedural_box_promote_target(&store, 101), 100);
        assert!(entity_component_grabbable(&store, 100));
        assert!(
            !entity_component_grabbable(&store, 101),
            "collider child must not be the Grab move target"
        );
    }

    /// s-735: components outside the ObjectRoot boundary do not unlock Grab.
    #[test]
    fn s735_grabbable_outside_object_root_is_fail_closed() {
        let mut store = SceneStore::new();
        spawn(&mut store, 200, 1);
        spawn_under(&mut store, 201, 200, 2);
        spawn_under(&mut store, 202, 201, 3);
        // ObjectRoot only on mid node; Grabbable on ancestor outside that boundary.
        attach(&mut store, 20, 4, 201, ComponentKind::ObjectRoot);
        attach(&mut store, 21, 5, 200, ComponentKind::Grabbable);
        attach(&mut store, 22, 6, 202, ComponentKind::BoxCollider);
        assert_eq!(entity_enclosing_object_root(&store, 202), Some(201));
        assert!(!entity_component_grabbable(&store, 201));
        assert!(!entity_component_grabbable(&store, 202));
        assert!(!entity_component_grabbable(&store, 200));
    }

    /// s-735: Grabbable and BoxCollider on different descendants under ObjectRoot.
    #[test]
    fn s735_grabbable_and_collider_on_separate_descendants() {
        let mut store = SceneStore::new();
        spawn(&mut store, 300, 1);
        spawn_under(&mut store, 301, 300, 2);
        spawn_under(&mut store, 302, 300, 3);
        attach(&mut store, 30, 4, 300, ComponentKind::ObjectRoot);
        attach(&mut store, 31, 5, 301, ComponentKind::Grabbable);
        attach(&mut store, 32, 6, 302, ComponentKind::BoxCollider);
        assert!(entity_component_grabbable(&store, 300));
        assert!(!entity_component_grabbable(&store, 301));
        assert!(!entity_component_grabbable(&store, 302));
        assert_eq!(entity_procedural_box_promote_target(&store, 302), 300);
        assert_eq!(entity_grab_hit_half_extent(&store, 300), Some(0.5));
        assert_eq!(entity_grab_hit_half_extent(&store, 301), None);
    }

    /// s-735: nested ObjectRoot — outer must not inherit inner Grab; promote stays nearest.
    #[test]
    fn s735_nested_object_root_scopes_do_not_cross() {
        let mut store = SceneStore::new();
        spawn(&mut store, 400, 1); // outer ObjectRoot
        spawn_under(&mut store, 401, 400, 2); // inner ObjectRoot + Grabbable + Collider
        attach(&mut store, 40, 1, 400, ComponentKind::ObjectRoot);
        attach(&mut store, 41, 2, 401, ComponentKind::ObjectRoot);
        attach(&mut store, 42, 3, 401, ComponentKind::Grabbable);
        attach(&mut store, 43, 4, 401, ComponentKind::BoxCollider);
        assert_eq!(entity_enclosing_object_root(&store, 401), Some(401));
        assert_eq!(entity_procedural_box_promote_target(&store, 401), 401);
        assert!(entity_component_grabbable(&store, 401));
        assert!(
            !entity_component_grabbable(&store, 400),
            "outer ObjectRoot must not grab via nested ObjectRoot components"
        );
        assert_eq!(entity_grab_hit_half_extent(&store, 401), Some(0.5));
        assert_eq!(entity_grab_hit_half_extent(&store, 400), None);
    }
}
