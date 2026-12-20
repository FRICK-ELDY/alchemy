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
        shape: ColliderShape::sphere(r),
        inv_mass,
        dynamic: inv_mass > 0.0,
        delta: [0.0; 3],
    }
}

fn cube(pos: [f64; 3], h: f32, inv_mass: f64) -> Body {
    Body {
        pos,
        rot: [0.0, 0.0, 0.0, 1.0],
        shape: ColliderShape::box_shape([h, h, h], [0.0, 0.0, 0.0]),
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
        // オフセンター衝突ペア（row 2, 3）と球（row 4）も有限値で吹き飛ばない。
        for row in 2..=4u32 {
            let p = pos(&w, row);
            assert!(p.is_finite(), "gy={gy}: row {row} non-finite pos={p:?}");
            assert!(
                p.y > 0.3 && p.y < 6.0 && p.x.abs() < 15.0,
                "gy={gy}: row {row} exploded out of range, pos={p:?}"
            );
        }
        // 偏心箱 3（重心は箱 2 の支持域内、x 方向に 0.45 ずれ）は直立したまま箱 2 の上に支持される。
        // 双対を反復ごとに更新し、質量正規化したペナルティで支持を維持するため（s-799 #801 の計測）。
        let p3 = pos(&w, 3);
        let up = w.solver.cols.q[3] * glam::Vec3::Y;
        assert!(
            (p3.y - 1.5).abs() < 0.05,
            "gy={gy}: off-center box should rest on the lower box near y=1.5, got {p3:?}"
        );
        assert!(
            up.y > 0.99,
            "gy={gy}: off-center box must stay upright (up_y={}), got {p3:?}",
            up.y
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

/// 箱 `0`・`1` の間の接触（`a = 0`, `b = 1`）を返す。
fn box_pair_contacts(w: &World) -> Vec<super::narrowphase::Contact> {
    w.solver
        .contacts
        .iter()
        .filter(|c| c.a == 0 && c.b == 1)
        .copied()
        .collect()
}

#[test]
fn offset_box_face_contact_clips_to_overlap_corners() {
    // 下箱（中心 y=0.5、半辺 0.5）の上面に、x 方向へ 0.3 ずれた箱（底面 x ∈ [−0.2, 0.8]）を 1 cm 貫通させる。
    // 面クリップ後の重なりは x ∈ [−0.2, 0.5]・z ∈ [−0.5, 0.5] の矩形で、接触は 4 点になる。
    let mut w = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        cube([0.3, 1.49, 0.0], 0.5, 1.0),
    ]);
    w.solver.set_gravity([0.0, 0.0, 0.0]);
    tick(&mut w);
    let pair = box_pair_contacts(&w);
    assert_eq!(
        pair.len(),
        4,
        "clipped overlap rectangle should yield 4 contacts"
    );
    for c in &pair {
        assert!(
            (c.c0_n + 0.01).abs() < 1e-3,
            "penetration should be 1 cm, got c0_n={}",
            c.c0_n
        );
    }
    // 箱 1 の局所 x（= 世界 x − 0.3）は −0.5（隅）と約 0.2（側面 x=0.5 の交点。余白 5 mm 込みで 0.205）になる。
    let xs: Vec<f32> = pair.iter().map(|c| c.pb_local.x).collect();
    let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
    let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!((min_x + 0.5).abs() < 0.01, "min local x={min_x}");
    assert!((max_x - 0.2).abs() < 0.01, "max local x={max_x}");
    // feature（ウォームスタートの同一性キー）は接触点ごとに一意であること。
    let unique: HashSet<u32> = pair.iter().map(|c| c.feature).collect();
    assert_eq!(
        unique.len(),
        pair.len(),
        "features must be unique: {pair:?}"
    );
}

#[test]
fn box_pair_beyond_contact_margin_has_no_contacts() {
    // 上箱の底面を 8 mm 離す（接触余白 5 mm を超える）。両箱の広域 AABB はそれぞれ余白 5 mm を足すため
    // 合計 10 mm（2 × CONTACT_MARGIN）までは広域判定を通る。ここでは狭域判定（`sat_normal` の余白）で棄却される。
    // 1 cm を超える離間は広域判定で弾かれ、狭域には届かない。
    let mut w = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        cube([0.0, 1.508, 0.0], 0.5, 1.0),
    ]);
    w.solver.set_gravity([0.0, 0.0, 0.0]);
    tick(&mut w);
    assert!(box_pair_contacts(&w).is_empty());
}

#[test]
fn yawed_box_on_box_uses_clipped_face_contacts_within_cap() {
    // 45° 回転した箱（底面は菱形）が下箱の上面に 1 cm 貫通している。
    // 面クリップの交点は八角形になるが、ペアあたりの上限（4 点）で切られる。
    let mut w = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        tilted(
            cube([0.0, 1.49, 0.0], 0.5, 1.0),
            [0.0, 1.0, 0.0],
            std::f32::consts::FRAC_PI_4,
        ),
    ]);
    w.solver.set_gravity([0.0, 0.0, 0.0]);
    tick(&mut w);
    let pair = box_pair_contacts(&w);
    assert_eq!(pair.len(), super::solver::MAX_PAIR_CONTACTS);
    // 4 点は支持多角形が片側へ偏らないよう、中心（x=0, z=0）を挟んで散らばる。
    let pts: Vec<Vec3> = pair
        .iter()
        .map(|c| w.solver.cols.x0[1] + w.solver.cols.q0[1] * c.pb_local)
        .collect();
    assert!(
        pts.iter().any(|p| p.x > 0.1)
            && pts.iter().any(|p| p.x < -0.1)
            && pts.iter().any(|p| p.z > 0.1)
            && pts.iter().any(|p| p.z < -0.1),
        "contacts should surround the center, got {pts:?}"
    );
    let unique: HashSet<u32> = pair.iter().map(|c| c.feature).collect();
    assert_eq!(
        unique.len(),
        pair.len(),
        "features must be unique: {pair:?}"
    );
    for c in &pair {
        assert!(
            (c.c0_n + 0.01).abs() < 1e-3,
            "penetration should be 1 cm, got c0_n={}",
            c.c0_n
        );
    }
}

#[test]
fn multi_tier_staircase_and_twisted_stacks_stay_upright() {
    // s-801: 多段の階段積み（重心が下段の支持域内に収まる配置）とねじり積みが直立・支持されること。
    // 1) 4 段・各段 +0.20 ずらし（上 3 段の合成重心 x = 0.40 <= 0.50）
    let mut w4 = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        cube([0.20, 1.5, 0.0], 0.5, 1.0),
        cube([0.40, 2.5, 0.0], 0.5, 1.0),
        cube([0.60, 3.5, 0.0], 0.5, 1.0),
    ]);
    run(&mut w4, 300);
    for r in 0..4u32 {
        let p = pos(&w4, r);
        let up = up_axis(&w4, r);
        assert!(
            (p.y - (0.5 + r as f32)).abs() < 0.05 && up.y > 0.99,
            "4-tier stairs row {r}: pos={p:?}, up_y={}",
            up.y
        );
    }

    // 2) 5 段・各段 +0.15 ずらし（上 4 段の合成重心 x = 0.375 <= 0.50）
    let mut w5 = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        cube([0.15, 1.5, 0.0], 0.5, 1.0),
        cube([0.30, 2.5, 0.0], 0.5, 1.0),
        cube([0.45, 3.5, 0.0], 0.5, 1.0),
        cube([0.60, 4.5, 0.0], 0.5, 1.0),
    ]);
    run(&mut w5, 300);
    for r in 0..5u32 {
        let p = pos(&w5, r);
        let up = up_axis(&w5, r);
        assert!(
            (p.y - (0.5 + r as f32)).abs() < 0.05 && up.y > 0.99,
            "5-tier stairs row {r}: pos={p:?}, up_y={}",
            up.y
        );
    }

    // 3) 4 段・各段 15° ずつヨー回転したねじり積み
    let mut wt = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        tilted(
            cube([0.0, 1.5, 0.0], 0.5, 1.0),
            [0.0, 1.0, 0.0],
            15.0_f32.to_radians(),
        ),
        tilted(
            cube([0.0, 2.5, 0.0], 0.5, 1.0),
            [0.0, 1.0, 0.0],
            30.0_f32.to_radians(),
        ),
        tilted(
            cube([0.0, 3.5, 0.0], 0.5, 1.0),
            [0.0, 1.0, 0.0],
            45.0_f32.to_radians(),
        ),
    ]);
    run(&mut wt, 300);
    for r in 0..4u32 {
        let p = pos(&wt, r);
        let up = up_axis(&wt, r);
        assert!(
            (p.y - (0.5 + r as f32)).abs() < 0.05 && up.y > 0.99,
            "4-tier twist row {r}: pos={p:?}, up_y={}",
            up.y
        );
    }
}

#[test]
fn overhanging_box_beyond_support_tips_and_settles_on_ground() {
    // s-801: 重心が下箱の支持域（x <= 0.5）の外に出る配置は、吹き飛ばずに倒れて地面へ静止すること。
    for dx in [0.55_f64, 0.65, 0.80] {
        let mut w = world(&[
            cube([0.0, 0.5, 0.0], 0.5, 1.0),
            cube([dx, 1.505, 0.0], 0.5, 1.0),
        ]);
        run(&mut w, 240);
        let p0 = pos(&w, 0);
        let p1 = pos(&w, 1);
        let up1 = up_axis(&w, 1);
        let v1 = w.solver.cols.v[1].length();
        assert!(
            p0.x.abs() < 0.05 && (p0.y - 0.5).abs() < 0.05,
            "dx={dx}: lower box should stay put, got {p0:?}"
        );
        assert!(
            (p1.y - 0.5).abs() < 0.05 && p1.x > 0.9 && p1.x < 3.0,
            "dx={dx}: upper box should tip onto ground near +x, got {p1:?}"
        );
        assert!(
            up1.y.abs() < 0.05 && v1 < 0.05,
            "dx={dx}: upper box should settle flat on its side, up_y={}, v={v1}",
            up1.y
        );
    }
}

#[test]
fn offset_box_supports_high_mass_ratio_and_fast_drop() {
    // s-801: 最大質量正規化（m_eff = max(m_a, m_b)）により、偏心 0.35 で質量比 50:1 の重い箱も直立・支持される。
    let mut wh = world(&[
        cube([0.0, 0.5, 0.0], 0.5, 1.0),
        cube([0.35, 1.5, 0.0], 0.5, 1.0 / 50.0),
    ]);
    run(&mut wh, 300);
    let p0 = pos(&wh, 0);
    let p1 = pos(&wh, 1);
    let up1 = up_axis(&wh, 1);
    assert!(
        p0.x.abs() < 0.05 && (p0.y - 0.5).abs() < 0.05,
        "50:1 lower box drifted: {p0:?}"
    );
    assert!(
        (p1.y - 1.5).abs() < 0.05 && up1.y > 0.99,
        "50:1 offset upper box should stay upright, pos={p1:?}, up_y={}",
        up1.y
    );

    // 高速落下（vy = -8 m/s）で偏心 0.35 着地しても吹き飛ばず直立・支持される。
    let mut top = cube([0.35, 1.65, 0.0], 0.5, 1.0);
    top.delta = [0.0, -8.0 * DT as f32, 0.0];
    let mut wf = world(&[cube([0.0, 0.5, 0.0], 0.5, 1.0), top]);
    run(&mut wf, 240);
    let pf0 = pos(&wf, 0);
    let pf = pos(&wf, 1);
    let upf = up_axis(&wf, 1);
    assert!(
        pf0.x.abs() < 0.05 && (pf0.y - 0.5).abs() < 0.05,
        "fast-drop lower box drifted: {pf0:?}"
    );
    assert!(
        (pf.x - 0.35).abs() < 0.1 && (pf.y - 1.5).abs() < 0.05 && upf.y > 0.99,
        "fast-drop offset box should stay upright, pos={pf:?}, up_y={}",
        upf.y
    );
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

#[test]
fn first_contact_tick_applies_tangential_friction() {
    // s-799 Phase 1: ウォームスタートの無い新規接触 1 tick 目から摩擦が立ち上がること。
    // 1) 滑り領域（高初速・着地）
    let mut sliding = cube([0.0, 0.5, 0.0], 0.5, 1.0);
    sliding.delta = [2.0 * DT as f32, -0.5 * DT as f32, 0.0];
    let mut w = world(&[sliding]);
    tick(&mut w);
    assert!(
        !w.solver.contacts.is_empty(),
        "cube should establish ground contact on tick 0"
    );
    let vx_after = w.solver.cols.v[0].x;
    assert!(
        vx_after < 1.9,
        "first contact tick must decelerate tangential velocity (was 2.0, got {vx_after})"
    );

    // 2) stick 領域（低初速・球 1 点接触）: 反復内双対により、1 tick 目の接触点滑りが初速の 2% 未満になること
    //    （計測では約 0.04%。旧ステップ末尾双対の純ペナルティ相当は約 22%）。
    let mut stick_ball = ball([0.0, 0.5, 0.0], 0.5, 1.0);
    stick_ball.delta = [0.05 * DT as f32, 0.0, 0.0];
    let mut ws = world(&[stick_ball]);
    tick(&mut ws);
    let slip_after = ws.solver.cols.v[0].x + ws.solver.cols.w[0].z * 0.5;
    assert!(
        slip_after.abs() < 0.001,
        "stick-regime first tick should leave < 2% contact slip (was 0.05, got {slip_after}, vx={}, wz={})",
        ws.solver.cols.v[0].x,
        ws.solver.cols.w[0].z
    );
}

#[test]
fn oblique_sphere_impact_gains_spin_on_first_contact_tick() {
    // s-799 Phase 1: 空中から斜め落下した球が、地面に初めて接触した 1 tick 目でスピンを得ること。
    // tick 0 は空中（非接触・無回転）、tick 1 で地面に衝突する初期高さに置く。
    let mut s = ball([0.0, 0.58, 0.0], 0.5, 1.0);
    s.delta = [3.0 * DT as f32, -3.0 * DT as f32, 0.0];
    let mut w = world(&[s]);

    let mut impact_tick = None;
    for t in 0..10 {
        tick(&mut w);
        if !w.solver.contacts.is_empty() {
            impact_tick = Some(t);
            break;
        }
        assert!(
            w.solver.cols.w[0].length() < 1e-6,
            "airborne sphere should not spin before impact (tick {t})"
        );
    }
    let t = impact_tick.expect("sphere should impact ground within 10 ticks");
    assert!(
        t >= 1,
        "sphere should spend at least 1 tick airborne before impact"
    );
    let vx = w.solver.cols.v[0].x;
    let wz = w.solver.cols.w[0].z;
    assert!(
        wz < -1.0,
        "first contact tick ({t}) must impart forward rolling spin (wz < -1.0), got wz={wz}, vx={vx}"
    );
    assert!(
        vx < 2.8,
        "first contact tick ({t}) must decelerate tangential velocity, got vx={vx}, wz={wz}"
    );
}

#[test]
fn friction_cone_is_isotropic_between_axis_and_diagonal() {
    // s-799 Phase 1: 2D 等方クーロン円錐により、0° と 45° の滑走減速・移動距離が一致すること。
    let speed = 6.0_f32;
    let diag = speed * std::f32::consts::FRAC_1_SQRT_2;

    let mut s_axis = ball([0.0, 0.5, 0.0], 0.5, 1.0);
    s_axis.delta = [speed * DT as f32, 0.0, 0.0];
    let mut w_axis = world(&[s_axis]);

    let mut s_diag = ball([0.0, 0.5, 0.0], 0.5, 1.0);
    s_diag.delta = [diag * DT as f32, 0.0, diag * DT as f32];
    let mut w_diag = world(&[s_diag]);

    // 1 tick 目（滑り領域）と 20 tick 後の両方で等方性を確認する。
    tick(&mut w_axis);
    tick(&mut w_diag);
    let v1_axis = Vec3::new(w_axis.solver.cols.v[0].x, 0.0, w_axis.solver.cols.v[0].z).length();
    let v1_diag = Vec3::new(w_diag.solver.cols.v[0].x, 0.0, w_diag.solver.cols.v[0].z).length();
    assert!(
        (v1_axis - v1_diag).abs() < 1e-3,
        "tick 0 friction must be isotropic: axis={v1_axis}, diag={v1_diag}"
    );

    run(&mut w_axis, 19);
    run(&mut w_diag, 19);
    let p_axis = Vec3::new(pos(&w_axis, 0).x, 0.0, pos(&w_axis, 0).z).length();
    let p_diag = Vec3::new(pos(&w_diag, 0).x, 0.0, pos(&w_diag, 0).z).length();
    assert!(
        (p_axis - p_diag).abs() < 1e-3,
        "20-tick travel must be isotropic: axis={p_axis}, diag={p_diag}"
    );
}

#[test]
fn feature_transition_preserves_friction_without_zero_drop() {
    // s-799 Phase 1: 既存の接地 feature から別 tick で完全に新しい feature 群へ切り替わった直後でも、
    // `solve_body` 自身がその tick のうちに接線速度を減速させること（旧実装は λ_n = 0 で減速 0 になる）。
    let mut b = tilted(cube([0.0, 0.9, 0.0], 0.5, 1.0), [0.0, 0.0, 1.0], 0.55);
    b.delta = [4.0 * DT as f32, -3.0 * DT as f32, 0.0];
    let mut w = world(&[b]);

    let mut prev_features: HashSet<u32> = HashSet::new();
    let mut seen_features: HashSet<u32> = HashSet::new();
    let mut transition_checked = false;
    for t in 0..120 {
        let vx_before = w.solver.cols.v.first().map_or(4.0, |v| v.x);
        tick(&mut w);
        let vx_after = w.solver.cols.v[0].x;
        let curr_features: HashSet<u32> = w
            .solver
            .contacts
            .iter()
            .filter(|c| c.lambda_n < -1e-4)
            .map(|c| c.feature)
            .collect();
        // すでに別 feature で接地した履歴があり、この tick の有効接触がすべて前 tick に無かった
        // （ウォームスタートが存在しない）新規 feature のみで構成されている瞬間を検証する。
        let all_unwarmed_new = !curr_features.is_empty()
            && !seen_features.is_empty()
            && curr_features.iter().all(|f| !prev_features.contains(f))
            && curr_features.iter().any(|f| !seen_features.contains(f));
        if all_unwarmed_new && vx_before > 0.2 {
            let dvx = vx_before - vx_after;
            assert!(
                dvx > 1e-2,
                "tick {t}: unwarmed new-feature contact failed to decelerate in solve_body (vx_before={vx_before}, vx_after={vx_after}, curr={curr_features:?})"
            );
            transition_checked = true;
            break;
        }
        seen_features.extend(curr_features.iter().copied());
        prev_features = curr_features;
    }
    assert!(
        transition_checked,
        "rolling tilted box should hit a tick with only unwarmed new corner features (seen={seen_features:?})"
    );
}

#[test]
fn high_speed_oblique_impact_stays_finite_and_bounded() {
    // s-799 Phase 1: 高速斜め衝突する傾いた箱・球が発散せず地面上に収まること。
    let mut b = tilted(cube([0.0, 3.0, 0.0], 0.5, 1.0), [0.0, 0.0, 1.0], 0.5);
    b.delta = [10.0 * DT as f32, -8.0 * DT as f32, 5.0 * DT as f32];
    let mut s = ball([5.0, 3.0, 0.0], 0.5, 1.0);
    s.delta = [-10.0 * DT as f32, -10.0 * DT as f32, -6.0 * DT as f32];
    let mut w = world(&[b, s]);

    for t in 0..240 {
        tick(&mut w);
        for row in 0..2u32 {
            let p = pos(&w, row);
            assert!(p.is_finite(), "tick {t} row {row} non-finite pos={p:?}");
            assert!(
                p.y > 0.2 && p.y < 10.0 && p.x.abs() < 60.0 && p.z.abs() < 60.0,
                "tick {t} row {row} exploded out of range: pos={p:?}"
            );
        }
    }
    assert!(
        pos(&w, 0).y < 0.7 && pos(&w, 1).y < 0.7,
        "both bodies should settle near ground, box_y={}, sphere_y={}",
        pos(&w, 0).y,
        pos(&w, 1).y
    );
}

#[test]
fn project_friction_cone_handles_bounds_and_non_finite_inputs() {
    use super::solve::project_friction_cone;

    // 非正・非有限の bound および非有限の ft は fail-closed で 0・非 stick。
    assert_eq!(
        project_friction_cone([1.0, 0.0], 0.0),
        ([0.0, 0.0], 0.0, false)
    );
    assert_eq!(
        project_friction_cone([1.0, 0.0], -2.0),
        ([0.0, 0.0], 0.0, false)
    );
    assert_eq!(
        project_friction_cone([1.0, 0.0], f32::NAN),
        ([0.0, 0.0], 0.0, false)
    );
    assert_eq!(
        project_friction_cone([1.0, 0.0], f32::INFINITY),
        ([0.0, 0.0], 0.0, false)
    );
    assert_eq!(
        project_friction_cone([f32::NAN, 0.0], 5.0),
        ([0.0, 0.0], 0.0, false)
    );
    assert_eq!(
        project_friction_cone([f32::INFINITY, 0.0], 5.0),
        ([0.0, 0.0], 0.0, false)
    );

    // 厳密内側（stick = true）と境界上（stick = false）。
    assert_eq!(
        project_friction_cone([3.0, 3.9], 5.0),
        ([3.0, 3.9], 1.0, true)
    );
    assert_eq!(
        project_friction_cone([3.0, 4.0], 5.0),
        ([3.0, 4.0], 1.0, false)
    );

    // 外側は 2D 円錐へ射影され、scale = bound / norm。
    let (f, scale, stick) = project_friction_cone([6.0, 8.0], 5.0);
    assert!(!stick);
    assert!((scale - 0.5).abs() < 1e-6);
    assert!((f[0] - 3.0).abs() < 1e-6 && (f[1] - 4.0).abs() < 1e-6);

    // 二乗がアンダーフローする極小値でも hypot フォールバックで正しくクランプされる。
    let (f_tiny, scale_tiny, stick_tiny) = project_friction_cone([1e-20, 0.0], 1e-25);
    assert!(!stick_tiny);
    assert!((scale_tiny - 1e-5).abs() < 1e-7);
    assert!((f_tiny[0] - 1e-25).abs() < 1e-30);
}

#[test]
fn kt_only_grows_while_sticking_and_decays_while_sliding() {
    use super::solver::{PENALTY_DECAY, PENALTY_INIT_SCALE};

    // 1) 高速滑走中は stick にならず k_t が k0 のまま成長しないこと（k_n とは独立）。
    let mut fast = ball([0.0, 0.5, 0.0], 0.5, 1.0);
    fast.delta = [8.0 * DT as f32, 0.0, 0.0];
    let mut wf = world(&[fast]);
    let k0 = PENALTY_INIT_SCALE / ((DT as f32) * (DT as f32));
    for t in 0..5 {
        tick(&mut wf);
        let c = wf.solver.contacts.first().expect("ground contact");
        assert!(
            (c.k_t - k0).abs() < 1e-2,
            "tick {t}: sliding contact must not grow k_t (k0={k0}, k_t={}, k_n={})",
            c.k_t,
            c.k_n
        );
    }

    // 2) stick 中に育った k_t は、次 tick の滑り移行で PENALTY_DECAY に従って減衰すること。
    let mut slow = ball([0.0, 0.5, 0.0], 0.5, 1.0);
    slow.delta = [0.05 * DT as f32, 0.0, 0.0];
    let mut ws = world(&[slow]);
    tick(&mut ws);
    let kt_grown = ws.solver.contacts.first().expect("ground contact").k_t;
    assert!(
        kt_grown > k0,
        "sticking contact should grow k_t above k0 (k0={k0}, kt_grown={kt_grown})"
    );
    // 強制的に高速滑り速度を与えて次 tick を回すと、stick 外のため k_t は成長せず γ 減衰する。
    ws.solver.cols.v[0].x = 8.0;
    tick(&mut ws);
    let kt_decayed = ws.solver.contacts.first().expect("ground contact").k_t;
    let expected = (kt_grown * PENALTY_DECAY).max(k0);
    assert!(
        (kt_decayed - expected).abs() < 1e-1,
        "sliding tick should decay warm k_t by PENALTY_DECAY (expected={expected}, got={kt_decayed})"
    );
}

#[test]
fn tangent_warm_start_reprojection_preserves_world_force() {
    // s-799 Phase 2: 法線が変わって接線基底が切り替わっても、前 tick の接線力は世界座標で保存され、
    // 新しい基底の成分として同じ力を表すこと（旧基底の成分をそのまま使うと別方向の力になる）。
    use super::solve::{tangent_to_world, world_to_tangent};

    let n1 = Vec3::new(0.2, 1.0, 0.1).normalize();
    let n2 = Vec3::new(0.95, 0.1, 0.05).normalize();
    let (a1, b1) = super::solve::tangent_basis(n1);
    let (a2, b2) = super::solve::tangent_basis(n2);
    let (t1, t2) = ([a1, b1], [a2, b2]);

    let lt = [0.7_f32, -0.4];
    let world = tangent_to_world(lt, t1);
    let local2 = world_to_tangent(world, t2);
    let back = tangent_to_world(local2, t2);

    // 期待値: 世界力を新しい法線の接平面へ射影したもの。
    let expected = world - n2 * n2.dot(world);
    assert!(
        (back - expected).length() < 1e-5,
        "reprojected tangent force must equal the world force projected onto the new plane: back={back:?}, expected={expected:?}"
    );
    let naive = tangent_to_world(lt, t2);
    assert!(
        (naive - back).length() > 0.1,
        "test must exercise a basis switch: naive reuse should differ (naive={naive:?}, back={back:?})"
    );
}

#[test]
fn s883_offset_box_collider_rests_at_shifted_ground_height() {
    // Box with half_extents [0.5, 0.5, 0.5] and local offset [0.0, -0.5, 0.0]:
    // bottom face is at `body.y - 1.0`, so resting on ground y = 0 settles at `body.y ~= 1.0`.
    let body = Body {
        pos: [0.0, 1.6, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        shape: ColliderShape::box_shape([0.5, 0.5, 0.5], [0.0, -0.5, 0.0]),
        inv_mass: 1.0,
        dynamic: true,
        delta: [0.0; 3],
    };
    let mut ws = world(&[body]);
    for _ in 0..180 {
        tick(&mut ws);
    }
    let y = ws.sheet.world_transforms[0].position[1];
    assert!(
        (y - 1.0).abs() < 0.03,
        "offset BoxCollider must settle at y ~= 1.0 (not 0.5), got y={y}"
    );

    // Rotated 180 deg around +X flips local offset (0, -0.5, 0) to world (0, +0.5, 0):
    // bottom face is now at `body.y + 0.5 - 0.5 = body.y`, so body rests at `body.y ~= 0.0`.
    let q_flip = Quat::from_rotation_x(std::f32::consts::PI);
    let flipped = Body {
        pos: [0.0, 0.6, 0.0],
        rot: [q_flip.x, q_flip.y, q_flip.z, q_flip.w],
        shape: ColliderShape::box_shape([0.5, 0.5, 0.5], [0.0, -0.5, 0.0]),
        inv_mass: 1.0,
        dynamic: true,
        delta: [0.0; 3],
    };
    let mut ws_flip = world(&[flipped]);
    for _ in 0..180 {
        tick(&mut ws_flip);
    }
    let y_flip = ws_flip.sheet.world_transforms[0].position[1];
    assert!(
        y_flip.abs() < 0.03,
        "180-deg rotated offset BoxCollider must settle at y ~= 0.0, got y={y_flip}"
    );
}
