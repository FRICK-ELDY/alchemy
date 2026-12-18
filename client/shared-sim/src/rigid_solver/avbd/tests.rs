//! AVBD ソルバーの単体テスト（s-790 Phase B / PR 1）。
//!
//! 観点: 自由落下の数値、接地・静止・スリープ、OBB スタック、OBB の回転、球-球・球-箱、
//! 転がり（摩擦）、質量比、固定障害物、外部編集の再同期、非有限入力の fail-closed、決定性。

use std::collections::HashSet;

use glam::{Quat, Vec3};

use super::AvbdRigidSolver;
use crate::rigid_solver::RigidSolver;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask};

const DT: f64 = 1.0 / 60.0;

#[derive(Clone, Copy)]
struct Body {
    pos: [f64; 3],
    rot: [f32; 4],
    shape: ColliderShape,
    inv_mass: f64,
    dynamic: bool,
    delta: [f32; 3],
}

fn ball(pos: [f64; 3], r: f32, inv_mass: f64) -> Body {
    Body {
        pos,
        rot: [0.0, 0.0, 0.0, 1.0],
        shape: ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [r, 0.0, 0.0],
        },
        inv_mass,
        dynamic: inv_mass > 0.0,
        delta: [0.0; 3],
    }
}

fn cube(pos: [f64; 3], h: f32, inv_mass: f64) -> Body {
    Body {
        pos,
        rot: [0.0, 0.0, 0.0, 1.0],
        shape: ColliderShape {
            shape_type: ColliderShape::BOX,
            extents: [h, h, h],
        },
        inv_mass,
        dynamic: inv_mass > 0.0,
        delta: [0.0; 3],
    }
}

fn tilted(mut b: Body, axis: [f32; 3], angle: f32) -> Body {
    let q = Quat::from_axis_angle(Vec3::from_array(axis).normalize(), angle);
    b.rot = q.to_array();
    b
}

struct World {
    sheet: EpochSheet,
    rows: HashSet<u32>,
    solver: AvbdRigidSolver,
}

fn world(bodies: &[Body]) -> World {
    let mut sheet = EpochSheet::with_capacity(bodies.len());
    let mut rows = HashSet::new();
    for b in bodies {
        let row = sheet.alloc_row().row_id;
        let i = row as usize;
        let mut bits =
            ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER;
        if b.dynamic {
            bits |= ReadinessMask::DYNAMIC;
            rows.insert(row);
        }
        sheet.readiness[i] = ReadinessMask(bits);
        sheet.world_transforms[i].position = b.pos;
        sheet.world_transforms[i].rotation = b.rot;
        sheet.world_transforms[i].inv_mass = b.inv_mass;
        sheet.world_transforms[i].frame_delta_xyz = b.delta;
        sheet.colliders[i] = b.shape;
    }
    World {
        sheet,
        rows,
        solver: AvbdRigidSolver::new(),
    }
}

/// 1 tick: 同期 → 解く → 書き戻し → スリープ反映（`xpbd` は含まない）。
fn tick(w: &mut World) {
    let tick_start = w.sheet.clone();
    w.solver.sync_from_sheet(&tick_start, &w.sheet, &w.rows, DT);
    w.solver.step(DT);
    w.solver.write_back_to_sheet(&mut w.sheet);
    w.solver.sync_sleeping_to_sheet(&mut w.sheet);
}

fn run(w: &mut World, ticks: usize) {
    for _ in 0..ticks {
        tick(w);
    }
}

fn pos(w: &World, row: u32) -> Vec3 {
    let p = w.sheet.world_transforms[row as usize].position;
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

fn up_axis(w: &World, row: u32) -> Vec3 {
    Quat::from_array(w.sheet.world_transforms[row as usize].rotation) * Vec3::Y
}

fn is_sleeping(w: &World, row: u32) -> bool {
    w.sheet.readiness[row as usize].contains(ReadinessMask::SLEEPING)
}

#[test]
fn free_fall_matches_discrete_gravity() {
    // f32 の精度を避けるため高さは 10 m（ulp ≈ 1e-6 m）。
    let mut w = world(&[ball([0.0, 10.0, 0.0], 0.5, 1.0)]);
    run(&mut w, 30);
    // 離散積分の解析値（v_n = g·n·h、x_n = x0 + g·h²·n(n+1)/2）。
    let n = 30.0_f32;
    let h = DT as f32;
    let vy_expected = -9.81 * n * h;
    let y_expected = 10.0 - 9.81 * h * h * n * (n + 1.0) / 2.0;
    let vy = w.solver.cols.v[0].y;
    assert!(
        (vy - vy_expected).abs() < 1e-3,
        "vy={vy}, expected {vy_expected}"
    );
    assert!(
        (pos(&w, 0).y - y_expected).abs() < 1e-3,
        "y={}, expected {y_expected}",
        pos(&w, 0).y
    );
}

#[test]
fn box_rests_on_ground_without_sinking_and_sleeps() {
    let mut w = world(&[cube([0.0, 0.5, 0.0], 0.5, 1.0)]);
    run(&mut w, 120);
    let p = pos(&w, 0);
    assert!((p.y - 0.5).abs() < 0.005, "y={} should rest at 0.5", p.y);
    assert!(p.x.abs() < 1e-3 && p.z.abs() < 1e-3, "drifted: {p:?}");
    assert!(is_sleeping(&w, 0), "resting body should be marked SLEEPING");
}

#[test]
fn sphere_drop_bounces_up_after_impact() {
    let mut w = world(&[ball([0.0, 2.0, 0.0], 0.5, 1.0)]);
    let mut touched = false;
    let mut bounced = false;
    for _ in 0..120 {
        tick(&mut w);
        let y = pos(&w, 0).y;
        if y <= 0.5 + 0.002 {
            touched = true;
        }
        if touched && y >= 0.5 + 0.01 {
            bounced = true;
            break;
        }
    }
    assert!(touched, "sphere should reach the ground");
    assert!(
        bounced,
        "sphere should bounce after impact (restitution > 0)"
    );
}

#[test]
fn dropped_two_box_stack_settles_on_ground() {
    // 空中から落下して衝突する 2 段積み（host-server s-790 統合テストと同条件、-9.81 と -2.2 の両重力）。
    for gy in [-9.81_f32, -2.2_f32] {
        let mut w = world(&[
            cube([0.0, 0.6, 0.0], 0.5, 1.0),
            cube([0.0, 1.8, 0.0], 0.5, 1.0),
            cube([5.0, 0.55, 0.0], 0.5, 1.0),
            cube([5.45, 1.8, 0.0], 0.5, 1.0),
            ball([-1.5, 2.0, 4.5], 0.5, 1.0),
        ]);
        w.solver.set_gravity([0.0, gy, 0.0]);
        run(&mut w, 120);
        let y0 = pos(&w, 0).y;
        let y1 = pos(&w, 1).y;
        assert!(
            (y0 - 0.5).abs() < 0.05,
            "gy={gy}: lower box y={y0} should rest near 0.5"
        );
        assert!(
            (y1 - 1.5).abs() < 0.05,
            "gy={gy}: upper box y={y1} should rest near 1.5"
        );
        // オフセンター衝突ペア（row 2, 3）と球（row 4）も有限値で吹き飛ばず、row 3 は回転する。
        for row in 2..=4u32 {
            let p = pos(&w, row);
            assert!(p.is_finite(), "gy={gy}: row {row} non-finite pos={p:?}");
            assert!(
                p.y > 0.3 && p.y < 6.0 && p.x.abs() < 15.0,
                "gy={gy}: row {row} exploded out of range, pos={p:?}"
            );
        }
        let q3 = w.sheet.world_transforms[3].rotation;
        assert!(
            q3[0].abs() + q3[1].abs() + q3[2].abs() > 0.05,
            "gy={gy}: off-center box should rotate, q3={q3:?}"
        );
    }
}

#[test]
fn ten_box_stack_stays_upright() {
    let mut bodies = Vec::new();
    for i in 0..10 {
        bodies.push(cube([0.0, 0.5 + i as f64 * 1.001, 0.0], 0.5, 1.0));
    }
    let mut w = world(&bodies);
    run(&mut w, 300);
    let top = pos(&w, 9);
    assert!(
        (top.y - 9.5).abs() < 0.05,
        "top box y={} should be near 9.5",
        top.y
    );
    for row in 0..10u32 {
        let p = pos(&w, row);
        assert!(
            p.x.abs() < 0.02 && p.z.abs() < 0.02,
            "box {row} drifted: {p:?}"
        );
        assert!(p.y > 0.4, "box {row} sank into ground: y={}", p.y);
    }
}

#[test]
fn tilted_box_rotates_flat_when_dropped() {
    let b = tilted(cube([0.0, 3.0, 0.0], 0.5, 1.0), [0.0, 0.0, 1.0], 0.5);
    let mut w = world(&[b]);
    run(&mut w, 360);
    let up = up_axis(&w, 0);
    assert!(up.y > 0.98, "box should settle flat, up={up:?}");
    assert!(
        pos(&w, 0).y < 0.52,
        "box should rest on the ground, y={}",
        pos(&w, 0).y
    );
}

#[test]
fn sphere_sphere_overlap_is_separated() {
    let mut w = world(&[
        ball([0.0, 5.0, 0.0], 0.5, 1.0),
        ball([0.8, 5.0, 0.0], 0.5, 1.0),
    ]);
    w.solver.set_gravity([0.0, 0.0, 0.0]);
    run(&mut w, 60);
    let d = (pos(&w, 1) - pos(&w, 0)).length();
    assert!(d > 0.99, "spheres should separate to ~1.0, got {d}");
}

#[test]
fn sphere_rolls_forward_without_slipping() {
    let mut s = ball([0.0, 0.5, 0.0], 0.5, 1.0);
    s.delta = [3.0 * DT as f32, 0.0, 0.0];
    let mut w = world(&[s]);
    run(&mut w, 120);
    let v = w.solver.cols.v[0];
    let omega = w.solver.cols.w[0];
    assert!(v.x > 0.5, "sphere should keep moving forward, v={v:?}");
    // 転がり条件: 接地点速度 v_x + ω_z·r ≈ 0（ω_z は負）。
    let slip = v.x + omega.z * 0.5;
    assert!(
        slip.abs() < 0.2 * v.x + 0.05,
        "still slipping: slip={slip}, v={v:?}, w={omega:?}"
    );
}

#[test]
fn heavy_box_on_light_box_stays_stacked() {
    let mut w = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        cube([0.0, 1.5, 0.0], 0.5, 0.01),
    ]);
    run(&mut w, 240);
    let lower = pos(&w, 0);
    let upper = pos(&w, 1);
    assert!((lower.y - 0.5).abs() < 0.03, "lower box y={}", lower.y);
    assert!((upper.y - 1.5).abs() < 0.03, "upper box y={}", upper.y);
}

#[test]
fn sphere_lands_on_static_shelf() {
    let shelf = Body {
        dynamic: false,
        ..cube([0.0, 1.0, 0.0], 1.0, 0.0)
    };
    let mut w = world(&[shelf, ball([0.0, 4.0, 0.0], 0.5, 1.0)]);
    run(&mut w, 240);
    let y = pos(&w, 1).y;
    // 棚の天面は y = 1.0 + 1.0 = 2.0、球の中心はそこから半径 0.5 上（2.5）で静止する。
    assert!(
        (y - 2.5).abs() < 0.03,
        "sphere center should rest at shelf top + r (2.5), got {y}"
    );
}

#[test]
fn external_edit_resets_and_resimulates() {
    let mut w = world(&[cube([0.0, 0.5, 0.0], 0.5, 1.0)]);
    run(&mut w, 120);
    assert!(is_sleeping(&w, 0));

    // Inspector POS 相当の外部編集: 位置を空中へ移す。
    w.sheet.world_transforms[0].position = [0.0, 5.0, 0.0];
    tick(&mut w);
    assert!(!is_sleeping(&w, 0), "external edit should wake the body");
    assert!(pos(&w, 0).y > 4.9, "body should start from the edited pose");

    run(&mut w, 300);
    let y = pos(&w, 0).y;
    assert!(
        (y - 0.5).abs() < 0.01,
        "body should fall back and rest, y={y}"
    );
}

#[test]
fn per_row_gravity_scale_zero_keeps_body_floating() {
    // s-789 の契約: 行ごとの gravity_scale = 0 は重力を受けない（従来値 1.0 と bit 一致の既定は別テストで担保）。
    let mut w = world(&[ball([0.0, 10.0, 0.0], 0.5, 1.0)]);
    w.sheet.gravity_scale[0] = 0.0;
    run(&mut w, 30);
    let y = pos(&w, 0).y;
    assert!(
        (y - 10.0).abs() < 1e-3,
        "gravity_scale=0 should float, y={y}"
    );
    assert!(w.solver.cols.v[0].length() < 1e-3);
}

#[test]
fn external_sleep_release_wakes_body() {
    let mut w = world(&[cube([0.0, 0.5, 0.0], 0.5, 1.0)]);
    run(&mut w, 120);
    assert!(is_sleeping(&w, 0));

    // 外部（Inspector 等）が SLEEPING ビットだけを解除した場合、次 tick で起床する。
    let mask = w.sheet.readiness[0];
    w.sheet.readiness[0] = mask.without_bits(ReadinessMask::SLEEPING);
    tick(&mut w);
    assert!(
        !is_sleeping(&w, 0),
        "external SLEEPING clear should wake the body"
    );
}

#[test]
fn non_finite_pose_is_evicted_without_panic() {
    let mut w = world(&[cube([f64::NAN, 1.0, 0.0], 0.5, 1.0)]);
    let before = w.sheet.world_transforms[0].position;
    run(&mut w, 10);
    assert!(
        w.solver.tracked.is_empty(),
        "non-finite row must not be tracked"
    );
    assert!(!w.solver.has_active_dynamic());
    let after = w.sheet.world_transforms[0].position;
    assert_eq!(before[1], after[1]);
}

#[test]
fn non_finite_gravity_falls_back_to_default() {
    let mut solver = AvbdRigidSolver::new();
    solver.set_gravity([f32::NAN, 0.0, 0.0]);
    assert_eq!(solver.gravity, Vec3::new(0.0, -9.81, 0.0));
    solver.set_gravity([0.0, -1.0, 0.0]);
    assert_eq!(solver.gravity, Vec3::new(0.0, -1.0, 0.0));
}

#[test]
fn no_dynamic_rows_is_a_noop() {
    let mut w = world(&[Body {
        dynamic: false,
        ..cube([0.0, 3.0, 0.0], 0.5, 0.0)
    }]);
    let before = w.sheet.world_transforms[0].position;
    run(&mut w, 30);
    assert!(!w.solver.has_active_dynamic());
    assert_eq!(before, w.sheet.world_transforms[0].position);
}

#[test]
fn simulation_is_bitwise_deterministic() {
    let scene = || {
        vec![
            cube([0.0, 0.5, 0.0], 0.5, 1.0),
            cube([0.2, 1.6, 0.0], 0.5, 1.0),
            ball([0.1, 4.0, 0.0], 0.5, 1.0),
        ]
    };
    let mut a = world(&scene());
    let mut b = world(&scene());
    run(&mut a, 120);
    run(&mut b, 120);
    for row in 0..3u32 {
        assert_eq!(
            a.sheet.world_transforms[row as usize].position,
            b.sheet.world_transforms[row as usize].position
        );
    }
}
