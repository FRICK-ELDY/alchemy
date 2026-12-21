use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

use super::mesh_gpu::project_render_defs_from_scene_store;
use super::pose_uniforms::{BoxDefs, ProceduralDrawShape};
use crate::mesh::unit_cone_cpu_mesh;

#[test]
fn unit_cone_mesh_has_normalized_normals_apex_plus_y_and_base_minus_y() {
    for &sides in &alchemy_shared_sim::CONE_MESH_SIDES_COUNTS {
        let cone = unit_cone_cpu_mesh(sides);
        assert!(!cone.positions.is_empty());
        assert_eq!(cone.indices.len(), (sides * 6) as usize);
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (p, n) in cone.positions.iter().zip(cone.normals.iter()) {
            assert!(p.iter().all(|c| c.is_finite()));
            assert!(n.iter().all(|c| c.is_finite()));
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!(
                (len - 1.0).abs() < 1e-4,
                "normal must be unit length: {len}"
            );
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        assert!((max_y - 0.5).abs() < 1e-5, "apex must be at +0.5");
        assert!((min_y - (-0.5)).abs() < 1e-5, "base must be at -0.5");
    }
}

#[test]
fn project_render_defs_resolves_cross_entity_cone_mesh_and_swaps_with_box_and_sphere() {
    let mut store = SceneStore::default();
    assert!(store.seed_node(100, None));
    assert!(store.seed_node(101, Some(100)));

    for (lamport, owner, cid, kind) in [
        (1u64, 100u32, 501u64, ComponentKind::MeshRenderer),
        (2, 100, 502, ComponentKind::Material),
        (3, 101, 503, ComponentKind::ConeMesh),
        (4, 101, 504, ComponentKind::BoxMesh),
        (5, 101, 505, ComponentKind::SphereMesh),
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
    // Set yellow color on Material node and explicit cross-entity ComponentRefs on MeshRenderer.
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(6, 0),
            node: 100,
            prop_key: edit_field_id::COLOR_RGBA,
            value: PropValue::F32x4([1.0, 0.9, 0.1, 1.0]),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(7, 0),
            component_id: 503,
            prop_key: edit_field_id::CONE_MESH_RADIUS,
            value: PropValue::F32(0.2),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(8, 0),
            component_id: 503,
            prop_key: edit_field_id::CONE_MESH_HEIGHT,
            value: PropValue::F32(0.6),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(9, 0),
            component_id: 503,
            prop_key: edit_field_id::CONE_MESH_SIDES,
            value: PropValue::U32(2),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(10, 0),
            component_id: 501,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(503),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(11, 0),
            component_id: 501,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(502),
        })
        .is_success());

    let mut box_defs = BoxDefs::default();
    let mut scene_meshes = Vec::new();
    project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
    assert_eq!(
        box_defs.draw_shape(100),
        Some(ProceduralDrawShape::Cone {
            radius: 0.2,
            height: 0.6,
            sides: 36,
        })
    );

    // Swap MeshRenderer -> BoxMesh -> SphereMesh.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(12, 0),
            component_id: 501,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(504),
        })
        .is_success());
    project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
    assert!(matches!(
        box_defs.draw_shape(100),
        Some(ProceduralDrawShape::Box { .. })
    ));

    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(13, 0),
            component_id: 501,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(505),
        })
        .is_success());
    project_render_defs_from_scene_store(&store, &mut box_defs, &mut scene_meshes);
    assert!(matches!(
        box_defs.draw_shape(100),
        Some(ProceduralDrawShape::Sphere { .. })
    ));
}
