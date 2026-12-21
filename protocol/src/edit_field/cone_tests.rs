use super::*;

#[test]
fn cone_mesh_and_collider_field_ids_band_and_fail_closed() {
    let cone_mesh_fields = [
        (0u32, edit_field_id::CONE_MESH_RADIUS),
        (1, edit_field_id::CONE_MESH_HEIGHT),
        (2, edit_field_id::CONE_MESH_SIDES),
    ];
    let mut seen = std::collections::HashSet::new();
    for (local_idx, id) in cone_mesh_fields {
        assert!(seen.insert(id), "duplicate ConeMesh field_id {id}");
        assert_eq!(edit_field_id::component_field_id(33, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(33, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_procedural_cone_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_procedural_sphere_field_id(id));
    }

    let cone_collider_fields = [
        (0u32, edit_field_id::CONE_COLLIDER_RADIUS),
        (1, edit_field_id::CONE_COLLIDER_HEIGHT),
        (2, edit_field_id::CONE_COLLIDER_OFFSET),
    ];
    for (local_idx, id) in cone_collider_fields {
        assert!(seen.insert(id), "duplicate ConeCollider field_id {id}");
        assert_eq!(edit_field_id::component_field_id(34, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(34, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_procedural_cone_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_procedural_sphere_field_id(id));
    }

    for unknown in [3303u32, 3399, 3403, 3499, 3500] {
        assert!(!is_procedural_cone_field_id(unknown));
        assert!(!known_field_id(unknown));
    }
}
