use super::*;
use crate::scene_store::{ApplyOutcome, CrdtOp, OpTimestamp};

#[test]
fn from_scene_store_exports_parents_and_props() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    assert!(store.seed_node(2, Some(1)));
    let outcome = store.apply(CrdtOp::SetProperty {
        ts: OpTimestamp {
            lamport: 1,
            actor_id: 1,
        },
        node: 2,
        prop_key: 7,
        value: PropValue::U32(42),
    });
    assert_eq!(outcome, ApplyOutcome::Applied);

    let snap = RoomSnapshot::from_scene_store(&store, 3, 11, [9u8; 32]);
    assert_eq!(snap.host_epoch, 3);
    assert_eq!(snap.room_seq, 11);
    assert_eq!(snap.op_chain_hash, [9u8; 32]);
    assert!(snap.exec_poses.is_empty());
    assert_eq!(snap.nodes.len(), 2);

    let n1 = snap.nodes.iter().find(|n| n.entity_id == 1).unwrap();
    assert_eq!(n1.parent, None);
    assert!(n1.props.is_empty());

    let n2 = snap.nodes.iter().find(|n| n.entity_id == 2).unwrap();
    assert_eq!(n2.parent, Some(1));
    assert_eq!(n2.props, vec![(7, PropValue::U32(42))]);
}

#[test]
fn from_scene_store_sorts_nodes_by_entity_id() {
    let mut store = SceneStore::new();
    // Insert out of id order so dense walk ≠ entity_id order.
    assert!(store.seed_node(5, None));
    assert!(store.seed_node(1, None));
    assert!(store.seed_node(3, Some(1)));
    let dense: Vec<_> = store.entity_ids().to_vec();
    assert_ne!(dense, vec![1, 3, 5], "precondition: dense ≠ sorted");

    let snap = RoomSnapshot::from_scene_store(&store, 0, 0, [0u8; 32]);
    let ids: Vec<_> = snap.nodes.iter().map(|n| n.entity_id).collect();
    assert_eq!(ids, vec![1, 3, 5]);
}

#[test]
fn to_scene_store_restores_trashed_node_with_components() {
    let mut host = SceneStore::new();
    assert!(host.seed_node(1, None));
    assert!(host.seed_node(2, Some(1)));
    assert_eq!(
        host.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 1),
            component_id: 901,
            owner: 2,
            kind: ComponentKind::Material,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(11, 1),
            component_id: 901,
            prop_key: alchemy_protocol::edit_field_id::MATERIAL_METALLIC,
            value: PropValue::F32(0.9),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.move_to_trash_sparse(2, OpTimestamp::new(12, 1)),
        Ok(Some(1))
    );

    let snap = RoomSnapshot::from_scene_store(&host, 1, 7, [0x55; 32]);
    let rebuilt = snap.to_scene_store();
    assert!(rebuilt.is_live(1));
    assert!(rebuilt.is_trashed(2));
    let comp = rebuilt.component(901).expect("trashed node component");
    assert_eq!(comp.owner, 2);
    assert_eq!(
        comp.property(alchemy_protocol::edit_field_id::MATERIAL_METALLIC),
        Some(&PropValue::F32(0.9))
    );
    assert_eq!(
        RoomSnapshot::from_scene_store(&rebuilt, 1, 7, [0x55; 32]),
        snap
    );
}

#[test]
fn save_reload_roundtrip_preserves_multi_components_enabled_and_props() {
    let mut host = SceneStore::new();
    assert_eq!(
        host.apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 1),
            node: 10,
            parent: None,
        }),
        ApplyOutcome::Applied
    );
    // Attach two Light components and one Material component; disable one Light; detach another.
    assert_eq!(
        host.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(2, 1),
            component_id: 1001,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(3, 1),
            component_id: 1002,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(4, 1),
            component_id: 1003,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(5, 1),
            component_id: 1001,
            prop_key: alchemy_protocol::edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(18.0),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.apply_sparse(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(6, 1),
            component_id: 1002,
            enabled: false,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        host.apply_sparse(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(7, 1),
            component_id: 1003,
        }),
        ApplyOutcome::Applied
    );

    let saved = RoomSnapshot::from_scene_store(&host, 2, 42, [0xAB; 32]);
    let reloaded = saved.to_scene_store();

    let c1 = reloaded.component(1001).expect("light 1001");
    assert!(c1.attached && c1.enabled);
    assert_eq!(
        c1.property(alchemy_protocol::edit_field_id::LIGHT_RANGE),
        Some(&PropValue::F32(18.0))
    );
    let c2 = reloaded.component(1002).expect("light 1002");
    assert!(c2.attached && !c2.enabled);
    assert!(reloaded.component(1003).is_none());
    assert_eq!(
        RoomSnapshot::from_scene_store(&reloaded, 2, 42, [0xAB; 32]),
        saved
    );
}

#[test]
fn proto_roundtrip_converges_late_join_client_scene_store() {
    use alchemy_protocol::Message;

    let mut host = SceneStore::new();
    assert!(host.seed_node(10, None));
    assert!(host.seed_node(20, Some(10)));
    assert!(host
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 5001,
            owner: 20,
            kind: ComponentKind::Light,
        })
        .is_success());
    assert!(host
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(2, 1),
            component_id: 5001,
            prop_key: alchemy_protocol::edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(22.5),
        })
        .is_success());
    assert!(host
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(3, 1),
            component_id: 5001,
            prop_key: alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            value: PropValue::F32x4([0.2, 0.4, 0.8, 1.0]),
        })
        .is_success());

    let snap = RoomSnapshot::from_scene_store(&host, 1, 99, [0x77; 32]);
    let bytes = snap.to_proto().encode_to_vec();
    let decoded = alchemy_protocol::SceneSnapshot::decode(bytes.as_slice()).expect("decode");
    let restored = RoomSnapshot::from_proto(&decoded);

    assert_eq!(restored, snap);
    let client_mirror = super::super::SceneStoreSnapshot::default();
    client_mirror.replace_from_room_snapshot(&restored);
    let client_store = client_mirror.load();
    assert_eq!(
        RoomSnapshot::from_scene_store(&client_store, 1, 99, [0x77; 32]),
        snap
    );
}

#[test]
fn proto_roundtrip_preserves_entity_and_component_refs() {
    use alchemy_protocol::Message as _;

    let mut host = SceneStore::new();
    assert!(host.seed_node(10, None));
    assert!(host.seed_node(11, Some(10)));
    assert!(host
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 777,
            owner: 11,
            kind: crate::scene_store::ComponentKind::Light,
        })
        .is_success());
    assert!(host
        .apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(2, 1),
            node: 10,
            prop_key: 9001,
            value: PropValue::EntityRef(11),
        })
        .is_success());
    assert!(host
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(3, 1),
            component_id: 777,
            prop_key: 9002,
            value: PropValue::ComponentRef(777),
        })
        .is_success());

    let snap = RoomSnapshot::from_scene_store(&host, 2, 12, [0x33; 32]);
    let bytes = snap.to_proto().encode_to_vec();
    let decoded = alchemy_protocol::SceneSnapshot::decode(bytes.as_slice()).expect("decode");
    let restored = RoomSnapshot::from_proto(&decoded);
    assert_eq!(restored, snap);

    let store = restored.to_scene_store();
    assert_eq!(store.property(10, 9001), Some(&PropValue::EntityRef(11)));
    assert_eq!(
        store.component_property(777, 9002),
        Some(&PropValue::ComponentRef(777))
    );
}

#[test]
fn prefab_save_deploy_snapshot_reload_preserves_stable_uuid_and_wire_to_local_s19() {
    use crate::ids::{
        entity_id_from_stable_embed, local_from_entity_id, stable_from_entity_id,
        stable_uuid_from_bytes, wire_from_entity_id, WireToLocal,
    };
    use crate::scene_store::{
        apply_duplicate_plan_sparse, export_subtree_prefab_document, remap_subtree_prefab,
        ExternalRefPolicy, PrefabNodeTrs,
    };
    use alchemy_protocol::Message;

    // 1. Source world: create a parent + child subtree and export PrefabDocument.
    let mut world_a = SceneStore::new();
    assert!(world_a
        .apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 1),
            node: 10,
            parent: None,
        })
        .is_success());
    assert!(world_a
        .apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 1),
            node: 11,
            parent: Some(10),
        })
        .is_success());

    let doc = export_subtree_prefab_document(&world_a, 10, |_| Some(PrefabNodeTrs::default()))
        .expect("export prefab doc");
    assert_eq!(doc.stable_uuids.len(), 2);
    for &(eid, bytes) in &doc.stable_uuids {
        assert_eq!(
            entity_id_from_stable_embed(stable_uuid_from_bytes(bytes)),
            Some(eid)
        );
    }

    // 2. Deploy Prefab into another world (world_b) with fresh entity IDs.
    let mut world_b = SceneStore::new();
    let mut next_entity = 100u32;
    let mut next_comp = 1000u64;
    let plan = remap_subtree_prefab(
        &doc.prefab,
        None,
        || {
            let id = next_entity;
            next_entity += 1;
            Some(id)
        },
        || {
            let id = next_comp;
            next_comp += 1;
            Some(id)
        },
        ExternalRefPolicy::Keep,
        OpTimestamp::new(2, 2),
    )
    .expect("remap plan");
    assert!(apply_duplicate_plan_sparse(&mut world_b, &plan));

    // 3. Save (RoomSnapshot) -> Proto roundtrip -> Reload.
    let snap = RoomSnapshot::from_scene_store(&world_b, 5, 1, [0x55; 32]);
    let bytes = snap.to_proto().encode_to_vec();
    let decoded = alchemy_protocol::SceneSnapshot::decode(bytes.as_slice()).expect("decode");
    let reloaded = RoomSnapshot::from_proto(&decoded);
    assert_eq!(reloaded, snap);

    // 4. Verify StableUuid derivation and WireToLocal mapping remain consistent.
    let mut wire_to_local = WireToLocal::new();
    for node in &reloaded.nodes {
        let stable = stable_uuid_from_bytes(node.stable_uuid);
        assert_eq!(stable, stable_from_entity_id(node.entity_id));
        let wire = wire_from_entity_id(node.entity_id);
        let local = local_from_entity_id(node.entity_id);
        wire_to_local
            .bind_with_stable(wire, local, stable)
            .expect("bind wire/local/stable");
        assert_eq!(wire_to_local.wire_to_local(wire), Some(local));
        assert_eq!(wire_to_local.stable_of_wire(wire), Some(stable));
        assert_eq!(wire_to_local.wire_of_stable(stable), Some(wire));
    }
}
