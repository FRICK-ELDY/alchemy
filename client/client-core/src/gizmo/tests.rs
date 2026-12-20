use std::f32::consts::PI;

use alchemy_protocol::scrub_dirty;
use glam::{Quat, Vec3};

use super::*;

fn pose(id: u32, x: f64, y: f64, z: f64) -> GizmoTargetPose {
    GizmoTargetPose {
        entity_id: id,
        pos: [x, y, z],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    }
}

#[test]
fn hit_test_translate_and_scale_pick_correct_axis() {
    let origin = Vec3::new(0.0, 1.0, 0.0);
    let scale = 1.0;
    // Ray aiming directly at +X arrow midpoint (0.6, 1.0, 0.0) from camera at (0.6, 1.0, 4.0)
    let hit_x = hit_test_gizmo(
        Vec3::new(0.6, 1.0, 4.0),
        Vec3::NEG_Z,
        origin,
        Quat::IDENTITY,
        GizmoMode::Translate,
        scale,
    );
    assert_eq!(hit_x, Some(GizmoAxis::X));

    // Ray aiming at +Y cube midpoint (0.0, 1.6, 0.0)
    let hit_y = hit_test_gizmo(
        Vec3::new(0.0, 1.6, 4.0),
        Vec3::NEG_Z,
        origin,
        Quat::IDENTITY,
        GizmoMode::Scale,
        scale,
    );
    assert_eq!(hit_y, Some(GizmoAxis::Y));

    // Ray aiming at +Z arrow midpoint (0.0, 1.0, 0.6) from side camera (4.0, 1.0, 0.6)
    let hit_z = hit_test_gizmo(
        Vec3::new(4.0, 1.0, 0.6),
        Vec3::NEG_X,
        origin,
        Quat::IDENTITY,
        GizmoMode::Translate,
        scale,
    );
    assert_eq!(hit_z, Some(GizmoAxis::Z));
}

#[test]
fn hit_test_rotate_ring_picks_ring_plane() {
    let origin = Vec3::ZERO;
    let scale = 1.0;
    // Point on Z ring (in XY plane): (0.85, 0.0, 0.0), viewed along -Z from (0.85, 0.0, 3.0)
    let hit_z = hit_test_gizmo(
        Vec3::new(0.85, 0.0, 3.0),
        Vec3::NEG_Z,
        origin,
        Quat::IDENTITY,
        GizmoMode::Rotate,
        scale,
    );
    assert_eq!(hit_z, Some(GizmoAxis::Z));
}

#[test]
fn translate_drag_supports_grid_snap_world_and_local_and_multi_select() {
    let targets = vec![pose(10, 0.0, 1.0, 0.0), pose(11, 2.0, 1.0, 0.0)];
    let snap = SnapConfig {
        grid_step_m: 0.5,
        ..Default::default()
    };
    // Pivot is (1.0, 1.0, 0.0). Start ray hits X at x=1.5 -> move to x=2.37 -> delta=0.87 -> snaps to 1.0m.
    let mut drag = GizmoDrag::begin(
        GizmoMode::Translate,
        GizmoSpace::World,
        GizmoAxis::X,
        targets,
        Vec3::new(1.5, 1.0, 4.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin drag");
    assert!(drag.update(Vec3::new(2.37, 1.0, 4.0), Vec3::NEG_Z, snap));
    let commits = drag.finish();
    assert_eq!(commits.len(), 2);
    assert!((commits[0].after.pos[0] - 1.0).abs() < 1e-4);
    assert!((commits[1].after.pos[0] - 3.0).abs() < 1e-4);
    assert!(commits[0].pos_dirty && !commits[0].rot_dirty && !commits[0].scale_dirty);

    // Local space rotated 90° around Y: local +X is world -Z.
    let mut rotated = pose(20, 0.0, 0.0, 0.0);
    let q = Quat::from_rotation_y(PI * 0.5);
    rotated.rot = [q.x, q.y, q.z, q.w];
    let mut local_drag = GizmoDrag::begin(
        GizmoMode::Translate,
        GizmoSpace::Local,
        GizmoAxis::X,
        vec![rotated],
        Vec3::new(4.0, 0.0, -0.5),
        Vec3::NEG_X,
        1.0,
    )
    .expect("begin local drag");
    assert!(local_drag.update(
        Vec3::new(4.0, 0.0, -1.5),
        Vec3::NEG_X,
        SnapConfig::default()
    ));
    let c = local_drag.finish();
    assert_eq!(c.len(), 1);
    assert!(c[0].after.pos[0].abs() < 1e-4);
    assert!((c[0].after.pos[2] - (-1.0)).abs() < 1e-4);
}

#[test]
fn rotate_drag_snaps_angle_and_scale_drag_snaps_scale() {
    let mut drag = GizmoDrag::begin(
        GizmoMode::Rotate,
        GizmoSpace::World,
        GizmoAxis::Z,
        vec![pose(10, 0.0, 0.0, 0.0)],
        Vec3::new(1.0, 0.0, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin rotate");
    let snap = SnapConfig {
        angle_step_deg: 45.0,
        ..Default::default()
    };
    // Rotate by ~40 deg around Z -> snaps to 45 deg.
    let ang = 40.0f32.to_radians();
    assert!(drag.update(Vec3::new(ang.cos(), ang.sin(), 3.0), Vec3::NEG_Z, snap));
    let commits = drag.finish();
    assert_eq!(commits.len(), 1);
    assert!(commits[0].rot_dirty);
    let expected = Quat::from_rotation_z(45.0f32.to_radians());
    assert!(commits[0].after.quat().dot(expected).abs() > 0.999);

    // Scale drag along Y with 0.25 step.
    let mut sdrag = GizmoDrag::begin(
        GizmoMode::Scale,
        GizmoSpace::Local,
        GizmoAxis::Y,
        vec![pose(10, 0.0, 0.0, 0.0)],
        Vec3::new(0.0, 0.5, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin scale");
    let ssnap = SnapConfig {
        scale_step: 0.25,
        ..Default::default()
    };
    // Delta +0.62 -> raw factor 1.62 -> snaps to 1.5.
    assert!(sdrag.update(Vec3::new(0.0, 1.12, 3.0), Vec3::NEG_Z, ssnap));
    let sc = sdrag.finish();
    assert_eq!(sc.len(), 1);
    assert!(sc[0].scale_dirty);
    assert!((sc[0].after.scale[1] - 1.5).abs() < 1e-4);
}

#[test]
fn two_hand_manipulation_scales_rotates_and_translates() {
    let mut manip = TwoHandManipState::begin(
        Vec3::new(-0.25, 1.0, 0.0),
        Vec3::new(0.25, 1.0, 0.0),
        vec![pose(42, 0.0, 1.0, 0.0)],
    )
    .expect("begin two-hand");

    // Double the hand distance (0.5 -> 1.0), rotate 90 deg around Y, shift midpoint +0.5 on Y.
    let left2 = Vec3::new(0.0, 1.5, 0.5);
    let right2 = Vec3::new(0.0, 1.5, -0.5);
    assert!(manip.update(left2, right2, SnapConfig::default()));
    let commits = manip.finish();
    assert_eq!(commits.len(), 1);
    let c = &commits[0];
    assert!(c.pos_dirty && c.rot_dirty && c.scale_dirty);
    assert!((c.after.pos[1] - 1.5).abs() < 1e-4);
    assert!((c.after.scale[0] - 2.0).abs() < 1e-4);
    assert!((c.after.scale[1] - 2.0).abs() < 1e-4);
    assert!((c.after.scale[2] - 2.0).abs() < 1e-4);
    let expected_q = Quat::from_rotation_y(PI * 0.5);
    assert!(c.after.quat().dot(expected_q).abs() > 0.999);
}

#[test]
fn build_gizmo_mesh_produces_valid_triangles_for_all_modes() {
    for mode in [GizmoMode::Translate, GizmoMode::Rotate, GizmoMode::Scale] {
        let mesh = build_gizmo_mesh(
            Vec3::ZERO,
            Quat::IDENTITY,
            mode,
            0.5,
            Some(GizmoAxis::X),
            &[Vec3::new(1.0, 0.0, 0.0)],
        );
        assert!(!mesh.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);
        let n = mesh.vertices.len() as u32;
        assert!(mesh.indices.iter().all(|&i| i < n));
    }
}

#[test]
fn world_space_scale_and_multi_pivot_position_scale_converge() {
    // Target rotated +90 deg around Y: world +X maps onto local -Z (|local Z| = 1).
    let q90 = Quat::from_rotation_y(PI * 0.5);
    let mut rotated = pose(1, 2.0, 0.0, 0.0);
    rotated.rot = q90.to_array();
    let mut sdrag = GizmoDrag::begin(
        GizmoMode::Scale,
        GizmoSpace::World,
        GizmoAxis::X,
        vec![rotated],
        Vec3::new(2.5, 0.0, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin world scale");
    assert!(sdrag.update(Vec3::new(3.5, 0.0, 3.0), Vec3::NEG_Z, SnapConfig::default()));
    let commits = sdrag.finish();
    assert_eq!(commits.len(), 1);
    assert!(commits[0].scale_dirty);
    assert!((commits[0].after.scale[0] - 1.0).abs() < 1e-4);
    assert!((commits[0].after.scale[2] - 2.0).abs() < 1e-4);

    // Multi-select scale around pivot scales member offsets relative to pivot.
    let p1 = pose(1, -1.0, 0.0, 0.0);
    let p2 = pose(2, 1.0, 0.0, 0.0);
    let mut mdrag = GizmoDrag::begin(
        GizmoMode::Scale,
        GizmoSpace::World,
        GizmoAxis::X,
        vec![p1, p2],
        Vec3::new(0.5, 0.0, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin multi scale");
    assert!(mdrag.update(Vec3::new(1.5, 0.0, 3.0), Vec3::NEG_Z, SnapConfig::default()));
    let mc = mdrag.finish();
    assert_eq!(mc.len(), 2);
    assert!(mc[0].pos_dirty && mc[1].pos_dirty);
    assert!((mc[0].after.pos[0] - (-2.0)).abs() < 1e-4);
    assert!((mc[1].after.pos[0] - 2.0).abs() < 1e-4);
}

#[test]
fn two_hand_continuous_rotation_crosses_180_without_flip() {
    let mut manip = TwoHandManipState::begin(
        Vec3::new(-0.5, 1.0, 0.0),
        Vec3::new(0.5, 1.0, 0.0),
        vec![pose(7, 0.0, 1.0, 0.0)],
    )
    .expect("begin two-hand");
    // Rotate 210 deg in 30 deg steps around Y (crosses 180 deg anti-parallel chord).
    for step in 1..=7 {
        let theta = (step as f32) * (PI / 6.0);
        let q = Quat::from_rotation_y(theta);
        let half = q * Vec3::new(0.5, 0.0, 0.0);
        assert!(manip.update(
            Vec3::new(0.0, 1.0, 0.0) - half,
            Vec3::new(0.0, 1.0, 0.0) + half,
            SnapConfig::default()
        ));
    }
    let commits = manip.finish();
    let expected = Quat::from_rotation_y(7.0 * PI / 6.0);
    assert!(commits[0].after.quat().dot(expected).abs() > 0.999);
}

#[test]
fn non_finite_targets_shallow_ray_clamp_and_hover_blocked_semantics() {
    // Non-finite target -> gizmo_frame returns None.
    let mut bad = pose(99, f64::NAN, 0.0, 0.0);
    bad.pos[0] = f64::NAN;
    assert!(gizmo_frame(&[bad], GizmoSpace::World).is_none());

    // Shallow ray (~1.1 deg off axis: raw projection ~150m) clamps within [-50, 50].
    let mut drag = GizmoDrag::begin(
        GizmoMode::Translate,
        GizmoSpace::World,
        GizmoAxis::X,
        vec![pose(1, 0.0, 0.0, 0.0)],
        Vec3::new(0.5, 0.0, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin drag");
    let shallow_dir = Vec3::new(1.0, 0.0, -0.02).normalize();
    assert!(drag.update(Vec3::new(0.0, 0.0, 3.0), shallow_dir, SnapConfig::default()));
    let commits = drag.finish();
    assert_eq!(commits.len(), 1);
    assert!(commits[0].after.pos[0].is_finite());
    assert!((commits[0].after.pos[0] - 50.0).abs() < 1e-4);

    // Ray pointing away from axis (closest point behind camera, t <= 0) must NOT warp.
    let mut behind_drag = GizmoDrag::begin(
        GizmoMode::Translate,
        GizmoSpace::World,
        GizmoAxis::X,
        vec![pose(1, 0.0, 0.0, 0.0)],
        Vec3::new(0.5, 0.0, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin drag");
    let away_dir = Vec3::new(0.5, 0.0, 1.0).normalize();
    assert!(!behind_drag.update(Vec3::new(0.0, 0.0, 3.0), away_dir, SnapConfig::default()));
    assert!(behind_drag.finish().is_empty());

    // Multi-select Scale with scale_step snaps both member scales AND pivot-relative positions.
    let p1 = pose(1, -1.0, 0.0, 0.0);
    let p2 = pose(2, 1.0, 0.0, 0.0);
    let mut snap_mdrag = GizmoDrag::begin(
        GizmoMode::Scale,
        GizmoSpace::World,
        GizmoAxis::X,
        vec![p1, p2],
        Vec3::new(0.5, 0.0, 3.0),
        Vec3::NEG_Z,
        1.0,
    )
    .expect("begin multi scale snap");
    let ssnap = SnapConfig {
        scale_step: 0.5,
        ..Default::default()
    };
    // Raw factor 1.62 -> snaps to 1.5 -> positions must move to ±1.5 (not ±1.62).
    assert!(snap_mdrag.update(Vec3::new(1.12, 0.0, 3.0), Vec3::NEG_Z, ssnap));
    let sc = snap_mdrag.finish();
    assert!((sc[0].after.pos[0] - (-1.5)).abs() < 1e-4);
    assert!((sc[1].after.pos[0] - 1.5).abs() < 1e-4);

    // hover_blocked = true (e.g. cursor drifts over panel) must NOT cancel an active drag.
    let mut rt = GizmoRuntime::default();
    let t0_ms: u64 = 0;
    let target = pose(10, 0.0, 1.0, 0.0);
    let cam = Vec3::new(0.0, 1.0, 5.0);
    let _ = rt.tick_pointer(
        &[target],
        GizmoMode::Rotate,
        GizmoSpace::World,
        SnapConfig::default(),
        cam,
        Some((Vec3::new(0.0, 1.75, 5.0), Vec3::NEG_Z)),
        true,
        false,
        false,
        t0_ms,
    );
    assert!(rt.is_dragging());
    let cmds = rt.tick_pointer(
        &[target],
        GizmoMode::Rotate,
        GizmoSpace::World,
        SnapConfig::default(),
        cam,
        Some((Vec3::new(0.0, 1.0, 5.75), Vec3::new(0.0, 0.0, -1.0))),
        true,
        false,
        true, // hover_blocked while dragging -> drag stays alive
        t0_ms + 50,
    );
    assert!(rt.is_dragging());
    // Single-target Rotate dirty_mask only sets ROT (no unnecessary POS overwrite).
    if let Some(GizmoCommand::VolatileScrub { dirty_mask, .. }) = cmds.first() {
        assert_eq!(*dirty_mask, scrub_dirty::ROT);
    }
}
