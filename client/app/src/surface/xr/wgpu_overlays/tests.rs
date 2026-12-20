use glam::Vec3;

use crate::spatial_lens::QuadraticBezier3;

use super::laser_geometry::{
    build_laser_curve_vertices, laser_cursor_octahedron, laser_curve_indices,
    laser_curve_is_drawable, LASER_BEZIER_SEGMENTS, LASER_CURVE_SIDES, LASER_CURVE_VERTICES,
};

fn ring_centroid(verts: &[[f32; 3]; LASER_CURVE_VERTICES], ring: usize) -> Vec3 {
    let base = ring * LASER_CURVE_SIDES;
    let mut sum = Vec3::ZERO;
    for i in 0..LASER_CURVE_SIDES {
        sum += Vec3::from_array(verts[base + i]);
    }
    sum / LASER_CURVE_SIDES as f32
}

#[test]
fn laser_curve_vertices_match_endpoints_and_bend_at_mid() {
    let curve = QuadraticBezier3::from_raw_aim([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, -2.0]);
    let radius = 0.004;
    let verts = build_laser_curve_vertices(curve, radius);
    assert!(verts.iter().all(|v| v.iter().all(|c| c.is_finite())));

    let start = ring_centroid(&verts, 0);
    let end = ring_centroid(&verts, LASER_BEZIER_SEGMENTS);
    let mid = ring_centroid(&verts, LASER_BEZIER_SEGMENTS / 2);
    assert!((start - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);
    assert!((end - Vec3::new(0.0, 1.0, -2.0)).length() < 1e-5);
    assert!(mid.x > 0.4, "expected bend toward +X, mid={mid:?}");

    // Corner distance from ring center equals sqrt(2) * radius.
    let corner0 = Vec3::from_array(verts[0]);
    let expected_corner = radius * std::f32::consts::SQRT_2;
    assert!(
        ((corner0 - start).length() - expected_corner).abs() < 1e-5,
        "corner distance mismatch"
    );
}

#[test]
fn laser_curve_vertices_handle_vertical_and_reversal_curves() {
    for (raw_dir, target) in [
        ([0.0, 1.0, 0.0], [0.0, 3.0, 0.0]),
        ([0.0, -1.0, 0.0], [0.0, 3.0, 0.0]),
        ([0.0, 0.0, 1.0], [0.0, 0.0, -2.0]),
    ] {
        let curve = QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], raw_dir, target);
        let verts = build_laser_curve_vertices(curve, 0.005);
        assert!(verts.iter().all(|v| v.iter().all(|c| c.is_finite())));
    }
}

#[test]
fn laser_curve_indices_in_bounds() {
    let idx = laser_curve_indices();
    assert!(idx.iter().all(|&i| (i as usize) < LASER_CURVE_VERTICES));
}

#[test]
fn laser_curve_drawable_rejects_non_finite_control_or_radius() {
    let valid = QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 0.0, -2.0]);
    assert!(laser_curve_is_drawable(valid, 0.004));
    assert!(!laser_curve_is_drawable(valid, 0.0));
    assert!(!laser_curve_is_drawable(valid, f32::NAN));
    let bad_ctrl = QuadraticBezier3 {
        control: [0.0, f32::NAN, 0.0],
        ..valid
    };
    assert!(!laser_curve_is_drawable(bad_ctrl, 0.004));
}

#[test]
fn laser_cursor_octahedron_indices_in_bounds() {
    let (verts, indices) = laser_cursor_octahedron();
    assert!(indices.iter().all(|&i| (i as usize) < verts.len()));
    assert!(verts.iter().all(|v| v.iter().all(|c| c.is_finite())));
}
