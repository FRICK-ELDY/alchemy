use super::*;

#[test]
fn center_ray_hits_quad_center() {
    let head_pos = Vec3::new(0.0, 1.6, 0.0);
    let head_orient = Quat::IDENTITY;
    let ray = Ray {
        origin: head_pos,
        dir: Vec3::NEG_Z,
    };
    let (px, py) = ray_hit_dash_quad(head_pos, head_orient, ray, 960.0, 540.0).unwrap();
    assert!((px - 480.0).abs() < 1.0, "px={px}");
    assert!((py - 270.0).abs() < 1.0, "py={py}");
}

#[test]
fn desktop_meters_helper_still_hits_center() {
    let head_pos = Vec3::new(0.0, 1.6, 0.0);
    let head_orient = Quat::IDENTITY;
    let ray = Ray {
        origin: head_pos,
        dir: Vec3::NEG_Z,
    };
    let (px, py) = ray_hit_desktop_dash_quad(head_pos, head_orient, ray, 960.0, 540.0).unwrap();
    assert!((px - 480.0).abs() < 1.0, "px={px}");
    assert!((py - 270.0).abs() < 1.0, "py={py}");
}

#[test]
fn miss_when_ray_goes_sideways() {
    let head_pos = Vec3::ZERO;
    let head_orient = Quat::IDENTITY;
    let ray = Ray {
        origin: head_pos,
        dir: Vec3::X,
    };
    assert!(ray_hit_dash_quad(head_pos, head_orient, ray, 100.0, 100.0).is_none());
}

#[test]
fn center_hit_length_stops_short_of_quad() {
    let head_pos = Vec3::new(0.0, 1.6, 0.0);
    let head_orient = Quat::IDENTITY;
    let ray = Ray {
        origin: head_pos,
        dir: Vec3::NEG_Z,
    };
    let len = laser_length(head_pos, head_orient, ray, 960.0, 540.0);
    // OBB half-depth 0.01: tip stops short of the front face, not mid-plane (x00fa).
    let expected = QUAD_DISTANCE - 0.01 - LASER_TIP_GAP;
    assert!(
        (len - expected).abs() < 0.01,
        "len={len} expected ~{expected}"
    );
}

#[test]
fn miss_uses_open_air_length_and_far_world_hit_reaches_target() {
    let head_pos = Vec3::ZERO;
    let head_orient = Quat::IDENTITY;
    let ray = Ray {
        origin: head_pos,
        dir: Vec3::X,
    };
    assert!(
        (laser_length(head_pos, head_orient, ray, 100.0, 100.0) - OPEN_AIR_LASER_LENGTH).abs()
            < 1e-5
    );
    assert!((laser_length_from_world_hit(None) - OPEN_AIR_LASER_LENGTH).abs() < 1e-5);
    let far_hit = crate::world_hit::BoxHit {
        entity_id: 99,
        t: 2500.0,
    };
    assert!((laser_length_from_world_hit(Some(far_hit)) - (2500.0 - LASER_TIP_GAP)).abs() < 1e-3);
}

#[test]
fn aim_orient_from_smoothed_dir_points_neg_z() {
    let raw = Quat::from_rotation_y(0.4);
    let target = Vec3::new(0.2, 0.5, -0.8).normalize();
    let aligned = aim_orient_from_smoothed_dir(raw, target);
    assert!((aligned.length() - 1.0).abs() < 1e-5);
    let fwd = (aligned * Vec3::NEG_Z).normalize();
    assert!(
        (fwd - target).length() < 1e-4,
        "fwd={fwd:?} target={target:?}"
    );
}

#[test]
fn aim_orient_from_smoothed_dir_zero_keeps_raw() {
    let raw = Quat::from_rotation_x(0.3);
    let aligned = aim_orient_from_smoothed_dir(raw, Vec3::ZERO);
    assert!((aligned.dot(raw) - 1.0).abs() < 1e-5 || (aligned.dot(raw) + 1.0).abs() < 1e-5);
}

#[test]
fn aim_orient_near_opposite_stays_unit_and_points_target() {
    let raw = Quat::IDENTITY; // -Z
    let target = Vec3::Z; // opposite
    let aligned = aim_orient_from_smoothed_dir(raw, target);
    assert!((aligned.length() - 1.0).abs() < 1e-4);
    let fwd = (aligned * Vec3::NEG_Z).normalize();
    assert!((fwd - target).length() < 1e-3, "fwd={fwd:?}");
    // Second call must not jitter the forward (stable axis).
    let again = aim_orient_from_smoothed_dir(raw, target);
    let fwd2 = (again * Vec3::NEG_Z).normalize();
    assert!((fwd - fwd2).length() < 1e-5);
}

#[test]
fn aim_orient_pose_to_ray_matches_smoothed_and_keeps_twist() {
    let pos = Vec3::new(1.0, 2.0, 3.0);
    let raw = Quat::from_euler(glam::EulerRot::YXZ, 0.35, -0.2, 0.55);
    let raw_up = (raw * Vec3::Y).normalize();
    let target = Vec3::new(0.15, 0.4, -0.9).normalize();
    let aligned = aim_orient_from_smoothed_dir(raw, target);
    let ray = pose_to_ray(pos, aligned);
    assert_eq!(ray.origin, pos);
    assert!(
        (ray.dir - target).length() < 1e-4,
        "ray.dir={:?} target={target:?}",
        ray.dir
    );
    // Twist: local +Y after align should stay near the raw up projected off target.
    let aligned_up = (aligned * Vec3::Y).normalize();
    let raw_up_rej = (raw_up - target * raw_up.dot(target)).normalize_or_zero();
    let aligned_up_rej = (aligned_up - target * aligned_up.dot(target)).normalize_or_zero();
    if raw_up_rej.length_squared() > 1e-6 && aligned_up_rej.length_squared() > 1e-6 {
        assert!(
            raw_up_rej.dot(aligned_up_rej) > 0.98,
            "twist drifted: raw_up_rej={raw_up_rej:?} aligned_up_rej={aligned_up_rej:?}"
        );
    }
}

#[test]
fn frozen_context_board_hit_at_center() {
    let aim_pos = Vec3::new(0.0, 1.4, 0.0);
    let aim_orient = Quat::IDENTITY;
    let head_orient = Quat::IDENTITY;
    let (center, orient) = freeze_context_board(aim_pos, aim_orient, head_orient);
    let ray = pose_to_ray(aim_pos, aim_orient);
    match classify_context_board_ray(center, orient, ray, 960.0, 540.0) {
        ContextBoardRayHit::Inside { px, py } => {
            assert!((px - 480.0).abs() < 2.0, "px={px}");
            assert!((py - 270.0).abs() < 2.0, "py={py}");
        }
        other => panic!("expected Inside, got {other:?}"),
    }
}

#[test]
fn frozen_context_board_miss_closes_path() {
    let aim_pos = Vec3::ZERO;
    let (center, orient) = freeze_context_board(aim_pos, Quat::IDENTITY, Quat::IDENTITY);
    let ray = Ray {
        origin: aim_pos,
        dir: Vec3::X,
    };
    assert_eq!(
        classify_context_board_ray(center, orient, ray, 960.0, 540.0),
        ContextBoardRayHit::Miss
    );
}

#[test]
fn context_board_edge_keeps_clamped_pointer() {
    let aim_pos = Vec3::new(0.0, 1.4, 0.0);
    let (center, orient) = freeze_context_board(aim_pos, Quat::IDENTITY, Quat::IDENTITY);
    let (bw, _bh) = crate::context_radial::context_board_size(960.0, 540.0);
    // Aim slightly past the right edge but inside leave pad.
    let edge_x = bw * 0.5 * 1.1;
    let origin = center + Vec3::new(edge_x, 0.0, 0.3);
    let ray = Ray {
        origin,
        dir: Vec3::NEG_Z,
    };
    match classify_context_board_ray(center, orient, ray, 960.0, 540.0) {
        ContextBoardRayHit::Edge { px, .. } => {
            assert!((px - 960.0).abs() < 1.0, "clamped px={px}");
        }
        other => panic!("expected Edge, got {other:?}"),
    }
}
