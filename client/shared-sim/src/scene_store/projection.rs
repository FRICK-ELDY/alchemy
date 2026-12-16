//! Procedural Box runtime projection helpers (s-715 / s-733 / design §5 / §8).
//!
//! Guarantees: ComponentRef resolve — explicit wins across entities when
//! attached/enabled/correct kind/live owner (s-733); MeshRenderer mesh/material
//! require **non-zero** explicit refs (s-734; `0`/unset = unresolved = no draw);
//! other kinds keep `0` → min enabled same-entity id; BoxCollider+Grabbable grab
//! gate; Material-only legacy half-extent fallback (removal deferred; see const).
//! Non-guarantees: multi-Material lists; BakeMesh; anisotropic host CuboidBoxes
//! (uniform max-axis half-extent mirror).

use alchemy_protocol::edit_field_id;

use super::op::PropValue;
use super::registry::ComponentKind;
use super::store::SceneStore;
use super::{ComponentId, EntityId};

/// Marker for Material-only (`HALF_EXTENT`) draw fallback retention (design §5.4 / §8).
///
/// [s-718](../../../../.workspace/roadmap/slices/world-editing/s-718-procedural-box-authoring-e2e.md)
/// confirmed the MeshRenderer attach authoring path end-to-end. Fallback **removal** is
/// deferred (not in s-718 DoD); new Attach authoring must not rely on it.
///
/// Value `"deferred"` means open-ended retention (not a finite slice deadline).
pub const MATERIAL_ONLY_DRAW_FALLBACK_RETENTION: &str = "deferred";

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

/// Material-only legacy draw path: enabled Material, **no attached MeshRenderer**
/// (even disabled suppresses fallback so W1 entities stay fail-closed when renderer is off),
/// positive `HALF_EXTENT`.
///
/// Retention marker: [`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`] (`"deferred"`).
pub fn entity_material_only_fallback_half_extent(
    store: &SceneStore,
    owner: EntityId,
) -> Option<f32> {
    // Any attached MeshRenderer (enabled or not) means the entity is on the W1 path.
    if store
        .entity_components(owner)
        .any(|c| c.attached && c.kind == ComponentKind::MeshRenderer)
    {
        return None;
    }
    if !entity_has_enabled_kind(store, owner, ComponentKind::Material) {
        return None;
    }
    store.node_half_extent(owner)
}

/// Draw half-extent: MeshRenderer path first, else Material-only fallback, else node `HALF_EXTENT`
/// when neither Material nor MeshRenderer is attached (primitive shortcut legacy).
pub fn entity_projected_draw_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    if entity_has_enabled_kind(store, owner, ComponentKind::MeshRenderer) {
        return entity_mesh_renderer_draw_half_extent(store, owner);
    }
    if let Some(he) = entity_material_only_fallback_half_extent(store, owner) {
        return Some(he);
    }
    // Primitive CreateNode path: no Material / MeshRenderer; still project HALF_EXTENT.
    if !entity_has_enabled_kind(store, owner, ComponentKind::Material) {
        return store.node_half_extent(owner);
    }
    None
}

/// Grab when enabled Grabbable **and** enabled BoxCollider coexist on `owner` (design §5).
pub fn entity_component_grabbable(store: &SceneStore, owner: EntityId) -> bool {
    entity_has_enabled_kind(store, owner, ComponentKind::Grabbable)
        && entity_has_enabled_kind(store, owner, ComponentKind::BoxCollider)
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

    #[test]
    fn material_only_fallback_uses_half_extent_while_deferred() {
        assert_eq!(MATERIAL_ONLY_DRAW_FALLBACK_RETENTION, "deferred");
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Material);
        let _ = store.apply(CrdtOp::SetProperty {
            ts: ts(3),
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.4),
        });
        assert_eq!(
            entity_material_only_fallback_half_extent(&store, 10),
            Some(0.4)
        );
        attach(&mut store, 4, 2, 10, ComponentKind::MeshRenderer);
        // Attached MeshRenderer (even unresolved / later disabled) suppresses Material-only.
        assert_eq!(entity_material_only_fallback_half_extent(&store, 10), None);
        assert_eq!(entity_projected_draw_half_extent(&store, 10), None);
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(5),
                component_id: 2,
                enabled: false,
            })
            .is_success());
        assert_eq!(entity_material_only_fallback_half_extent(&store, 10), None);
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
}
