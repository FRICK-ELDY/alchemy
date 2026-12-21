use alchemy_protocol::edit_field_id;

use super::*;
use crate::scene_store::{
    collider_asset_view, entity_renderer_view, mesh_asset_view, CrdtOp, OpTimestamp, PropValue,
    SceneStore,
};
use crate::tape::ColliderShape;

#[test]
fn cone_mesh_and_collider_specs_registered_in_categories_and_bands() {
    assert_eq!(ComponentKind::ConeMesh.as_u16(), 33);
    assert_eq!(ComponentKind::ConeCollider.as_u16(), 34);
    assert_eq!(ComponentKind::from_u16(33), Some(ComponentKind::ConeMesh));
    assert_eq!(
        ComponentKind::from_u16(34),
        Some(ComponentKind::ConeCollider)
    );
    assert_eq!(ComponentKind::ConeMesh.role(), ComponentRole::Mesh);
    assert_eq!(ComponentKind::ConeCollider.role(), ComponentRole::Collider);
    assert_eq!(ComponentKind::ConeMesh.arena_summary_bit(), None);
    assert_eq!(
        ComponentKind::ConeCollider.arena_summary_bit(),
        Some(crate::sim_arena::COMP_COLLIDER)
    );

    let mesh_children = category_path_children(&["Assets", "Procedural Meshes"]);
    assert!(mesh_children
        .components
        .iter()
        .any(|s| s.kind == ComponentKind::ConeMesh));

    let col_children = category_path_children(&["Physics", "Colliders"]);
    assert!(col_children
        .components
        .iter()
        .any(|s| s.kind == ComponentKind::ConeCollider));

    for fid in [
        edit_field_id::CONE_MESH_RADIUS,
        edit_field_id::CONE_MESH_HEIGHT,
        edit_field_id::CONE_MESH_SIDES,
    ] {
        assert!(lookup_field_spec(fid).is_some());
        assert!(edit_field_id::is_in_component_band(33, fid));
    }
    for fid in [
        edit_field_id::CONE_COLLIDER_RADIUS,
        edit_field_id::CONE_COLLIDER_HEIGHT,
        edit_field_id::CONE_COLLIDER_OFFSET,
    ] {
        assert!(lookup_field_spec(fid).is_some());
        assert!(edit_field_id::is_in_component_band(34, fid));
    }
}

#[test]
fn cone_asset_views_fail_closed_on_invalid_values() {
    assert_eq!(std::mem::size_of::<ColliderShape>(), 32);
    assert_eq!(std::mem::align_of::<ColliderShape>(), 16);

    assert!(MeshAssetView::Cone {
        radius: 0.25,
        height: 0.8,
        sides: 24,
    }
    .is_valid());

    for invalid in [
        MeshAssetView::Cone {
            radius: 0.0,
            height: 1.0,
            sides: 24,
        },
        MeshAssetView::Cone {
            radius: -0.5,
            height: 1.0,
            sides: 24,
        },
        MeshAssetView::Cone {
            radius: f32::NAN,
            height: 1.0,
            sides: 24,
        },
        MeshAssetView::Cone {
            radius: 0.5,
            height: f32::INFINITY,
            sides: 24,
        },
        MeshAssetView::Cone {
            radius: 0.5,
            height: 1.0,
            sides: 18,
        },
    ] {
        assert!(!invalid.is_valid());
        assert_eq!(invalid.uniform_half_extent(), 0.0);
    }

    let valid_col = ColliderAssetView::Cone {
        radius: 0.3,
        height: 0.9,
        offset: [0.0, 0.1, -0.2],
    };
    assert!(valid_col.is_valid());
    let tape = valid_col.to_tape_collider_shape();
    assert_eq!(tape.shape_type, ColliderShape::CONE);
    assert_eq!(tape.extents, [0.3, 0.45, 0.0]);
    assert_eq!(tape.offset, [0.0, 0.1, -0.2]);

    for invalid in [
        ColliderAssetView::Cone {
            radius: 0.0,
            height: 1.0,
            offset: [0.0; 3],
        },
        ColliderAssetView::Cone {
            radius: 0.5,
            height: -1.0,
            offset: [0.0; 3],
        },
        ColliderAssetView::Cone {
            radius: 0.5,
            height: 1.0,
            offset: [f32::NAN, 0.0, 0.0],
        },
    ] {
        assert!(!invalid.is_valid());
        assert_eq!(
            invalid.to_tape_collider_shape().shape_type,
            ColliderShape::NONE
        );
    }
}

#[test]
fn cone_mesh_and_collider_scene_store_defaults_and_cross_entity_ref() {
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(11, Some(10)));
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 0),
            owner: 11,
            component_id: 201,
            kind: ComponentKind::ConeMesh,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(2, 0),
            owner: 11,
            component_id: 202,
            kind: ComponentKind::ConeCollider,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(3, 0),
            owner: 10,
            component_id: 203,
            kind: ComponentKind::Material,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(4, 0),
            owner: 10,
            component_id: 204,
            kind: ComponentKind::MeshRenderer,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(5, 0),
            component_id: 204,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(201),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(6, 0),
            component_id: 204,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(203),
        })
        .is_success());

    assert_eq!(
        mesh_asset_view(&store, 201),
        Some(MeshAssetView::Cone {
            radius: CONE_MESH_DEFAULT_RADIUS,
            height: CONE_MESH_DEFAULT_HEIGHT,
            sides: 24,
        })
    );
    assert_eq!(
        collider_asset_view(&store, 202),
        Some(ColliderAssetView::Cone {
            radius: CONE_COLLIDER_DEFAULT_RADIUS,
            height: CONE_COLLIDER_DEFAULT_HEIGHT,
            offset: CONE_COLLIDER_DEFAULT_OFFSET,
        })
    );
    let resolved = match entity_renderer_view(&store, 10) {
        Some(v) => v,
        None => panic!("expected resolved ConeMesh renderer view"),
    };
    assert_eq!(resolved.mesh_id, 201);
    assert_eq!(resolved.material_id, 203);
}
