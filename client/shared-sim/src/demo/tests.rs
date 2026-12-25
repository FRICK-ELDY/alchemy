use alchemy_protocol::demo_scene_vector::{demo_scene_vector_manifest, DEMO_SCENE_VECTOR_BLAKE3};
use alchemy_protocol::wire_crypto::manifest_seal_blake3_hex;

use super::demo_scene_entries;

#[test]
fn demo_scene_seal_matches_shared_vector() {
    let manifest = demo_scene_vector_manifest(demo_scene_entries());
    let got = manifest_seal_blake3_hex(&manifest);
    assert_eq!(
        got, DEMO_SCENE_VECTOR_BLAKE3,
        "Rust DemoScene mirror drifted from protocol vector / Elixir SSoT (x0079)"
    );
}

#[test]
fn demo_scene_components_project_ten_procedural_boxes_with_3x3_rigid_bodies() {
    use crate::scene_store::{
        entity_component_grabbable, entity_projected_draw_half_extent, entity_rigid_body_view,
        RigidBodyMotionType, SceneStore,
    };

    let entries = demo_scene_entries();
    let mut store = SceneStore::new();
    for e in &entries {
        let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
        assert!(store.seed_node(e.entity_id, parent));
    }
    super::seed_demo_scene_components(&mut store);

    for eid in 10u32..=19 {
        let he = entity_projected_draw_half_extent(&store, eid)
            .expect("procedural box must resolve explicit MeshRenderer draw half_extent");
        assert!((he - 0.25).abs() < 1e-6);
        if eid <= 18 {
            assert!(entity_component_grabbable(&store, eid));
            let rb =
                entity_rigid_body_view(&store, eid).expect("3x3 box must have Dynamic RigidBody");
            assert_eq!(rb.motion_type, RigidBodyMotionType::Dynamic);
            assert!((rb.mass - 1.0).abs() < 1e-6);
        } else {
            assert!(!entity_component_grabbable(&store, eid));
            assert!(entity_rigid_body_view(&store, eid).is_none());
        }
    }

    let light = store
        .component(u64::from(super::DEMO_LIGHT_ENTITY_ID) * 100 + 1)
        .expect("default room must attach a Light component to DEMO_LIGHT_ENTITY_ID");
    assert_eq!(light.owner, super::DEMO_LIGHT_ENTITY_ID);
    assert_eq!(light.kind, crate::scene_store::ComponentKind::Light);
    assert_eq!(
        light.property(alchemy_protocol::edit_field_id::LIGHT_KIND),
        Some(&crate::scene_store::PropValue::U32(1))
    );
    assert_eq!(
        light.property(alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA),
        Some(&crate::scene_store::PropValue::F32x4([
            1.0, 0.98, 0.94, 1.15
        ]))
    );

    let floor_mesh =
        crate::scene_store::entity_projected_draw_mesh(&store, super::DEMO_FLOOR_ENTITY_ID);
    assert_eq!(
        floor_mesh,
        Some(crate::scene_store::MeshAssetView::Quad {
            width: super::DEMO_FLOOR_SPAN_M,
            depth: super::DEMO_FLOOR_SPAN_M,
        })
    );
    assert!(!entity_component_grabbable(
        &store,
        super::DEMO_FLOOR_ENTITY_ID
    ));
    assert!(entity_rigid_body_view(&store, super::DEMO_FLOOR_ENTITY_ID).is_none());

    let mirror_mesh =
        crate::scene_store::entity_projected_draw_mesh(&store, super::DEMO_MIRROR_ENTITY_ID);
    assert_eq!(
        mirror_mesh,
        Some(crate::scene_store::MeshAssetView::Quad {
            width: super::DEMO_MIRROR_WIDTH_M,
            depth: super::DEMO_MIRROR_HEIGHT_M,
        })
    );
    let Some(mirror) =
        crate::scene_store::entity_planar_mirror_view(&store, super::DEMO_MIRROR_ENTITY_ID)
    else {
        panic!("default room must attach PlanarMirror to DEMO_MIRROR_ENTITY_ID");
    };
    assert!((mirror.max_distance - 10.0).abs() < 1e-6);
    assert!((mirror.resolution_scale - 0.5).abs() < 1e-6);
    assert_eq!(
        mirror.layer_mode,
        crate::scene_store::PlanarMirrorLayerMode::AvatarsOnly
    );
    assert!(!entity_component_grabbable(
        &store,
        super::DEMO_MIRROR_ENTITY_ID
    ));
    assert!(entity_rigid_body_view(&store, super::DEMO_MIRROR_ENTITY_ID).is_none());
}
