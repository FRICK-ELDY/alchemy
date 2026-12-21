use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ColliderAssetView, ColliderShape, ComponentKind, CrdtOp, MeshAssetView, OpTimestamp, PropValue,
    RoomSnapshot, SceneStore,
};

use super::test_world;

#[test]
fn s926_cone_collider_promotes_supports_edits_grab_detach_and_late_join() {
    let mut world = test_world();
    let root = 9260u32;
    let col_node = 9261u32;
    for (eid, parent) in [(root, 0u32), (col_node, root)] {
        if let Err(e) = world.spawn_created_node(
            eid,
            parent,
            [0.0, 1.5, 4.5, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        ) {
            panic!("spawn empty node {eid} failed: {e:?}");
        }
    }

    let mut store = SceneStore::default();
    assert!(store.seed_node(root, None));
    assert!(store.seed_node(col_node, Some(root)));
    for (lamport, cid, owner, kind) in [
        (1u64, 9201u64, root, ComponentKind::ObjectRoot),
        (2, 9202, root, ComponentKind::Grabbable),
        (3, 9203, col_node, ComponentKind::ConeCollider),
        (4, 9204, col_node, ComponentKind::ConeMesh),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(lamport, 0),
                owner,
                component_id: cid,
                kind,
            })
            .is_success());
    }

    // Initial promote: ObjectRoot becomes grabbable with Ring 2 ColliderShape::CONE.
    world.sync_procedural_box_projection(&store);
    assert!(!world.empty_node_entity_ids().contains(&root));
    let root_row = match world.entity_row(root) {
        Some(h) => h.row_id as usize,
        None => panic!("expected root row"),
    };
    assert_eq!(
        world.world.curr.colliders[root_row].shape_type,
        ColliderShape::CONE
    );
    assert_eq!(
        world.world.curr.colliders[root_row].extents,
        [0.5, 0.5, 0.0]
    );
    assert_eq!(world.world.curr.colliders[root_row].offset, [0.0, 0.0, 0.0]);

    // Edit ConeCollider Radius / Height / Offset -> updates Ring 2 CONE shape.
    let _ = store.drain_patches();
    for (lamport, field_id, value) in [
        (
            5u64,
            edit_field_id::CONE_COLLIDER_RADIUS,
            PropValue::F32(0.8),
        ),
        (6, edit_field_id::CONE_COLLIDER_HEIGHT, PropValue::F32(1.6)),
        (
            7,
            edit_field_id::CONE_COLLIDER_OFFSET,
            PropValue::F32x3([0.0, 0.2, 0.0]),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(lamport, 0),
                component_id: 9203,
                prop_key: field_id,
                value,
            })
            .is_success());
    }
    world.sync_procedural_box_projection(&store);
    assert_eq!(
        world.world.curr.colliders[root_row].shape_type,
        ColliderShape::CONE
    );
    assert_eq!(
        world.world.curr.colliders[root_row].extents,
        [0.8, 0.8, 0.0]
    );
    assert_eq!(world.world.curr.colliders[root_row].offset, [0.0, 0.2, 0.0]);

    // Late Join (RoomSnapshot) roundtrip preserves ConeMesh + ConeCollider + fields.
    let snap = RoomSnapshot::from_scene_store(&store, 1, 1, [0u8; 32]);
    let wire = snap.to_proto();
    let decoded = RoomSnapshot::from_proto(&wire);
    let late_store = decoded.to_scene_store();
    assert_eq!(
        alchemy_shared_sim::entity_object_root_collider_view(&late_store, root),
        Some(ColliderAssetView::Cone {
            radius: 0.8,
            height: 1.6,
            offset: [0.0, 0.2, 0.0],
        })
    );
    assert_eq!(
        alchemy_shared_sim::mesh_asset_view(&late_store, 9204),
        Some(MeshAssetView::Cone {
            radius: 0.5,
            height: 1.0,
            sides: 24,
        })
    );

    // Detach ConeCollider -> demotes ObjectRoot back to Empty and clears Ring 2 collider.
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(8, 0),
            component_id: 9203,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world.empty_node_entity_ids().contains(&root));
    assert_eq!(
        world.world.curr.colliders[root_row].shape_type,
        ColliderShape::NONE
    );
}
