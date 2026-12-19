use super::*;
use std::f32::consts::FRAC_PI_4;

#[test]
fn scale_expands_hit_along_axes() {
    let ray = Ray {
        origin: Vec3::new(0.0, 0.0, 3.0),
        dir: Vec3::NEG_Z,
    };
    let unit = [(
        10,
        EntityPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            ..Default::default()
        },
    )];
    // half=0.25 → enter at t=2.75; with scale 2 → half=0.5 → enter at t=2.5
    let t_unit = ray_hit_grabbable_boxes(ray, &unit, 0.25).unwrap().t;
    let scaled = [(
        10,
        EntityPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            sx: 2.0,
            sy: 2.0,
            sz: 2.0,
            ..Default::default()
        },
    )];
    let t_scaled = ray_hit_grabbable_boxes(ray, &scaled, 0.25).unwrap().t;
    assert!(t_scaled < t_unit);
    assert!((t_scaled - 2.5).abs() < 0.05, "t_scaled={t_scaled}");
}

#[test]
fn nonuniform_scale_is_per_axis_not_max_element() {
    // Along +X: sx=2 → half_x=0.5; sy=sz=1 → half_y/z=0.25.
    // Old max_element AABB would use half=0.5 on all axes and hit a ray at y=0.4.
    // Per-axis OBB must miss (0.4 > 0.25).
    let ray = Ray {
        origin: Vec3::new(-3.0, 0.4, 0.0),
        dir: Vec3::X,
    };
    let pose = [(
        10,
        EntityPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            sx: 2.0,
            sy: 1.0,
            sz: 1.0,
            ..Default::default()
        },
    )];
    assert!(
        ray_hit_grabbable_boxes(ray, &pose, 0.25).is_none(),
        "y=0.4 must miss when half_y=0.25"
    );
    let ray_on_axis = Ray {
        origin: Vec3::new(-3.0, 0.0, 0.0),
        dir: Vec3::X,
    };
    let hit = ray_hit_grabbable_boxes(ray_on_axis, &pose, 0.25).expect("x-axis should hit");
    assert!((hit.t - 2.5).abs() < 0.05, "t={}", hit.t);
}

#[test]
fn negative_scale_matches_positive_extent() {
    let ray = Ray {
        origin: Vec3::new(0.0, 0.0, 3.0),
        dir: Vec3::NEG_Z,
    };
    let mirrored = [(
        10,
        EntityPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            sx: -2.0,
            sy: -2.0,
            sz: -2.0,
            ..Default::default()
        },
    )];
    let hit = ray_hit_grabbable_boxes(ray, &mirrored, 0.25).expect("mirror scale hits");
    assert!((hit.t - 2.5).abs() < 0.05, "t={}", hit.t);
}

#[test]
fn aabb_hit_from_front() {
    let ray = Ray {
        origin: Vec3::new(0.0, 0.25, 2.0),
        dir: Vec3::NEG_Z,
    };
    let t = ray_hit_aabb(ray, Vec3::new(0.0, 0.25, 0.0), 0.25).unwrap();
    assert!((t - 1.75).abs() < 0.01, "t={t}");
}

#[test]
fn grabbable_boxes_picks_nearest() {
    let ray = Ray {
        origin: Vec3::new(0.0, 0.25, 3.0),
        dir: Vec3::NEG_Z,
    };
    let boxes = [
        (
            10,
            EntityPose {
                x: 0.0,
                y: 0.25,
                z: 0.0,
                ..Default::default()
            },
        ),
        (
            11,
            EntityPose {
                x: 0.0,
                y: 0.25,
                z: 1.0,
                ..Default::default()
            },
        ),
    ];
    let hit = ray_hit_grabbable_boxes(ray, &boxes, 0.25).unwrap();
    assert_eq!(hit.entity_id, 11);
    assert!((hit.t - 1.75).abs() < 0.05, "t={}", hit.t);
}

#[test]
fn yaw45_obb_hits_where_identity_aabb_misses() {
    // half=0.5 → identity AABB |x|<=0.5. Ray at x=0.6 misses identity.
    // 45° yaw expands XZ footprint to ~0.707 → OBB hits.
    let ray = Ray {
        origin: Vec3::new(0.6, 0.0, 3.0),
        dir: Vec3::NEG_Z,
    };
    let identity = [(
        10,
        EntityPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            ..Default::default()
        },
    )];
    assert!(ray_hit_grabbable_boxes(ray, &identity, 0.5).is_none());

    let q = Quat::from_rotation_y(FRAC_PI_4);
    let rotated = [(
        10,
        EntityPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: q.x,
            qy: q.y,
            qz: q.z,
            qw: q.w,
            ..Default::default()
        },
    )];
    let hit = ray_hit_grabbable_boxes(ray, &rotated, 0.5).expect("OBB should hit");
    assert_eq!(hit.entity_id, 10);
    assert!(hit.t > 0.0 && hit.t < MAX_HIT_DISTANCE);
}

#[test]
fn identity_rotation_matches_aabb() {
    let ray = Ray {
        origin: Vec3::new(0.0, 0.0, 2.0),
        dir: Vec3::NEG_Z,
    };
    let pose = EntityPose {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        ..Default::default()
    };
    let t_aabb = ray_hit_aabb(ray, pose.position(), 0.25).unwrap();
    let t_obb = ray_hit_obb(
        ray,
        pose.position(),
        pose.rotation(),
        local_half_extents(0.25, pose),
    )
    .unwrap();
    assert!((t_aabb - t_obb).abs() < 1e-5);
}

#[test]
fn desktop_look_ray_default_faces_neg_z() {
    let eye = EntityPose {
        x: 0.0,
        y: 1.6,
        z: 6.0,
        ..Default::default()
    };
    let ray = desktop_look_ray(eye, crate::scene::CameraLook::default());
    assert!((ray.origin - Vec3::new(0.0, 1.6, 6.0)).length() < 1e-5);
    assert!((ray.dir - Vec3::NEG_Z).length() < 1e-5);
}

#[test]
fn desktop_look_orient_pitched_has_no_world_roll() {
    let look = crate::scene::CameraLook {
        yaw: 1.1,
        pitch: 0.6,
    };
    let q = desktop_look_orient(look);
    let forward = q * Vec3::NEG_Z;
    let expect = desktop_look_forward(look);
    assert!(
        (forward - expect).length() < 1e-4,
        "forward={forward:?} expect={expect:?}"
    );
    let right = q * Vec3::X;
    assert!(
        right.y.abs() < 1e-4,
        "local +X must stay horizontal (no roll), right={right:?}"
    );
}

#[test]
fn eye_height_horizontal_misses_floor_box_exact_half() {
    let eye = EntityPose {
        x: 0.0,
        y: 1.6,
        z: 6.0,
        ..Default::default()
    };
    let ray = desktop_look_ray(eye, crate::scene::CameraLook::default());
    let boxes = [(
        14,
        EntityPose {
            x: 0.0,
            y: 0.25,
            z: 3.5,
            ..Default::default()
        },
    )];
    assert!(pick_grabbable(ray, &boxes).is_none());
}

#[test]
fn looking_down_hits_floor_box() {
    let eye = EntityPose {
        x: 0.0,
        y: 1.6,
        z: 6.0,
        ..Default::default()
    };
    // ~atan(1.35/2.5) down toward (0, 0.25, 3.5).
    let look = crate::scene::CameraLook {
        yaw: 0.0,
        pitch: -0.5,
    };
    let ray = desktop_look_ray(eye, look);
    let boxes = [(
        14,
        EntityPose {
            x: 0.0,
            y: 0.25,
            z: 3.5,
            ..Default::default()
        },
    )];
    let hit = pick_grabbable_desktop(ray, &boxes, &crate::scene::BoxDefs::default())
        .expect("look-down should hit");
    assert_eq!(hit.entity_id, 14);
}
