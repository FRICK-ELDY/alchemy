use super::*;
use crate::scene_store::{
    ColliderAssetView, ComponentId, ComponentKind, ComponentRole, CrdtOp, EntityId,
    MaterialAssetView, MeshAssetView, OpTimestamp, PropValue, RigidBodyMotionType, RigidBodyView,
    SceneStore,
};
use crate::SimPatch;
use alchemy_protocol::edit_field_id;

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
fn attach_box_mesh_enqueues_set_procedural_bounds() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    let _ = store.drain_patches();
    attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
    let patches = store.drain_patches();
    assert!(patches.iter().any(|p| matches!(
        p,
        crate::scene_store::SimPatch::SetProceduralBounds {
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

/// s-770: `resolve_component_ref_by_role`, `resolve_same_entity_component_ref_by_role`,
/// and `entity_first_enabled_component_by_role` are fail-closed for `Some(role)`,
/// `explicit_ref == 0`, cross-entity same-entity checks, and keep arbitrary-role resolution
/// for `None` (Logic `SOURCE/TARGET_COMPONENT`).
#[test]
fn s770_resolve_component_ref_by_role_fail_closed_and_logic_any_role() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    spawn(&mut store, 20, 2);
    attach(&mut store, 3, 100, 20, ComponentKind::BoxMesh);
    attach(&mut store, 4, 200, 20, ComponentKind::Material);
    attach(&mut store, 5, 300, 20, ComponentKind::BoxCollider);
    attach(&mut store, 6, 400, 20, ComponentKind::Light);
    attach(&mut store, 7, 500, 10, ComponentKind::BoxMesh);

    // Matching role resolves across entities.
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 100),
        Some(100)
    );
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Material), 200),
        Some(200)
    );
    // explicit_ref == 0 is always None (no implicit fallback).
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 0),
        None
    );
    assert_eq!(resolve_component_ref_by_role(&store, None, 0), None);

    // Same-entity ref resolver accepts only refs owned by `owner` and rejects 0 / cross-entity.
    assert_eq!(
        resolve_same_entity_component_ref_by_role(&store, 10, Some(ComponentRole::Mesh), 500),
        Some(500)
    );
    assert_eq!(
        resolve_same_entity_component_ref_by_role(&store, 10, Some(ComponentRole::Mesh), 100),
        None,
        "cross-entity ref must be rejected by same-entity resolver"
    );
    assert_eq!(
        resolve_same_entity_component_ref_by_role(&store, 10, Some(ComponentRole::Mesh), 0),
        None,
        "explicit_ref == 0 must be rejected by same-entity resolver"
    );
    // First enabled component lookup on owner.
    assert_eq!(
        entity_first_enabled_component_by_role(&store, 10, Some(ComponentRole::Mesh)),
        Some(500)
    );
    assert_eq!(
        entity_first_enabled_component_by_role(&store, 10, Some(ComponentRole::Material)),
        None
    );

    // Mismatched role fails closed with no fallback to local BoxMesh(500).
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 200),
        None,
        "Material must not satisfy Mesh role"
    );
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 300),
        None,
        "Collider must not satisfy Mesh role"
    );
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Material), 100),
        None,
        "Mesh must not satisfy Material role"
    );
    // `accepts: None` (Logic SOURCE/TARGET_COMPONENT) resolves any live enabled role.
    for cid in [100u64, 200, 300, 400] {
        assert_eq!(
            resolve_component_ref_by_role(&store, None, cid),
            Some(cid),
            "unconstrained ComponentRef must resolve component {cid}"
        );
    }
    // Disabled / detached / trashed owner stay fail-closed even when `accepts: None`.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(8),
            component_id: 400,
            enabled: false,
        })
        .is_success());
    assert_eq!(resolve_component_ref_by_role(&store, None, 400), None);
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: ts(9),
            component_id: 300,
        })
        .is_success());
    assert_eq!(resolve_component_ref_by_role(&store, None, 300), None);
    store
        .move_to_trash_sparse(20, ts(10))
        .expect("trash owner 20");
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 100),
        None
    );
    assert_eq!(resolve_component_ref_by_role(&store, None, 200), None);
    assert_eq!(
        resolve_same_entity_component_ref_by_role(&store, 20, Some(ComponentRole::Mesh), 100),
        None,
        "trashed owner must fail closed in same-entity resolver"
    );
    assert_eq!(
        entity_first_enabled_component_by_role(&store, 20, Some(ComponentRole::Mesh)),
        None,
        "trashed owner must fail closed in first-enabled lookup"
    );
}

/// s-770: Renderer / Mesh / Material / Collider value-type views and wrong-role rejection.
#[test]
fn s770_asset_views_and_renderer_reject_swapped_roles() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    spawn(&mut store, 20, 2);
    attach(&mut store, 3, 1, 20, ComponentKind::BoxMesh);
    attach(&mut store, 4, 2, 20, ComponentKind::Material);
    attach(&mut store, 5, 3, 10, ComponentKind::MeshRenderer);
    attach(&mut store, 6, 4, 10, ComponentKind::BoxCollider);

    assert_eq!(
        entity_collider_asset_view(&store, 10),
        Some(ColliderAssetView::Box {
            half_extents: [0.5, 0.5, 0.5],
            offset: [0.0, 0.0, 0.0],
        })
    );
    assert_eq!(
        entity_mesh_asset_view(&store, 20),
        Some(MeshAssetView::Box {
            half_extents: [0.5, 0.5, 0.5],
            uv_scale: [1.0, 1.0, 1.0],
        })
    );
    assert_eq!(
        entity_material_asset_view(&store, 20),
        Some(MaterialAssetView::PbsMetallic {
            shader: 0,
            metallic: 0.0,
            roughness: 0.5,
            emissive_rgba: [0.0, 0.0, 0.0, 0.0],
        })
    );

    // Swapped roles (Material in Mesh slot, Mesh in Material slot) fail closed.
    set_component_ref(&mut store, 7, 3, edit_field_id::MESH_RENDERER_MESH, 2);
    set_component_ref(&mut store, 8, 3, edit_field_id::MESH_RENDERER_MATERIAL, 1);
    assert_eq!(entity_renderer_view(&store, 10), None);
    assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), None);

    // Correct roles resolve complete ResolvedRendererView.
    set_component_ref(&mut store, 9, 3, edit_field_id::MESH_RENDERER_MESH, 1);
    set_component_ref(&mut store, 10, 3, edit_field_id::MESH_RENDERER_MATERIAL, 2);
    let resolved = entity_renderer_view(&store, 10).expect("resolved renderer view");
    assert_eq!(resolved.renderer_id, 3);
    assert_eq!(resolved.mesh_id, 1);
    assert_eq!(resolved.material_id, 2);
    assert_eq!(resolved.mesh.uniform_half_extent(), 0.5);
}

/// s-770: asset views fail closed on invalid property values (NaN / <=0 / out-of-range /
/// wrong PropValue variant) and invalid component states (disabled / detached / trashed),
/// and `entity_component_grabbable` shares the same valid-collider gate.
#[test]
fn s770_asset_views_fail_closed_on_invalid_values_and_states() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
    attach(&mut store, 3, 2, 10, ComponentKind::BoxCollider);
    attach(&mut store, 4, 3, 10, ComponentKind::Material);
    attach(&mut store, 5, 4, 10, ComponentKind::Grabbable);
    assert!(entity_component_grabbable(&store, 10));

    // Corrupt BoxCollider size via direct LWW overwrite -> ColliderAssetView & Grabbable both reject.
    for bad_size in [
        PropValue::F32x3([f32::NAN, 0.5, 0.5]),
        PropValue::F32x3([0.0, 0.5, 0.5]),
        PropValue::F32x3([-1.0, 0.5, 0.5]),
        PropValue::F32(0.5), // wrong variant
    ] {
        let mut s = store.clone();
        assert!(s
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(20),
                component_id: 2,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: bad_size,
            })
            .is_success());
        assert_eq!(collider_asset_view(&s, 2), None);
        assert_eq!(entity_collider_asset_view(&s, 10), None);
        assert!(
            !entity_component_grabbable(&s, 10),
            "invalid BoxCollider size must fail-closed entity_component_grabbable"
        );
    }

    // Corrupt BoxMesh size / uv_scale -> MeshAssetView rejects.
    for (fid, val) in [
        (
            edit_field_id::BOX_MESH_SIZE,
            PropValue::F32x3([f32::NAN, 0.5, 0.5]),
        ),
        (
            edit_field_id::BOX_MESH_SIZE,
            PropValue::F32x3([0.0, 0.5, 0.5]),
        ),
        (
            edit_field_id::BOX_MESH_SIZE,
            PropValue::F32x3([-0.5, 0.5, 0.5]),
        ),
        (edit_field_id::BOX_MESH_SIZE, PropValue::U32(1)),
        (
            edit_field_id::BOX_MESH_UV_SCALE,
            PropValue::F32x3([1.0, f32::INFINITY, 1.0]),
        ),
    ] {
        let mut s = store.clone();
        assert!(s
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(21),
                component_id: 1,
                prop_key: fid,
                value: val,
            })
            .is_success());
        assert_eq!(mesh_asset_view(&s, 1), None);
    }

    // Corrupt Material properties (shader > 1, roughness < 0.04, metallic out of [0,1], NaN emissive, wrong variant).
    for (fid, val) in [
        (edit_field_id::MATERIAL_SHADER, PropValue::U32(2)),
        (edit_field_id::MATERIAL_SHADER, PropValue::F32(0.0)),
        (edit_field_id::MATERIAL_ROUGHNESS, PropValue::F32(0.03)),
        (edit_field_id::MATERIAL_ROUGHNESS, PropValue::F32(f32::NAN)),
        (edit_field_id::MATERIAL_METALLIC, PropValue::F32(-0.1)),
        (edit_field_id::MATERIAL_METALLIC, PropValue::F32(1.5)),
        (
            edit_field_id::MATERIAL_EMISSIVE_RGBA,
            PropValue::F32x4([0.0, f32::NAN, 0.0, 0.0]),
        ),
    ] {
        let mut s = store.clone();
        assert!(s
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(22),
                component_id: 3,
                prop_key: fid,
                value: val,
            })
            .is_success());
        assert_eq!(material_asset_view(&s, 3), None);
    }

    // Disabled / detached / trashed owner all return None.
    let mut s_dis = store.clone();
    assert!(s_dis
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(30),
            component_id: 1,
            enabled: false,
        })
        .is_success());
    assert_eq!(mesh_asset_view(&s_dis, 1), None);

    let mut s_det = store.clone();
    assert!(s_det
        .apply(CrdtOp::DetachComponent {
            ts: ts(30),
            component_id: 2,
        })
        .is_success());
    assert_eq!(collider_asset_view(&s_det, 2), None);

    let mut s_trash = store.clone();
    s_trash.move_to_trash_sparse(10, ts(30)).expect("trash 10");
    assert_eq!(mesh_asset_view(&s_trash, 1), None);
    assert_eq!(collider_asset_view(&s_trash, 2), None);
    assert_eq!(material_asset_view(&s_trash, 3), None);
}

/// s-770: `SimPatch::SetProceduralBounds` prefers `Collider` over `Mesh`, emits no patch
/// when non-bounds fields (e.g. `BOX_MESH_UV_SCALE`) or disabled components are edited, and
/// clears bounds to `[0.0; 3]` on disable / detach.
#[test]
fn s770_procedural_bounds_patch_precedence_no_churn_and_clear() {
    use crate::scene_store::patch::SimPatch;

    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    let _ = store.drain_patches();

    // Attach BoxMesh -> emits mesh default bounds [0.5; 3].
    attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
    let patches = store.drain_patches();
    assert!(patches.iter().any(|p| matches!(
        p,
        SimPatch::SetProceduralBounds {
            half_extents,
            corner_radius,
            ..
        } if *half_extents == [0.5, 0.5, 0.5] && *corner_radius == 0.0
    )));

    // Editing BOX_MESH_UV_SCALE does not change bounds -> must emit NO SetProceduralBounds.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(3),
            component_id: 1,
            prop_key: edit_field_id::BOX_MESH_UV_SCALE,
            value: PropValue::F32x3([2.0, 2.0, 2.0]),
        })
        .is_success());
    assert!(
        store
            .drain_patches()
            .iter()
            .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
        "UV scale edit must not churn SetProceduralBounds"
    );

    // Attach BoxCollider with larger size -> Collider wins over Mesh.
    attach(&mut store, 4, 2, 10, ComponentKind::BoxCollider);
    let _ = store.drain_patches();
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(5),
            component_id: 2,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3([2.0, 4.0, 6.0]),
        })
        .is_success());
    let patches = store.drain_patches();
    assert!(patches.iter().any(|p| matches!(
        p,
        SimPatch::SetProceduralBounds { half_extents, .. } if *half_extents == [2.0, 4.0, 6.0]
    )));

    // While Collider is active, editing BoxMesh size does not change projected bounds -> no patch.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(6),
            component_id: 1,
            prop_key: edit_field_id::BOX_MESH_SIZE,
            value: PropValue::F32x3([8.0, 8.0, 8.0]),
        })
        .is_success());
    assert!(
        store
            .drain_patches()
            .iter()
            .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
        "mesh resize while collider takes precedence must not emit duplicate bounds patch"
    );

    // Disable BoxCollider -> falls back to BoxMesh ([8.0; 3]).
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(7),
            component_id: 2,
            enabled: false,
        })
        .is_success());
    let patches = store.drain_patches();
    assert!(patches.iter().any(|p| matches!(
        p,
        SimPatch::SetProceduralBounds { half_extents, .. } if *half_extents == [8.0, 8.0, 8.0]
    )));

    // Editing disabled BoxCollider emits NO SetProceduralBounds.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(8),
            component_id: 2,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3([10.0, 10.0, 10.0]),
        })
        .is_success());
    assert!(
        store
            .drain_patches()
            .iter()
            .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
        "disabled collider edit must not emit SetProceduralBounds"
    );

    // Detach BoxMesh -> clears bounds to [0.0; 3].
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: ts(9),
            component_id: 1,
        })
        .is_success());
    let patches = store.drain_patches();
    assert!(patches.iter().any(|p| matches!(
        p,
        SimPatch::SetProceduralBounds {
            half_extents,
            corner_radius,
            ..
        } if *half_extents == [0.0, 0.0, 0.0] && *corner_radius == 0.0
    )));
}

/// s-772: SphereMesh + SphereCollider role views, cross-entity MeshRenderer Box↔Sphere swap,
/// SetProceduralBounds corner_radius projection (with no churn on Segments edit), and fail-closed
/// quarantine against corrupted LWW properties.
#[test]
fn s772_sphere_mesh_and_collider_views_role_swap_bounds_and_fail_closed() {
    use crate::scene_store::SimPatch;

    let mut store = SceneStore::new();
    for (lamport, node, parent) in [(1u64, 10u32, None), (2, 20, Some(10)), (3, 30, Some(10))] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node,
                parent,
            })
            .is_success());
    }

    attach(&mut store, 4, 1, 10, ComponentKind::ObjectRoot);
    attach(&mut store, 5, 2, 10, ComponentKind::Grabbable);
    attach(&mut store, 6, 3, 20, ComponentKind::MeshRenderer);
    attach(&mut store, 7, 4, 20, ComponentKind::Material);
    attach(&mut store, 8, 5, 30, ComponentKind::SphereMesh);
    let _ = store.drain_patches();

    // SphereMesh default values: radius = 0.5, segments = Medium (24).
    assert_eq!(
        mesh_asset_view(&store, 5),
        Some(MeshAssetView::Sphere {
            radius: 0.5,
            segments: 24,
        })
    );
    assert_eq!(
        entity_procedural_bounds_projection(&store, 30),
        Some(([0.5, 0.5, 0.5], 0.5))
    );

    // Editing SphereMesh Radius updates bounds & corner_radius.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(9),
            component_id: 5,
            prop_key: edit_field_id::SPHERE_MESH_RADIUS,
            value: PropValue::F32(1.25),
        })
        .is_success());
    let patches = store.drain_patches();
    assert!(patches.iter().any(|p| matches!(
        p,
        SimPatch::SetProceduralBounds {
            slot: 30,
            half_extents,
            offset: [0.0, 0.0, 0.0],
            corner_radius,
        } if *half_extents == [1.25, 1.25, 1.25] && *corner_radius == 1.25
    )));

    // Editing SphereMesh Segments (High = 2 -> 36) updates view without churning SetProceduralBounds.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(10),
            component_id: 5,
            prop_key: edit_field_id::SPHERE_MESH_SEGMENTS,
            value: PropValue::U32(2),
        })
        .is_success());
    assert!(
        store
            .drain_patches()
            .iter()
            .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
        "Segments preset edit must not churn SetProceduralBounds"
    );
    assert_eq!(
        mesh_asset_view(&store, 5),
        Some(MeshAssetView::Sphere {
            radius: 1.25,
            segments: 36,
        })
    );

    // Cross-entity MeshRenderer -> SphereMesh + Material resolves ResolvedRendererView.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(11),
            component_id: 3,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(5),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(12),
            component_id: 3,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(4),
        })
        .is_success());
    let resolved = entity_renderer_view(&store, 20).expect("resolved sphere renderer");
    assert_eq!(resolved.mesh_id, 5);
    assert_eq!(
        resolved.mesh,
        MeshAssetView::Sphere {
            radius: 1.25,
            segments: 36,
        }
    );
    assert_eq!(entity_projected_draw_mesh(&store, 20), Some(resolved.mesh));
    assert_eq!(entity_projected_draw_half_extent(&store, 20), Some(1.25));

    // Swap MeshRenderer.MESH to BoxMesh (same ComponentRole::Mesh) -> view flips to Box.
    attach(&mut store, 13, 6, 30, ComponentKind::BoxMesh);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(14),
            component_id: 3,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(6),
        })
        .is_success());
    assert!(matches!(
        entity_projected_draw_mesh(&store, 20),
        Some(MeshAssetView::Box { .. })
    ));
    // Swap back to SphereMesh.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(15),
            component_id: 3,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(5),
        })
        .is_success());
    assert!(matches!(
        entity_projected_draw_mesh(&store, 20),
        Some(MeshAssetView::Sphere {
            radius,
            segments: 36,
        }) if (radius - 1.25).abs() < 1e-6
    ));

    // No collider yet -> ObjectRoot not grabbable.
    assert!(!entity_component_grabbable(&store, 10));

    // Attach SphereCollider under ObjectRoot -> grabbable + SPHERE tape shape.
    attach(&mut store, 16, 7, 30, ComponentKind::SphereCollider);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(17),
            component_id: 7,
            prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
            value: PropValue::F32(0.85),
        })
        .is_success());
    assert!(entity_component_grabbable(&store, 10));
    assert!(!entity_component_grabbable(&store, 30));
    assert_eq!(entity_collider_promote_target(&store, 30), 10);
    let col_view =
        entity_object_root_collider_view(&store, 10).expect("ObjectRoot sphere collider");
    assert_eq!(col_view, ColliderAssetView::Sphere { radius: 0.85 });
    assert_eq!(
        col_view.to_tape_collider_shape(),
        crate::tape::ColliderShape::sphere(0.85)
    );
    assert_eq!(entity_grab_hit_half_extent(&store, 10), Some(0.85));

    // Fail-closed: corrupt SphereCollider radius -> ColliderAssetView & Grabbable reject.
    for (lamport, bad) in [
        (20, PropValue::F32(0.0)),
        (21, PropValue::F32(-1.0)),
        (22, PropValue::F32(f32::NAN)),
        (23, PropValue::F32(f32::INFINITY)),
        (24, PropValue::U32(1)),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(lamport),
                component_id: 7,
                prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
                value: bad,
            })
            .is_success());
        assert_eq!(collider_asset_view(&store, 7), None);
        assert!(!entity_component_grabbable(&store, 10));
    }

    // Fail-closed: corrupt SphereMesh radius or segments -> MeshAssetView & Renderer reject.
    for (lamport, key, bad) in [
        (30, edit_field_id::SPHERE_MESH_RADIUS, PropValue::F32(0.0)),
        (31, edit_field_id::SPHERE_MESH_RADIUS, PropValue::F32(-0.5)),
        (
            32,
            edit_field_id::SPHERE_MESH_RADIUS,
            PropValue::F32(f32::NAN),
        ),
        (33, edit_field_id::SPHERE_MESH_RADIUS, PropValue::F32(0.5)),
        (34, edit_field_id::SPHERE_MESH_SEGMENTS, PropValue::U32(99)),
        (35, edit_field_id::SPHERE_MESH_SEGMENTS, PropValue::F32(1.0)),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(lamport),
                component_id: 5,
                prop_key: key,
                value: bad,
            })
            .is_success());
        if lamport == 33 {
            assert!(mesh_asset_view(&store, 5).is_some());
            assert!(entity_renderer_view(&store, 20).is_some());
        } else {
            assert_eq!(mesh_asset_view(&store, 5), None);
            assert_eq!(entity_renderer_view(&store, 20), None);
        }
    }
}

#[test]
fn s787_rigid_body_sim_arena_summary_snapshot_and_duplicate_roundtrip() {
    use crate::scene_store::{duplicate_subtree_in_store, ExternalRefPolicy, RoomSnapshot};
    use crate::sim_arena::{SimArena, COMP_RIGID_BODY};

    let mut store = SceneStore::new();
    let mut arena = SimArena::with_slots(32);

    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 101,
            owner: 10,
            kind: ComponentKind::RigidBody,
        })
        .is_success());

    // Drain patches into SimArena -> COMP_RIGID_BODY summary bits set on slot 10.
    let patches = store.drain_patches();
    arena.step0_carry_and_apply_patches(&patches);
    assert_eq!(arena.attached_bits(10) & COMP_RIGID_BODY, COMP_RIGID_BODY);
    assert_eq!(arena.enabled_bits(10) & COMP_RIGID_BODY, COMP_RIGID_BODY);
    assert!(entity_has_component_authoring_role(&store, 10));

    // Defaults: Dynamic, 1.0 kg, GravityScale 1.0, LinearDamping 0.0.
    assert_eq!(
        entity_rigid_body_view(&store, 10),
        Some(RigidBodyView {
            motion_type: RigidBodyMotionType::Dynamic,
            mass: 1.0,
            gravity_scale: 1.0,
            linear_damping: 0.0,
        })
    );

    // Edit MotionType = Kinematic (1), Mass = 5.0 kg, GravityScale = -2.5, LinearDamping = 0.4.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(3),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
            value: PropValue::U32(RigidBodyMotionType::Kinematic.as_u32()),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(4),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(5.0),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(5),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            value: PropValue::F32(-2.5),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(6),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            value: PropValue::F32(0.4),
        })
        .is_success());
    assert_eq!(
        entity_rigid_body_view(&store, 10),
        Some(RigidBodyView {
            motion_type: RigidBodyMotionType::Kinematic,
            mass: 5.0,
            gravity_scale: -2.5,
            linear_damping: 0.4,
        })
    );

    // RoomSnapshot wire proto roundtrip preserves RigidBody + MotionType + Mass + GravityScale + LinearDamping.
    let snap = RoomSnapshot::from_scene_store(&store, 1, 6, [0u8; 32]);
    let proto = snap.to_proto();
    let restored = RoomSnapshot::from_proto(&proto).to_scene_store();
    assert_eq!(
        entity_rigid_body_view(&restored, 10),
        Some(RigidBodyView {
            motion_type: RigidBodyMotionType::Kinematic,
            mass: 5.0,
            gravity_scale: -2.5,
            linear_damping: 0.4,
        })
    );

    // Duplicate subtree preserves all RigidBody dynamics parameters on the cloned entity.
    let mut next_eid = 20u32;
    let mut next_cid = 200u64;
    let remap = duplicate_subtree_in_store(
        &mut store,
        10,
        None,
        || {
            let id = next_eid;
            next_eid += 1;
            Some(id)
        },
        || {
            let id = next_cid;
            next_cid += 1;
            Some(id)
        },
        ExternalRefPolicy::Keep,
        ts(7),
    )
    .expect("duplicate RigidBody subtree");
    let dup_eid = remap.root_entity_id;
    let dup_patches = store.drain_patches();
    arena.step0_carry_and_apply_patches(&dup_patches);
    assert_eq!(
        arena.enabled_bits(dup_eid) & COMP_RIGID_BODY,
        COMP_RIGID_BODY
    );
    assert_eq!(
        entity_rigid_body_view(&store, dup_eid),
        Some(RigidBodyView {
            motion_type: RigidBodyMotionType::Kinematic,
            mass: 5.0,
            gravity_scale: -2.5,
            linear_damping: 0.4,
        })
    );

    // Fail-closed: corrupt MotionType / Mass / GravityScale / LinearDamping rejects view.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(8),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
            value: PropValue::U32(99),
        })
        .is_success());
    assert_eq!(rigid_body_view(&store, 101), None);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(9),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
            value: PropValue::U32(RigidBodyMotionType::Dynamic.as_u32()),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(10),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(0.0),
        })
        .is_success());
    assert_eq!(rigid_body_view(&store, 101), None);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(11),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(2.0),
        })
        .is_success());
    assert!(rigid_body_view(&store, 101).is_some());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(12),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            value: PropValue::F32(99.0),
        })
        .is_success());
    assert_eq!(rigid_body_view(&store, 101), None);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(13),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            value: PropValue::F32(1.0),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(14),
            component_id: 101,
            prop_key: edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            value: PropValue::F32(1.5),
        })
        .is_success());
    assert_eq!(rigid_body_view(&store, 101), None);

    // Disable clears enabled_masks bit while keeping attached_masks bit; detach clears both.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(15),
            component_id: 101,
            enabled: false,
        })
        .is_success());
    let dis_patches = store.drain_patches();
    arena.step0_carry_and_apply_patches(&dis_patches);
    assert_eq!(arena.attached_bits(10) & COMP_RIGID_BODY, COMP_RIGID_BODY);
    assert_eq!(arena.enabled_bits(10) & COMP_RIGID_BODY, 0);
    assert_eq!(entity_rigid_body_view(&store, 10), None);

    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: ts(16),
            component_id: 101,
        })
        .is_success());
    let det_patches = store.drain_patches();
    arena.step0_carry_and_apply_patches(&det_patches);
    assert_eq!(arena.attached_bits(10) & COMP_RIGID_BODY, 0);
    assert_eq!(arena.enabled_bits(10) & COMP_RIGID_BODY, 0);
}

/// s-788: `RigidBody` takes priority over `ObjectRoot` as the enclosing body/grab scope root,
/// nested `RigidBody` cuts boundaries cleanly, and disabling/detaching `RigidBody` falls back
/// to `ObjectRoot` without split targets. `SetComponentProperty` on `RigidBody` bumps
/// `component_projection_rev` so host-server sync runs immediately.
#[test]
fn s788_rigid_body_priority_nested_boundary_and_object_root_fallback() {
    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    // (a) ObjectRoot(10, Grabbable) -> child(20, RigidBody) -> col(30, BoxCollider(0.4))
    for (node, parent, lamport) in [(10, None, 1), (20, Some(10), 2), (30, Some(20), 3)] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node,
                parent,
            })
            .is_success());
    }
    for (cid, owner, kind, lamport) in [
        (101, 10, ComponentKind::ObjectRoot, 4),
        (102, 10, ComponentKind::Grabbable, 5),
        (103, 20, ComponentKind::RigidBody, 6),
        (104, 30, ComponentKind::BoxCollider, 7),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(lamport),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(8),
            component_id: 104,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3([0.4, 0.4, 0.4]),
        })
        .is_success());

    // Child RigidBody(20) wins over enclosing ObjectRoot(10) for col(30).
    assert_eq!(entity_enclosing_rigid_body(&store, 30), Some(20));
    assert_eq!(entity_enclosing_body_or_object_root(&store, 30), Some(20));
    assert_eq!(entity_collider_promote_target(&store, 30), 20);
    assert_eq!(entity_object_root_collider_view(&store, 10), None);
    assert_eq!(
        entity_object_root_collider_view(&store, 20),
        Some(ColliderAssetView::Box {
            half_extents: [0.4, 0.4, 0.4],
            offset: [0.0, 0.0, 0.0],
        })
    );
    // Grab on 10 does not cross into child RigidBody(20) scope; neither 10 nor 20 is grabbable yet.
    assert!(!entity_component_grabbable(&store, 10));
    assert!(!entity_component_grabbable(&store, 20));
    assert!(!entity_component_grabbable(&store, 30));

    // Attaching Grabbable on 20 (or its descendant 30) makes 20 — and only 20 — the grab target.
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(9),
            component_id: 105,
            owner: 20,
            kind: ComponentKind::Grabbable,
        })
        .is_success());
    assert!(entity_component_grabbable(&store, 20));
    assert!(!entity_component_grabbable(&store, 10));
    assert!(!entity_component_grabbable(&store, 30));

    // (b) Disabling RigidBody(103) falls back cleanly to ObjectRoot(10).
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(10),
            component_id: 103,
            enabled: false,
        })
        .is_success());
    assert_eq!(entity_enclosing_rigid_body(&store, 30), None);
    assert_eq!(entity_enclosing_body_or_object_root(&store, 30), Some(10));
    assert_eq!(entity_collider_promote_target(&store, 30), 10);
    assert_eq!(
        entity_object_root_collider_view(&store, 10),
        Some(ColliderAssetView::Box {
            half_extents: [0.4, 0.4, 0.4],
            offset: [0.0, 0.0, 0.0],
        })
    );
    assert!(entity_component_grabbable(&store, 10));
    assert!(!entity_component_grabbable(&store, 20));

    // Re-enabling RigidBody(103) restores 20 as body root.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(11),
            component_id: 103,
            enabled: true,
        })
        .is_success());
    assert_eq!(entity_collider_promote_target(&store, 30), 20);
    assert!(entity_component_grabbable(&store, 20));
    assert!(!entity_component_grabbable(&store, 10));

    // (c) Nested RigidBody cuts boundary: outer(100: RB+Box 0.5) -> inner(101: RB+Sphere 0.25) -> leaf(102: Box 0.9)
    for (node, parent, lamport) in [(100, None, 20), (101, Some(100), 21), (102, Some(101), 22)] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node,
                parent,
            })
            .is_success());
    }
    for (cid, owner, kind, lamport) in [
        (201, 100, ComponentKind::RigidBody, 23),
        (202, 100, ComponentKind::BoxCollider, 24),
        (203, 101, ComponentKind::RigidBody, 25),
        (204, 101, ComponentKind::SphereCollider, 26),
        (205, 102, ComponentKind::BoxCollider, 27),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(lamport),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(28),
            component_id: 204,
            prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
            value: PropValue::F32(0.25),
        })
        .is_success());
    assert_eq!(entity_collider_promote_target(&store, 100), 100);
    assert_eq!(entity_collider_promote_target(&store, 101), 101);
    assert_eq!(entity_collider_promote_target(&store, 102), 101);
    assert_eq!(
        entity_object_root_collider_view(&store, 100),
        Some(ColliderAssetView::Box {
            half_extents: [0.5, 0.5, 0.5],
            offset: [0.0, 0.0, 0.0],
        })
    );
    assert_eq!(
        entity_object_root_collider_view(&store, 101),
        Some(ColliderAssetView::Sphere { radius: 0.25 })
    );

    // (d) Parent RigidBody(200) -> child ObjectRoot(201) + BoxCollider(0.7):
    //     upward resolution and downward exclusive BFS stay strictly dual.
    for (node, parent, lamport) in [(200, None, 30), (201, Some(200), 31)] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node,
                parent,
            })
            .is_success());
    }
    for (cid, owner, kind, lamport) in [
        (301, 200, ComponentKind::RigidBody, 32),
        (302, 201, ComponentKind::ObjectRoot, 33),
        (303, 201, ComponentKind::BoxCollider, 34),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(lamport),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(35),
            component_id: 303,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3([0.7, 0.7, 0.7]),
        })
        .is_success());
    assert_eq!(entity_enclosing_body_or_object_root(&store, 201), Some(200));
    assert_eq!(entity_collider_promote_target(&store, 201), 200);
    assert_eq!(
        entity_object_root_collider_view(&store, 200),
        Some(ColliderAssetView::Box {
            half_extents: [0.7, 0.7, 0.7],
            offset: [0.0, 0.0, 0.0],
        })
    );

    // (e) SetComponentProperty on RigidBody advances component_projection_rev.
    let rev_before = store.component_projection_rev();
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(36),
            component_id: 301,
            prop_key: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(4.0),
        })
        .is_success());
    let rev_after_mass = store.component_projection_rev();
    assert!(
        rev_after_mass > rev_before,
        "RigidBody.Mass edit must advance component_projection_rev"
    );
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(37),
            component_id: 301,
            prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
            value: PropValue::U32(RigidBodyMotionType::Kinematic.as_u32()),
        })
        .is_success());
    assert!(
        store.component_projection_rev() > rev_after_mass,
        "RigidBody.MotionType edit must advance component_projection_rev"
    );
}

#[test]
fn s814_static_mesh_projection_and_known_blake3_scan() {
    let mut store = SceneStore::new();
    let hex_a = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
    let hex_b = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let uri_a = format!("alch:///blob/{hex_a}");
    let uri_b = format!("alch://assets.example.org/blob/{hex_b}");

    store.seed_node(50, Some(0));
    for (cid, kind, lamport) in [
        (5001, ComponentKind::StaticMesh, 2),
        (5002, ComponentKind::Material, 3),
        (5003, ComponentKind::MeshRenderer, 4),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(lamport),
                component_id: cid,
                owner: 50,
                kind,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(5),
            component_id: 5003,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(5001),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(6),
            component_id: 5003,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(5002),
        })
        .is_success());

    // Unset URI -> fail-closed None (not drawn, not listed for remount).
    assert_eq!(mesh_asset_view(&store, 5001), None);
    assert_eq!(entity_projected_draw_mesh(&store, 50), None);
    assert!(collect_resolved_static_mesh_uris(&store).is_empty());
    assert!(!scene_contains_blob_blake3(&store, hex_a));

    // Valid relative URI -> MeshAssetView::Static + known blake3 + resolved list.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(7),
            component_id: 5001,
            prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
            value: PropValue::Bytes(uri_a.as_bytes().to_vec()),
        })
        .is_success());
    let expected_digest = alchemy_protocol::decode_blake3_hex_32(hex_a).unwrap();
    assert_eq!(
        mesh_asset_view(&store, 5001),
        Some(MeshAssetView::Static {
            blake3: expected_digest
        })
    );
    assert_eq!(
        entity_projected_draw_mesh(&store, 50),
        Some(MeshAssetView::Static {
            blake3: expected_digest
        })
    );
    assert_eq!(static_mesh_asset_uri(&store, 5001), Some(uri_a.as_str()));
    assert!(scene_contains_blob_blake3(&store, hex_a));
    assert!(!scene_contains_blob_blake3(&store, hex_b));
    assert_eq!(
        collect_resolved_static_mesh_uris(&store),
        vec![(50, uri_a.clone())]
    );

    // Federated URI also resolves and preserves authority for client-side gate.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(8),
            component_id: 5001,
            prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
            value: PropValue::Bytes(uri_b.as_bytes().to_vec()),
        })
        .is_success());
    assert_eq!(
        collect_resolved_static_mesh_uris(&store),
        vec![(50, uri_b.clone())]
    );
    assert!(scene_contains_blob_blake3(&store, hex_b));
    assert!(!scene_contains_blob_blake3(&store, hex_a));

    // Disabled StaticMesh fails closed for draw but attached record still tracks known blake3.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(9),
            component_id: 5001,
            enabled: false,
        })
        .is_success());
    assert_eq!(entity_projected_draw_mesh(&store, 50), None);
    assert!(collect_resolved_static_mesh_uris(&store).is_empty());
    assert!(scene_contains_blob_blake3(&store, hex_b));
}

#[test]
fn s883_box_collider_offset_projects_to_view_bounds_patch_and_fails_closed() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    attach(&mut store, 2, 1, 10, ComponentKind::ObjectRoot);
    attach(&mut store, 3, 2, 10, ComponentKind::Grabbable);
    attach(&mut store, 4, 3, 10, ComponentKind::BoxCollider);
    let _ = store.drain_patches();

    assert_eq!(
        entity_box_collider_offset(&store, 10),
        Some([0.0, 0.0, 0.0])
    );

    // Set anisotropic thin Canvas header bar Size + Offset.
    let size = [0.5_f32, 0.04, 0.02];
    let offset = [0.0_f32, 0.28, -0.01];
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(10),
            component_id: 3,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3(size),
        })
        .is_success());
    let _ = store.drain_patches();

    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(11),
            component_id: 3,
            prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
            value: PropValue::F32x3(offset),
        })
        .is_success());
    let patches = store.drain_patches();
    assert!(
        patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds {
                slot: 10,
                half_extents,
                offset: p_off,
                ..
            } if *half_extents == size && *p_off == offset
        )),
        "editing BOX_COLLIDER_OFFSET must emit SetProceduralBounds with offset"
    );

    assert_eq!(entity_box_collider_offset(&store, 10), Some(offset));
    assert_eq!(
        entity_grab_hit_collider_view(&store, 10),
        Some(ColliderAssetView::Box {
            half_extents: size,
            offset,
        })
    );

    // Re-writing the exact same Offset must NOT churn SetProceduralBounds.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(12),
            component_id: 3,
            prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
            value: PropValue::F32x3(offset),
        })
        .is_success());
    assert!(
        store
            .drain_patches()
            .iter()
            .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
        "no-op Offset write must not churn SetProceduralBounds"
    );

    // Corrupt Offset via direct LWW write (NaN / Inf / wrong variant) -> fail-closed.
    for (lamport, bad) in [
        (20, PropValue::F32x3([f32::NAN, 0.0, 0.0])),
        (21, PropValue::F32x3([0.0, f32::INFINITY, 0.0])),
        (22, PropValue::F32(1.0)),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(lamport),
                component_id: 3,
                prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
                value: bad,
            })
            .is_success());
        assert_eq!(entity_collider_asset_view(&store, 10), None);
        assert_eq!(entity_grab_hit_collider_view(&store, 10), None);
        assert!(!entity_component_grabbable(&store, 10));
    }
}

#[test]
fn s884_canvas_drives_box_collider_size_and_offset_and_tracks_dimension_changes() {
    use super::super::registry::UI_CANVAS_DEFAULT_HEIGHT_M;
    use super::super::registry::UI_CANVAS_DEFAULT_WIDTH_M;

    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    attach(&mut store, 2, 1, 10, ComponentKind::ObjectRoot);
    attach(&mut store, 3, 2, 10, ComponentKind::Grabbable);
    attach(&mut store, 4, 3, 10, ComponentKind::BoxCollider);
    attach(&mut store, 5, 4, 10, ComponentKind::Canvas);

    // Author custom BoxCollider Size & Offset in CRDT before driving.
    let authored_size = [0.2_f32, 0.25, 0.3];
    let authored_offset = [0.4_f32, -0.2, 0.15];
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(10),
            component_id: 3,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3(authored_size),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(11),
            component_id: 3,
            prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
            value: PropValue::F32x3(authored_offset),
        })
        .is_success());
    let _ = store.drain_patches();

    // Unset Canvas.Collider (default 0) -> not driven; BoxCollider uses authored CRDT values.
    assert_eq!(resolve_canvas_driven_box_collider(&store, 3), None);
    assert!(!is_box_collider_field_driven(
        &store,
        3,
        edit_field_id::BOX_COLLIDER_SIZE
    ));
    assert!(!is_box_collider_field_driven(
        &store,
        3,
        edit_field_id::BOX_COLLIDER_OFFSET
    ));
    assert_eq!(
        collider_asset_view(&store, 3),
        Some(ColliderAssetView::Box {
            half_extents: authored_size,
            offset: authored_offset,
        })
    );

    // Bind Canvas(4).Collider -> BoxCollider(3).
    let rev_before = store.component_projection_rev();
    set_component_ref(&mut store, 12, 4, edit_field_id::UI_CANVAS_COLLIDER, 3);
    assert!(
        store.component_projection_rev() > rev_before,
        "setting UI_CANVAS_COLLIDER must advance component_projection_rev"
    );

    let default_driven_he = [
        UI_CANVAS_DEFAULT_WIDTH_M * 0.5,
        UI_CANVAS_DEFAULT_HEIGHT_M * 0.5,
        UI_CANVAS_DRIVEN_COLLIDER_HALF_Z,
    ];
    assert_eq!(
        resolve_canvas_driven_box_collider(&store, 3),
        Some(DrivenBoxCollider {
            driver_canvas_id: 4,
            half_extents: default_driven_he,
            offset: [0.0, 0.0, 0.0],
        })
    );
    assert!(is_box_collider_field_driven(
        &store,
        3,
        edit_field_id::BOX_COLLIDER_SIZE
    ));
    assert!(is_box_collider_field_driven(
        &store,
        3,
        edit_field_id::BOX_COLLIDER_OFFSET
    ));
    assert_eq!(
        collider_asset_view(&store, 3),
        Some(ColliderAssetView::Box {
            half_extents: default_driven_he,
            offset: [0.0, 0.0, 0.0],
        })
    );
    assert_eq!(
        entity_grab_hit_collider_view(&store, 10),
        Some(ColliderAssetView::Box {
            half_extents: default_driven_he,
            offset: [0.0, 0.0, 0.0],
        })
    );
    let bind_patches = store.drain_patches();
    assert!(
        bind_patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds {
                slot: 10,
                half_extents,
                offset,
                ..
            } if *half_extents == default_driven_he && *offset == [0.0, 0.0, 0.0]
        )),
        "binding Canvas.Collider must emit SetProceduralBounds with driven bounds"
    );

    // Resize Canvas width_m / height_m -> effective Size updates immediately, CRDT stays untouched.
    let rev_before_resize = store.component_projection_rev();
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(20),
            component_id: 4,
            prop_key: edit_field_id::UI_CANVAS_WIDTH_M,
            value: PropValue::F32(2.4),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(21),
            component_id: 4,
            prop_key: edit_field_id::UI_CANVAS_HEIGHT_M,
            value: PropValue::F32(1.2),
        })
        .is_success());
    assert!(store.component_projection_rev() > rev_before_resize);
    let resized_he = [1.2, 0.6, UI_CANVAS_DRIVEN_COLLIDER_HALF_Z];
    assert_eq!(
        collider_asset_view(&store, 3),
        Some(ColliderAssetView::Box {
            half_extents: resized_he,
            offset: [0.0, 0.0, 0.0],
        })
    );
    assert_eq!(
        store.component_property(3, edit_field_id::BOX_COLLIDER_SIZE),
        Some(&PropValue::F32x3(authored_size)),
        "projection drive must never overwrite BoxCollider CRDT Size"
    );
    assert_eq!(
        store.component_property(3, edit_field_id::BOX_COLLIDER_OFFSET),
        Some(&PropValue::F32x3(authored_offset)),
        "projection drive must never overwrite BoxCollider CRDT Offset"
    );
    let resize_patches = store.drain_patches();
    assert!(resize_patches.iter().any(|p| matches!(
        p,
        SimPatch::SetProceduralBounds {
            slot: 10,
            half_extents,
            offset,
            ..
        } if *half_extents == resized_he && *offset == [0.0, 0.0, 0.0]
    )));

    // Disable Canvas -> drive releases and BoxCollider cleanly restores authored Size & Offset.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(30),
            component_id: 4,
            enabled: false,
        })
        .is_success());
    assert_eq!(resolve_canvas_driven_box_collider(&store, 3), None);
    assert_eq!(
        collider_asset_view(&store, 3),
        Some(ColliderAssetView::Box {
            half_extents: authored_size,
            offset: authored_offset,
        })
    );

    // Re-enable Canvas, then clear Canvas.Collider = 0 -> releases cleanly again.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(31),
            component_id: 4,
            enabled: true,
        })
        .is_success());
    assert!(resolve_canvas_driven_box_collider(&store, 3).is_some());
    set_component_ref(&mut store, 32, 4, edit_field_id::UI_CANVAS_COLLIDER, 0);
    assert_eq!(resolve_canvas_driven_box_collider(&store, 3), None);
    assert_eq!(
        collider_asset_view(&store, 3),
        Some(ColliderAssetView::Box {
            half_extents: authored_size,
            offset: authored_offset,
        })
    );
}

#[test]
fn s884_canvas_drive_fails_closed_on_invalid_targets_and_cross_object_root() {
    let mut store = SceneStore::new();

    // ObjectRoot A (100) with child Canvas (101) and child BoxCollider (102) + SphereCollider (103).
    spawn(&mut store, 100, 1);
    spawn_under(&mut store, 101, 100, 2);
    spawn_under(&mut store, 102, 100, 3);
    spawn_under(&mut store, 103, 100, 4);
    attach(&mut store, 5, 1, 100, ComponentKind::ObjectRoot);
    attach(&mut store, 6, 10, 101, ComponentKind::Canvas);
    attach(&mut store, 7, 11, 102, ComponentKind::BoxCollider);
    attach(&mut store, 8, 12, 103, ComponentKind::SphereCollider);

    // ObjectRoot B (200) with child BoxCollider (201) — different ObjectRoot scope.
    spawn(&mut store, 200, 9);
    spawn_under(&mut store, 201, 200, 10);
    attach(&mut store, 11, 20, 200, ComponentKind::ObjectRoot);
    attach(&mut store, 12, 21, 201, ComponentKind::BoxCollider);

    // Standalone entities without ObjectRoot: Canvas on 300, BoxCollider on 301.
    spawn(&mut store, 300, 13);
    spawn(&mut store, 301, 14);
    attach(&mut store, 15, 30, 300, ComponentKind::Canvas);
    attach(&mut store, 16, 31, 301, ComponentKind::BoxCollider);

    // 1) Same ObjectRoot scope across sibling child slots -> driven OK.
    set_component_ref(&mut store, 20, 10, edit_field_id::UI_CANVAS_COLLIDER, 11);
    assert_eq!(canvas_driven_target_collider_id(&store, 10), Some(11));
    assert!(resolve_canvas_driven_box_collider(&store, 11).is_some());

    // 2) Non-BoxCollider target (SphereCollider 12) -> fail-closed (not driven).
    set_component_ref(&mut store, 21, 10, edit_field_id::UI_CANVAS_COLLIDER, 12);
    assert_eq!(canvas_driven_target_collider_id(&store, 10), None);
    assert_eq!(resolve_canvas_driven_box_collider(&store, 12), None);
    assert!(!is_box_collider_field_driven(
        &store,
        12,
        edit_field_id::BOX_COLLIDER_SIZE
    ));

    // 3) Missing component ID (99999) -> fail-closed.
    set_component_ref(&mut store, 22, 10, edit_field_id::UI_CANVAS_COLLIDER, 99999);
    assert_eq!(canvas_driven_target_collider_id(&store, 10), None);
    assert_eq!(resolve_canvas_driven_box_collider(&store, 99999), None);

    // 4) Cross-ObjectRoot target (Canvas 10 under Root 100 -> BoxCollider 21 under Root 200) -> fail-closed.
    set_component_ref(&mut store, 23, 10, edit_field_id::UI_CANVAS_COLLIDER, 21);
    assert_eq!(canvas_driven_target_collider_id(&store, 10), None);
    assert_eq!(resolve_canvas_driven_box_collider(&store, 21), None);

    // 5) Separate entities with no enclosing ObjectRoot -> fail-closed.
    set_component_ref(&mut store, 24, 30, edit_field_id::UI_CANVAS_COLLIDER, 31);
    assert_eq!(canvas_driven_target_collider_id(&store, 30), None);
    assert_eq!(resolve_canvas_driven_box_collider(&store, 31), None);

    // 6) Disabled BoxCollider -> fail-closed.
    set_component_ref(&mut store, 25, 10, edit_field_id::UI_CANVAS_COLLIDER, 11);
    assert!(resolve_canvas_driven_box_collider(&store, 11).is_some());
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(26),
            component_id: 11,
            enabled: false,
        })
        .is_success());
    assert_eq!(canvas_driven_target_collider_id(&store, 10), None);
    assert_eq!(resolve_canvas_driven_box_collider(&store, 11), None);

    // 7) Multiple valid Canvas components targeting the same BoxCollider -> smallest ComponentId wins deterministically.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(27),
            component_id: 11,
            enabled: true,
        })
        .is_success());
    attach(&mut store, 28, 15, 101, ComponentKind::Canvas);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(29),
            component_id: 10,
            prop_key: edit_field_id::UI_CANVAS_WIDTH_M,
            value: PropValue::F32(1.6),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(30),
            component_id: 15,
            prop_key: edit_field_id::UI_CANVAS_WIDTH_M,
            value: PropValue::F32(3.0),
        })
        .is_success());
    set_component_ref(&mut store, 31, 15, edit_field_id::UI_CANVAS_COLLIDER, 11);
    assert_eq!(
        resolve_canvas_driven_box_collider(&store, 11)
            .map(|d| (d.driver_canvas_id, d.half_extents[0])),
        Some((10, 0.8))
    );
    assert_eq!(canvas_driven_target_collider_id(&store, 10), Some(11));
    assert_eq!(canvas_driven_target_collider_id(&store, 15), None);
}

#[test]
fn mesh_renderer_materials_slot_resolution_s734_and_fallback() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1);
    attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
    attach(&mut store, 3, 2, 10, ComponentKind::Material);
    attach(&mut store, 4, 3, 10, ComponentKind::LilToonMaterial);
    attach(&mut store, 5, 4, 10, ComponentKind::MeshRenderer);
    set_component_ref(&mut store, 6, 4, edit_field_id::MESH_RENDERER_MESH, 1);

    // 1) s-734 no-draw contract: both MESH_RENDERER_MATERIALS and MESH_RENDERER_MATERIAL unset -> None.
    assert!(entity_renderer_view(&store, 10).is_none());

    // 2) MESH_RENDERER_MATERIALS all-zero / wrong-role (BoxMesh=1) and legacy 64 unset -> None (s-734).
    let bad_slots = match alchemy_protocol::encode_component_ref_list(&[0, 1, 9999]) {
        Some(b) => b,
        None => panic!("must encode"),
    };
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(7),
            component_id: 4,
            prop_key: edit_field_id::MESH_RENDERER_MATERIALS,
            value: PropValue::Bytes(bad_slots),
        })
        .is_success());
    assert!(entity_renderer_view(&store, 10).is_none());

    // 3) Legacy MESH_RENDERER_MATERIAL (64) backward compatibility when 700 has no valid slots.
    set_component_ref(&mut store, 8, 4, edit_field_id::MESH_RENDERER_MATERIAL, 2);
    let legacy_view = match entity_renderer_view(&store, 10) {
        Some(v) => v,
        None => panic!("legacy material 64 should resolve"),
    };
    assert_eq!(legacy_view.material_id, 2);
    assert_eq!(legacy_view.material_ref_for_slot(0), Some(2));
    assert_eq!(legacy_view.material_ref_for_slot(5), Some(2));

    // 4) Valid multi-slot MESH_RENDERER_MATERIALS: [0, wrong-role(1), Material(2), LilToonMaterial(3)].
    // First valid slot is 2; slot 0/1/out-of-range fall back to primary (2), slot 3 resolves to 3.
    let mixed_slots = match alchemy_protocol::encode_component_ref_list(&[0, 1, 2, 3]) {
        Some(b) => b,
        None => panic!("must encode"),
    };
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(9),
            component_id: 4,
            prop_key: edit_field_id::MESH_RENDERER_MATERIALS,
            value: PropValue::Bytes(mixed_slots),
        })
        .is_success());
    let view = match entity_renderer_view(&store, 10) {
        Some(v) => v,
        None => panic!("mixed multi-slot view should resolve"),
    };
    assert_eq!(view.material_id, 2);
    assert_eq!(view.material_slot_count, 4);
    assert_eq!(view.material_slots[0], None);
    assert_eq!(view.material_slots[1], None);
    assert_eq!(view.material_slots[2], Some(2));
    assert_eq!(view.material_slots[3], Some(3));
    assert_eq!(view.material_ref_for_slot(0), Some(2));
    assert_eq!(view.material_ref_for_slot(1), Some(2));
    assert_eq!(view.material_ref_for_slot(2), Some(2));
    assert_eq!(view.material_ref_for_slot(3), Some(3));
    assert_eq!(view.material_ref_for_slot(15), Some(2));
    assert_eq!(view.material_ref_for_slot(99), Some(2));
}
