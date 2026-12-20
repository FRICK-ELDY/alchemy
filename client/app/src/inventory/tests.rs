use super::*;

#[test]
fn put_back_children_for_known_entity() {
    let meshes = vec![(10u32, "a".repeat(64)), (20u32, "b".repeat(64))];
    let children = put_back_children_for_entities(&meshes, &[20], |_| {
        Some(([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]))
    })
    .expect("ok");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].0, "mesh_20");
    assert_eq!(children[0].1.len(), 64);
    assert!(children[0].2.is_some());
    let name = put_back_auto_name(&children);
    assert!(name.starts_with("putback-n1-e20-"));
}

#[test]
fn put_back_children_rejects_unknown() {
    let meshes = vec![(10u32, "a".repeat(64))];
    let err = put_back_children_for_entities(&meshes, &[99], |_| None).unwrap_err();
    assert_eq!(err, "entity has no mesh blake3");
}

#[test]
fn s13_dod_empty_primitive_light_reparent_prefab_v2_roundtrip_and_take_out_in_other_room() {
    use alchemy_protocol::{edit_field_id, primitive_kind};
    use alchemy_shared_sim::{
        apply_duplicate_plan_sparse, export_subtree_prefab_document, remap_subtree_prefab,
        ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp, PrefabNodeTrs, PropValue,
        SceneStore,
    };

    // Room A: Create Empty(10) -> Box child(11) -> attach Light(100) -> Reparent Sphere(12) under 10.
    let mut room_a = SceneStore::new();
    let mut clock = 1u64;
    let mut next_ts = || {
        let ts = OpTimestamp::new(clock, 1);
        clock += 1;
        ts
    };
    assert!(room_a
        .apply_sparse(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SetProperty {
            node: 10,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"RigRoot".to_vec()),
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SpawnNode {
            node: 11,
            parent: Some(10),
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SetProperty {
            node: 11,
            prop_key: edit_field_id::PRIMITIVE_KIND,
            value: PropValue::U32(primitive_kind::BOX),
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 11,
            component_id: 100,
            kind: ComponentKind::Light,
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(16.0),
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SpawnNode {
            node: 12,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SetProperty {
            node: 12,
            prop_key: edit_field_id::PRIMITIVE_KIND,
            value: PropValue::U32(primitive_kind::SPHERE),
            ts: next_ts(),
        })
        .is_success());
    // Reparent 12 under 10 and add an external ref to room_a-only entity 999.
    assert!(room_a
        .apply_sparse(CrdtOp::MoveNode {
            node: 12,
            new_parent: Some(10),
            ts: next_ts(),
        })
        .is_success());
    assert!(room_a
        .apply_sparse(CrdtOp::SetProperty {
            node: 12,
            prop_key: 9001,
            value: PropValue::EntityRef(999),
            ts: next_ts(),
        })
        .is_success());

    // Export subtree Prefab + serialize to canonical schema_version: 2 JSON for Drive save.
    let doc = export_subtree_prefab_document(&room_a, 10, |eid| {
        Some(PrefabNodeTrs {
            translation: [eid as f64, 1.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        })
    })
    .expect("export subtree doc");
    let v2_payload = subtree_prefab_to_v2_payload_json(&doc).expect("v2 payload");
    assert_eq!(v2_payload["schema_version"], 2);
    assert_eq!(v2_payload["children"].as_array().unwrap().len(), 0);

    // Verify mesh-bearing v2 payload emits `children[].local_id` as a string (assets-server contract).
    let mut mesh_store = SceneStore::new();
    let _ = mesh_store.apply(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(1, 1),
        node: 42,
        parent: None,
    });
    let _ = mesh_store.apply(CrdtOp::SetProperty {
        ts: OpTimestamp::new(1, 1),
        node: 42,
        prop_key: alchemy_protocol::edit_field_id::BLAKE3,
        value: PropValue::Bytes("a".repeat(64).into_bytes()),
    });
    let mesh_doc =
        export_subtree_prefab_document(&mesh_store, 42, |_| Some(PrefabNodeTrs::default()))
            .expect("export mesh doc");
    let mesh_v2 = subtree_prefab_to_v2_payload_json(&mesh_doc).expect("mesh v2 payload");
    assert_eq!(mesh_v2["children"][0]["local_id"].as_str(), Some("42"));

    // Take Out in Room B: deserialize subtree -> remap with ExternalRefPolicy::Clear -> apply.
    let restored = subtree_prefab_from_v2_json(&v2_payload["subtree"]).expect("decode v2");
    assert_eq!(restored.prefab.nodes.len(), 3);
    assert_eq!(restored.prefab.components.len(), 1);

    let mut room_b = SceneStore::new();
    let mut next_eid = 500u32;
    let mut next_cid = 5000u64;
    let plan = remap_subtree_prefab(
        &restored.prefab,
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
        ExternalRefPolicy::Clear,
        OpTimestamp::new(1, 2),
    )
    .expect("remap for Room B");
    assert!(apply_duplicate_plan_sparse(&mut room_b, &plan));

    let new_root = plan.remap.root_entity_id;
    let new_box = plan
        .remap
        .entity_map
        .iter()
        .find(|&&(o, _)| o == 11)
        .unwrap()
        .1;
    let new_sphere = plan
        .remap
        .entity_map
        .iter()
        .find(|&&(o, _)| o == 12)
        .unwrap()
        .1;
    let new_light = plan.remap.component_map[0].1;

    assert_eq!(
        room_b.property(new_root, edit_field_id::NODE_NAME),
        Some(&PropValue::Bytes(b"RigRoot".to_vec()))
    );
    assert_eq!(room_b.parent(new_box), Some(new_root));
    assert_eq!(room_b.parent(new_sphere), Some(new_root));
    assert_eq!(
        room_b.component_property(new_light, edit_field_id::LIGHT_RANGE),
        Some(&PropValue::F32(16.0))
    );
    // ExternalRefPolicy::Clear zeroed the room_a-only external EntityRef(999).
    assert_eq!(
        room_b.property(new_sphere, 9001),
        Some(&PropValue::EntityRef(0))
    );
}
