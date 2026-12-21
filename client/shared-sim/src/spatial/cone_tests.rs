use super::*;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

#[test]
fn cone_collider_world_aabb_and_raycast_side_base_and_miss() {
    let shape = ColliderShape::cone(0.5, 1.0, [0.0, 0.25, 0.0]);
    let xf = WorldTransformf64::identity_at([0.0, 1.0, 0.0]);

    let aabb = collider_world_aabb(&xf, &shape);
    assert!((aabb.min[0] - (-0.5)).abs() < 1e-5);
    assert!((aabb.max[0] - 0.5).abs() < 1e-5);
    assert!((aabb.min[1] - 0.75).abs() < 1e-5);
    assert!((aabb.max[1] - 1.75).abs() < 1e-5);

    // Ray toward center of cone side wall (y = 1.25, z = -3 -> +Z).
    let t_side = ray_collider([0.0, 1.25, -3.0], [0.0, 0.0, 1.0], &xf, &shape);
    assert!(t_side.is_some_and(|t| (t - 2.75).abs() < 1e-4));

    // Ray shooting upward into the base cap at y = 0.75.
    let t_base = ray_collider([0.1, 0.0, 0.0], [0.0, 1.0, 0.0], &xf, &shape);
    assert!(t_base.is_some_and(|t| (t - 0.75).abs() < 1e-4));

    // Ray near the apex outside the tapered cone radius must miss even though inside bounding AABB.
    let t_miss = ray_collider([0.4, 1.7, -3.0], [0.0, 0.0, 1.0], &xf, &shape);
    assert!(t_miss.is_none());
}

#[test]
fn cone_collider_non_uniform_xz_scale_aabb_contains_ray_hit_and_extrudes_capsule() {
    let shape = ColliderShape::cone(0.5, 1.0, [0.0, 0.0, 0.0]);
    let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
    xf.scale = [2.0, 1.0, 0.5]; // sr = 0.5 * max(2.0, 0.5) = 1.0

    let aabb = collider_world_aabb(&xf, &shape);
    assert!((aabb.min[2] - (-1.0)).abs() < 1e-5);
    assert!((aabb.max[2] - 1.0).abs() < 1e-5);

    // Ray along +X at z = 0.8 (would be outside un-maxed z extent 0.25) hits both AABB and cone.
    let origin = [-3.0, -0.45, 0.8];
    let dir = [1.0, 0.0, 0.0];
    assert!(ray_aabb(origin, dir, &aabb).is_some());
    assert!(ray_collider(origin, dir, &xf, &shape).is_some());

    // Capsule extrude pushes capsule out of ConeCollider enclosing OBB.
    let mut sheet = EpochSheet::with_capacity(2);
    let cone_h = sheet.alloc_row();
    let cap_h = sheet.alloc_row();
    let ci = cone_h.row_id as usize;
    let pi = cap_h.row_id as usize;
    sheet.readiness[ci] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    sheet.readiness[pi] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    sheet.colliders[ci] = shape;
    sheet.colliders[pi] = ColliderShape {
        shape_type: ColliderShape::CAPSULE,
        extents: [0.3, 0.5, 0.0],
        offset: [0.0; 3],
        _pad: 0,
    };
    let _ = sheet.set_transform(cone_h.row_id, xf);
    let _ = sheet.set_transform(
        cap_h.row_id,
        WorldTransformf64::identity_at([0.5, 0.0, 0.0]),
    );

    let pushed = match extrude_capsule(&sheet, cap_h.row_id, 4) {
        Some(p) => p,
        None => panic!("expected extruded capsule position"),
    };
    assert!(
        pushed[0] > 0.5,
        "capsule must be pushed out of cone: {pushed:?}"
    );
}
