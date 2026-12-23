use super::*;

#[test]
fn s1040_cross_entity_shared_material_syncs_committed_pending_draft_and_volatile_emissive() {
    use crate::spatial_lens::frame_view::InspectorDraft;
    use alchemy_client_core::pending_edits::{PendingEditOp, PendingEditOverlay};
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
    use std::collections::HashMap;

    let mut store = SceneStore::new();
    assert!(store.seed_node(100, None)); // shared material owner
    assert!(store.seed_node(10, None)); // renderer A
    assert!(store.seed_node(20, None)); // renderer B

    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 500,
        owner: 100,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(2, 1),
        component_id: 500,
        prop_key: edit_field_id::MATERIAL_METALLIC,
        value: PropValue::F32(0.25),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(3, 1),
        component_id: 500,
        prop_key: edit_field_id::MATERIAL_ROUGHNESS,
        value: PropValue::F32(0.4),
    });

    for (idx, (eid, rid)) in [(10u32, 600u64), (20u32, 601u64)].into_iter().enumerate() {
        let base_ts = 10 + (idx as u64) * 2;
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(base_ts, 1),
            component_id: rid,
            owner: eid,
            kind: ComponentKind::MeshRenderer,
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(base_ts + 1, 1),
            component_id: rid,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(500),
        });
    }

    let mut table = MaterialTableCpu::default();

    // 1. Committed values reflect on both referencing entities.
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.rebuild_count(), 1);
    for eid in [10u32, 20u32] {
        let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(eid) else {
            panic!("entity {eid} must resolve to PBS");
        };
        assert_ne!(slot, 0);
        let pbs = table.pbs_slots()[slot as usize];
        assert!((pbs.pbr_params[0] - 0.25).abs() < 1e-5);
        assert!((pbs.pbr_params[1] - 0.4).abs() < 1e-5);
    }

    // Steady-frame cache hit skips rebuild.
    assert!(!table.sync_from_scene(&store, None, None));
    assert_eq!(table.rebuild_count(), 1);

    // 2. PendingEditOverlay keyed by (mat_owner=100, mat_cid=500) reflects on both entities.
    let mut pending = PendingEditOverlay::default();
    pending.push(
        1,
        PendingEditOp::SetComponentField {
            entity_id: 100,
            component_id: 500,
            field_id: edit_field_id::MATERIAL_METALLIC,
            value: PropValue::F32(0.75),
        },
    );
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    for eid in [10u32, 20u32] {
        let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(eid) else {
            panic!("entity {eid} must resolve to PBS");
        };
        assert!((table.pbs_slots()[slot as usize].pbr_params[0] - 0.75).abs() < 1e-5);
    }

    // 3. InspectorDraft::Scalar keyed by (mat_owner=100, mat_cid=500) overrides pending on both.
    let draft = InspectorDraft::Scalar {
        entity_id: 100,
        component_id: Some(500),
        field_id: edit_field_id::MATERIAL_METALLIC,
        sub_slot: 0,
        binding: 0,
        start_u: 0.0,
        base_value: 0.75,
        current_value: 0.92,
    };
    assert!(table.sync_from_scene(&store, Some(&pending), Some(&draft)));
    for eid in [10u32, 20u32] {
        let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(eid) else {
            panic!("entity {eid} must resolve to PBS");
        };
        assert!((table.pbs_slots()[slot as usize].pbr_params[0] - 0.92).abs() < 1e-5);
    }

    // 4. Ring 2 volatile emissive override keyed by mat_cid=500 reflects on both.
    let mut overrides = HashMap::new();
    overrides.insert(500u64, [1.5, 0.75, 0.25]);
    assert!(table.sync_from_scene_with_overrides(
        &store,
        Some(&pending),
        Some(&draft),
        Some((1, &overrides)),
    ));
    for eid in [10u32, 20u32] {
        let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(eid) else {
            panic!("entity {eid} must resolve to PBS");
        };
        let em = table.pbs_slots()[slot as usize].emissive_factor;
        assert!((em[0] - 1.5).abs() < 1e-5);
        assert!((em[1] - 0.75).abs() < 1e-5);
        assert!((em[2] - 0.25).abs() < 1e-5);
    }
}

#[test]
fn s1040_cross_entity_material_fail_closed_on_disabled_detached_wrong_role_and_multi_renderer() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

    let mut store = SceneStore::new();
    assert!(store.seed_node(100, None)); // shared material owner
    assert!(store.seed_node(10, None)); // entity referencing shared material
    assert!(store.seed_node(20, None)); // entity referencing wrong role (BoxMesh) + direct Material
    assert!(store.seed_node(30, None)); // entity with two MeshRenderers (min ComponentId wins)

    // Shared material 500 on entity 100 (metallic = 0.6).
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 500,
        owner: 100,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(2, 1),
        component_id: 500,
        prop_key: edit_field_id::MATERIAL_METALLIC,
        value: PropValue::F32(0.6),
    });

    // Second shared material 501 on entity 100 (Toon shader).
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: 501,
        owner: 100,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(4, 1),
        component_id: 501,
        prop_key: edit_field_id::MATERIAL_SHADER,
        value: PropValue::U32(1),
    });

    // BoxMesh 550 on entity 100 (wrong role for MESH_RENDERER_MATERIAL).
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(5, 1),
        component_id: 550,
        owner: 100,
        kind: ComponentKind::BoxMesh,
    });

    // Entity 10 -> MeshRenderer 600 -> Material 500.
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(6, 1),
        component_id: 600,
        owner: 10,
        kind: ComponentKind::MeshRenderer,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(7, 1),
        component_id: 600,
        prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
        value: PropValue::ComponentRef(500),
    });

    // Entity 20 -> MeshRenderer 610 -> BoxMesh 550 (wrong role), plus direct Material 611.
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(8, 1),
        component_id: 610,
        owner: 20,
        kind: ComponentKind::MeshRenderer,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(9, 1),
        component_id: 610,
        prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
        value: PropValue::ComponentRef(550),
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(10, 1),
        component_id: 611,
        owner: 20,
        kind: ComponentKind::Material,
    });

    // Entity 30 -> two MeshRenderers: 620 (Material 500, PBS) and 621 (Material 501, Toon).
    // Minimum ComponentId (620) must win.
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(11, 1),
        component_id: 620,
        owner: 30,
        kind: ComponentKind::MeshRenderer,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(12, 1),
        component_id: 620,
        prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
        value: PropValue::ComponentRef(500),
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(13, 1),
        component_id: 621,
        owner: 30,
        kind: ComponentKind::MeshRenderer,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(14, 1),
        component_id: 621,
        prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
        value: PropValue::ComponentRef(501),
    });

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    // Wrong role fails closed (no fallback to direct Material 611).
    assert_eq!(table.resolve_entity(20), EntityMaterialSlot::Pbs(0));

    // Entity 30 picks min ComponentId renderer (620 -> Material 500, PBS with metallic=0.6).
    let EntityMaterialSlot::Pbs(slot30) = table.resolve_entity(30) else {
        panic!("entity 30 must resolve to PBS from min ComponentId MeshRenderer");
    };
    assert_ne!(slot30, 0);
    assert!((table.pbs_slots()[slot30 as usize].pbr_params[0] - 0.6).abs() < 1e-5);

    // Disable Material 500 -> entity 10 and 30 fail closed to default Pbs(0).
    store.apply_sparse(CrdtOp::SetComponentEnabled {
        ts: OpTimestamp::new(15, 1),
        component_id: 500,
        enabled: false,
    });
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(10), EntityMaterialSlot::Pbs(0));
    assert_eq!(table.resolve_entity(30), EntityMaterialSlot::Pbs(0));

    // Re-enable then detach Material 500 -> fail closed to default Pbs(0).
    store.apply_sparse(CrdtOp::SetComponentEnabled {
        ts: OpTimestamp::new(16, 1),
        component_id: 500,
        enabled: true,
    });
    assert!(table.sync_from_scene(&store, None, None));
    assert!(matches!(table.resolve_entity(10), EntityMaterialSlot::Pbs(s) if s != 0));

    store.apply_sparse(CrdtOp::DetachComponent {
        ts: OpTimestamp::new(17, 1),
        component_id: 500,
    });
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(10), EntityMaterialSlot::Pbs(0));
}

#[test]
fn s1040_unset_renderer_material_and_trashed_owner_fail_closed() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

    let mut store = SceneStore::new();
    assert!(store.seed_node(100, None)); // shared material owner
    assert!(store.seed_node(10, None)); // renderer with unset (0) material ref + direct Material
    assert!(store.seed_node(20, None)); // renderer referencing material on entity 100

    // Entity 10: enabled MeshRenderer with unset MESH_RENDERER_MATERIAL (0) + direct Material.
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 600,
        owner: 10,
        kind: ComponentKind::MeshRenderer,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        component_id: 601,
        owner: 10,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(3, 1),
        component_id: 601,
        prop_key: edit_field_id::MATERIAL_METALLIC,
        value: PropValue::F32(0.8),
    });

    // Shared material 500 on entity 100 referenced by entity 20.
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(4, 1),
        component_id: 500,
        owner: 100,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(5, 1),
        component_id: 620,
        owner: 20,
        kind: ComponentKind::MeshRenderer,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(6, 1),
        component_id: 620,
        prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
        value: PropValue::ComponentRef(500),
    });

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    // Unset (0) MESH_RENDERER_MATERIAL must fail closed without falling back to direct Material 601.
    assert_eq!(table.resolve_entity(10), EntityMaterialSlot::Pbs(0));
    assert!(matches!(table.resolve_entity(20), EntityMaterialSlot::Pbs(s) if s != 0));

    // Trash the shared material owner (entity 100) -> entity 20 fails closed to Pbs(0).
    store.apply_sparse(CrdtOp::MoveNode {
        ts: OpTimestamp::new(7, 1),
        node: 100,
        new_parent: Some(alchemy_shared_sim::TRASH_ENTITY_ID),
    });
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(20), EntityMaterialSlot::Pbs(0));
}
