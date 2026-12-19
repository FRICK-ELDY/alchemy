use super::*;
use alchemy_client_core::pending_edits::PendingEditOp;
use alchemy_shared_sim::{lookup_field_spec, ComponentKind, CrdtOp, OpTimestamp};

fn ts(clock: u64) -> OpTimestamp {
    OpTimestamp::new(1, clock)
}

#[test]
fn switching_to_unedited_entity_never_leaks_previous_values() {
    let mut store = SceneStore::new();
    store.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 1,
        parent: None,
    });
    store.apply(CrdtOp::SpawnNode {
        ts: ts(2),
        node: 2,
        parent: None,
    });
    let c1 = 101;
    let c2 = 102;
    store.apply(CrdtOp::AttachComponent {
        ts: ts(3),
        owner: 1,
        component_id: c1,
        kind: ComponentKind::Material,
    });
    store.apply(CrdtOp::AttachComponent {
        ts: ts(4),
        owner: 2,
        component_id: c2,
        kind: ComponentKind::Material,
    });

    let metallic = lookup_field_spec(alchemy_protocol::edit_field_id::MATERIAL_METALLIC)
        .expect("MATERIAL_METALLIC");

    store.apply(CrdtOp::SetComponentProperty {
        ts: ts(5),
        component_id: c1,
        prop_key: metallic.field_id,
        value: PropValue::F32(0.85),
    });

    let pending = PendingEditOverlay::default();
    assert_eq!(
        resolve_component_field(&store, &pending, None, 1, c1, metallic),
        PropValue::F32(0.85)
    );
    // Entity 2 was never edited -> must resolve to FieldSpec::default_value (0.0), not 0.85.
    assert_eq!(
        resolve_component_field(&store, &pending, None, 2, c2, metallic),
        (metallic.default_value)()
    );
}

#[test]
fn reject_removes_pending_and_rolls_back_ui_immediately() {
    let mut store = SceneStore::new();
    store.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 10,
        parent: None,
    });
    let cid = 201;
    store.apply(CrdtOp::AttachComponent {
        ts: ts(2),
        owner: 10,
        component_id: cid,
        kind: ComponentKind::Light,
    });
    let range =
        lookup_field_spec(alchemy_protocol::edit_field_id::LIGHT_RANGE).expect("LIGHT_RANGE");

    store.apply(CrdtOp::SetComponentProperty {
        ts: ts(3),
        component_id: cid,
        prop_key: range.field_id,
        value: PropValue::F32(12.0),
    });

    let mut pending = PendingEditOverlay::default();
    pending.push(
        99,
        PendingEditOp::SetComponentField {
            entity_id: 10,
            component_id: cid,
            field_id: range.field_id,
            value: PropValue::F32(45.0),
        },
    );
    assert_eq!(
        resolve_component_field(&store, &pending, None, 10, cid, range),
        PropValue::F32(45.0)
    );

    // Host rejects op_id = 99 -> remove rolls back to confirmed 12.0 immediately.
    assert!(pending.remove(99));
    assert_eq!(
        resolve_component_field(&store, &pending, None, 10, cid, range),
        PropValue::F32(12.0)
    );
}

#[test]
fn two_components_of_same_kind_resolve_independently() {
    let mut store = SceneStore::new();
    store.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 7,
        parent: None,
    });
    let l0 = 301;
    let l1 = 302;
    store.apply(CrdtOp::AttachComponent {
        ts: ts(2),
        owner: 7,
        component_id: l0,
        kind: ComponentKind::Light,
    });
    store.apply(CrdtOp::AttachComponent {
        ts: ts(3),
        owner: 7,
        component_id: l1,
        kind: ComponentKind::Light,
    });

    let range =
        lookup_field_spec(alchemy_protocol::edit_field_id::LIGHT_RANGE).expect("LIGHT_RANGE");

    store.apply(CrdtOp::SetComponentProperty {
        ts: ts(4),
        component_id: l0,
        prop_key: range.field_id,
        value: PropValue::F32(5.0),
    });
    store.apply(CrdtOp::SetComponentProperty {
        ts: ts(5),
        component_id: l1,
        prop_key: range.field_id,
        value: PropValue::F32(25.0),
    });

    let pending = PendingEditOverlay::default();
    let draft = InspectorDraft::Scalar {
        entity_id: 7,
        component_id: Some(l0),
        field_id: range.field_id,
        sub_slot: 0,
        binding: 0,
        start_u: 0.0,
        base_value: 5.0,
        current_value: 8.5,
    };

    // Draft only affects l0; l1 remains 25.0 and Published store remains 5.0.
    assert_eq!(
        resolve_component_field(&store, &pending, Some(&draft), 7, l0, range),
        PropValue::F32(8.5)
    );
    assert_eq!(
        resolve_component_field(&store, &pending, Some(&draft), 7, l1, range),
        PropValue::F32(25.0)
    );
    assert_eq!(
        resolve_component_field(&store, &pending, None, 7, l0, range),
        PropValue::F32(5.0)
    );
}

#[test]
fn frame_view_pair_freezes_single_scene_generation() {
    let snap = alchemy_shared_sim::SceneStoreSnapshot::new(SceneStore::new());
    let mut s1 = SceneStore::new();
    s1.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 1,
        parent: None,
    });
    snap.publish(s1);

    let frame = FrameViewPair::new(None, snap.load());
    assert_eq!(frame.scene.entity_ids(), &[1]);

    // Publish a newer generation while the frame is still being rendered.
    let mut s2 = SceneStore::new();
    s2.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 1,
        parent: None,
    });
    s2.apply(CrdtOp::SpawnNode {
        ts: ts(2),
        node: 2,
        parent: None,
    });
    snap.publish(s2);

    // Frozen FrameViewPair still sees generation 1 consistently across Hierarchy & Inspector.
    assert_eq!(frame.scene.entity_ids(), &[1]);
}

#[test]
fn flatten_hierarchy_is_deterministic_and_cycle_safe() {
    let mut store = SceneStore::new();
    store.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 2,
        parent: None,
    });
    store.apply(CrdtOp::SpawnNode {
        ts: ts(2),
        node: 1,
        parent: None,
    });
    store.apply(CrdtOp::SpawnNode {
        ts: ts(3),
        node: 3,
        parent: Some(1),
    });

    let rows = flatten_scene_hierarchy(&store);
    assert_eq!(
        rows,
        vec![
            HierarchyTreeRow {
                entity_id: 1,
                depth: 0,
                has_children: true,
            },
            HierarchyTreeRow {
                entity_id: 3,
                depth: 1,
                has_children: false,
            },
            HierarchyTreeRow {
                entity_id: 2,
                depth: 0,
                has_children: false,
            },
        ]
    );
}

#[test]
fn s16_flatten_scene_hierarchy_5000_nodes_matches_dfs_and_within_budget() {
    let mut store = SceneStore::new();
    let mut next_id = 1u32;
    for _ in 0..500 {
        let root = next_id;
        next_id += 1;
        assert!(store.seed_node(root, None));
        for _ in 0..9 {
            let child = next_id;
            next_id += 1;
            assert!(store.seed_node(child, Some(root)));
        }
    }
    assert_eq!(store.len(), 5_000);

    let t0 = std::time::Instant::now();
    let rows = flatten_scene_hierarchy(&store);
    let elapsed = t0.elapsed();

    assert_eq!(rows.len(), 5_000);
    assert_eq!(rows[0].entity_id, 1);
    assert_eq!(rows[0].depth, 0);
    assert!(rows[0].has_children);
    assert_eq!(rows[1].entity_id, 2);
    assert_eq!(rows[1].depth, 1);
    assert!(!rows[1].has_children);
    assert!(
        elapsed < std::time::Duration::from_millis(200),
        "flatten_scene_hierarchy(5,000 nodes) took {elapsed:?}"
    );
}

#[test]
fn utf8_text_draft_overrides_pending_and_scene_without_affecting_node_name() {
    use alchemy_protocol::edit_field_id;

    let mut store = SceneStore::new();
    store.apply(CrdtOp::SpawnNode {
        ts: ts(1),
        node: 7,
        parent: None,
    });
    store.apply(CrdtOp::SetProperty {
        ts: ts(2),
        node: 7,
        prop_key: NODE_PROP_NAME,
        value: PropValue::Bytes(b"PanelNode".to_vec()),
    });
    store.apply(CrdtOp::AttachComponent {
        ts: ts(3),
        owner: 7,
        component_id: 55,
        kind: ComponentKind::UiText,
    });
    store.apply(CrdtOp::SetComponentProperty {
        ts: ts(4),
        component_id: 55,
        prop_key: edit_field_id::UI_TEXT_CONTENT,
        value: PropValue::Bytes(b"Published".to_vec()),
    });

    let mut pending = PendingEditOverlay::default();
    pending.push(
        1,
        PendingEditOp::SetComponentField {
            entity_id: 7,
            component_id: 55,
            field_id: edit_field_id::UI_TEXT_CONTENT,
            value: PropValue::Bytes(b"PendingText".to_vec()),
        },
    );

    let content_spec =
        lookup_field_spec(edit_field_id::UI_TEXT_CONTENT).expect("UiText.UI_TEXT_CONTENT");

    // Without draft -> Pending wins over Published.
    assert_eq!(
        resolve_component_field(&store, &pending, None, 7, 55, content_spec),
        PropValue::Bytes(b"PendingText".to_vec())
    );

    // With component Text draft -> Draft wins over Pending, while Node Name is unaffected.
    let draft = InspectorDraft::Text {
        entity_id: 7,
        component_id: Some(55),
        field_id: edit_field_id::UI_TEXT_CONTENT,
        text: "こんにちは".to_string(),
    };
    assert_eq!(
        resolve_component_field(&store, &pending, Some(&draft), 7, 55, content_spec),
        PropValue::Bytes("こんにちは".as_bytes().to_vec())
    );
    assert_eq!(
        resolve_node_name(&store, &pending, Some(&draft), 7),
        Some("PanelNode")
    );
}
