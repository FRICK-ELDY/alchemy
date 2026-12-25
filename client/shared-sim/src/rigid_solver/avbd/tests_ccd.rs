//! s-1121 単体テスト: 高速体適応サブステップ CCD。

use glam::Vec3;

use super::solver::CCD_MAX_SUBSTEPS;
use super::tests_s1121::{body_pos, body_vel, box_body, make_world, sphere_body, step_tick, DT};
use crate::rigid_solver::RigidSolver;

#[test]
fn ccd_prevents_tunneling_through_thin_floor_and_wall_at_30mps() {
    // 1) 薄い静的床 (厚さ 0.05 m: half_y = 0.025, 中心 y = 2.0) へ 30 m/s で球と箱を下向き射出。
    let thin_floor = box_body([0.0, 2.0, 0.0], [5.0, 0.025, 5.0], 0.0);
    let mut fast_sphere = sphere_body([-1.0, 2.8, 0.0], 0.2, 1.0);
    fast_sphere.delta = [0.0, (-30.0 * DT) as f32, 0.0];
    let mut fast_box = box_body([1.0, 2.8, 0.0], [0.2, 0.2, 0.2], 1.0);
    fast_box.delta = [0.0, (-30.0 * DT) as f32, 0.0];

    let mut floor_w = make_world(&[thin_floor, fast_sphere, fast_box]);
    let mut triggered_ccd = false;
    for t in 0..30 {
        step_tick(&mut floor_w);
        if floor_w.solver.last_substeps > 1 {
            triggered_ccd = true;
        }
        assert!(
            floor_w.solver.last_substeps <= CCD_MAX_SUBSTEPS,
            "tick {t}: substeps exceeded safety cap"
        );
        for row in [1u32, 2u32] {
            let p = body_pos(&floor_w, row);
            let v = body_vel(&floor_w, row);
            assert!(
                p.is_finite() && v.is_finite(),
                "tick {t} row {row}: non-finite"
            );
            assert!(
                p.y > 2.025,
                "tick {t} row {row}: fast body tunneled through 0.05 m thin floor (y={})",
                p.y
            );
        }
    }
    assert!(
        triggered_ccd,
        "30 m/s impact must engage adaptive CCD substeps"
    );

    // 2) 薄い静的壁 (厚さ 0.05 m: half_x = 0.025, 中心 x = 0.0) へ水平 30 m/s で射出。
    let thin_wall = box_body([0.0, 2.0, 0.0], [0.025, 5.0, 5.0], 0.0);
    let mut bullet_sphere = sphere_body([-0.6, 2.0, -1.0], 0.2, 1.0);
    bullet_sphere.delta = [(30.0 * DT) as f32, 0.0, 0.0];
    let mut bullet_box = box_body([-0.6, 2.0, 1.0], [0.2, 0.2, 0.2], 1.0);
    bullet_box.delta = [(30.0 * DT) as f32, 0.0, 0.0];

    let mut wall_w = make_world(&[thin_wall, bullet_sphere, bullet_box]);
    wall_w.solver.set_gravity([0.0, 0.0, 0.0]);
    for t in 0..30 {
        step_tick(&mut wall_w);
        for row in [1u32, 2u32] {
            let p = body_pos(&wall_w, row);
            let v = body_vel(&wall_w, row);
            assert!(
                p.is_finite() && v.is_finite(),
                "tick {t} row {row}: non-finite"
            );
            assert!(
                p.x < -0.025,
                "tick {t} row {row}: fast body tunneled through 0.05 m thin wall (x={})",
                p.x
            );
        }
    }

    // 3) 通常速度帯ではサブステップ 1（定常コスト悪化なし）。
    let mut normal_w = make_world(&[box_body([0.0, 1.0, 0.0], [0.5, 0.5, 0.5], 1.0)]);
    for t in 0..30 {
        step_tick(&mut normal_w);
        assert_eq!(
            normal_w.solver.last_substeps, 1,
            "tick {t}: normal-speed body must not pay CCD substep overhead"
        );
    }

    // 4) 極端速度・+Inf オーバーフロー・NaN 速度でも安全上限クランプ / スキップし非有限化しない。
    let mut extreme = sphere_body([0.0, 5.0, 0.0], 0.2, 1.0);
    extreme.delta = [(500.0 * DT) as f32, 0.0, 0.0];
    let mut extreme_w = make_world(&[extreme]);
    step_tick(&mut extreme_w);
    assert_eq!(extreme_w.solver.last_substeps, CCD_MAX_SUBSTEPS);
    assert!(body_pos(&extreme_w, 0).is_finite() && body_vel(&extreme_w, 0).is_finite());

    extreme_w.solver.cols.v[0] = Vec3::new(f32::INFINITY, 0.0, 0.0);
    extreme_w.solver.step(DT);
    assert_eq!(extreme_w.solver.last_substeps, CCD_MAX_SUBSTEPS);

    extreme_w.solver.cols.v[0] = Vec3::new(f32::NAN, 0.0, 0.0);
    extreme_w.solver.step(DT);
    assert_eq!(extreme_w.solver.last_substeps, 1);

    // 5) CCD サブステップ中の序盤衝突・反発でも tick 全体の body-body 接触ペアを取りこぼさない。
    let thin_wall_hit = box_body([0.0, 2.0, 0.0], [0.025, 5.0, 5.0], 0.0);
    let mut fast_hit = sphere_body([-0.26, 2.0, 0.0], 0.2, 1.0);
    fast_hit.delta = [(30.0 * DT) as f32, 0.0, 0.0];
    let mut trig_w = make_world(&[thin_wall_hit, fast_hit]);
    trig_w.solver.set_gravity([0.0, 0.0, 0.0]);
    step_tick(&mut trig_w);
    assert!(trig_w.solver.last_substeps > 1);
    let mut matched = Vec::new();
    trig_w
        .solver
        .collect_contact_row_pairs_matching_into(|_, _| true, &mut matched, 16);
    assert!(
        matched.contains(&(0, 1)),
        "CCD multi-substep impact must report body-body contact pair (0, 1), got {matched:?}"
    );
}
