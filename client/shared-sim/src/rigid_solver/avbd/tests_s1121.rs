//! s-1121 単体テスト: BVH2 広域判定統合・エッジ-エッジ接触・高速体 CCD。

use std::collections::HashSet;

use glam::{Quat, Vec3};

use super::AvbdRigidSolver;
use crate::rigid_solver::RigidSolver;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask};

pub(super) const DT: f64 = 1.0 / 60.0;

#[derive(Clone, Copy)]
pub(super) struct Body {
    pos: [f64; 3],
    rot: [f32; 4],
    shape: ColliderShape,
    inv_mass: f64,
    pub(super) delta: [f32; 3],
}

fn body(pos: [f64; 3], shape: ColliderShape, inv_mass: f64) -> Body {
    Body {
        pos,
        rot: [0.0, 0.0, 0.0, 1.0],
        shape,
        inv_mass,
        delta: [0.0; 3],
    }
}

pub(super) fn box_body(pos: [f64; 3], half: [f32; 3], inv_mass: f64) -> Body {
    body(pos, ColliderShape::box_shape(half, [0.0; 3]), inv_mass)
}

pub(super) fn sphere_body(pos: [f64; 3], r: f32, inv_mass: f64) -> Body {
    body(pos, ColliderShape::sphere(r), inv_mass)
}

fn rotated(mut b: Body, axis: Vec3, angle: f32) -> Body {
    b.rot = Quat::from_axis_angle(axis.normalize(), angle).to_array();
    b
}

pub(super) struct World {
    pub(super) sheet: EpochSheet,
    pub(super) rows: HashSet<u32>,
    pub(super) solver: AvbdRigidSolver,
}

pub(super) fn make_world(bodies: &[Body]) -> World {
    let mut sheet = EpochSheet::with_capacity(bodies.len());
    let mut rows = HashSet::new();
    for b in bodies {
        let row = sheet.alloc_row().row_id;
        let i = row as usize;
        let mut bits =
            ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER;
        if b.inv_mass > 0.0 {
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

pub(super) fn step_tick(w: &mut World) {
    let tick_start = w.sheet.clone();
    w.solver.sync_from_sheet(&tick_start, &w.sheet, &w.rows, DT);
    w.solver.step(DT);
    w.solver.write_back_to_sheet(&mut w.sheet);
    w.solver.sync_sleeping_to_sheet(&mut w.sheet);
}

fn run_ticks(w: &mut World, n: usize) {
    for _ in 0..n {
        step_tick(w);
    }
}

fn rebuild_contacts(w: &mut World) {
    super::narrowphase::build_contacts(
        &mut w.solver.cols,
        &w.solver.tracked,
        &mut w.solver.bvh,
        &mut w.solver.overlap_buf,
        &mut w.solver.pair_buf,
        &mut w.solver.contacts,
        &w.solver.warm_prev,
        DT as f32,
    );
}

pub(super) fn body_pos(w: &World, row: u32) -> Vec3 {
    let p = w.sheet.world_transforms[row as usize].position;
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

pub(super) fn body_vel(w: &World, row: u32) -> Vec3 {
    w.solver.cols.v[row as usize]
}

fn is_sleeping(w: &World, row: u32) -> bool {
    w.sheet.readiness[row as usize].contains(ReadinessMask::SLEEPING)
}

#[test]
fn bvh2_broadphase_deterministic_order_zero_alloc_and_wake_contract() {
    // 定常 tick でのゼロアロケーション・決定論的ペア順序を確認する。
    let bodies = [
        box_body([0.0, 0.5, 0.0], [0.5, 0.5, 0.5], 1.0),
        box_body([0.0, 1.5, 0.0], [0.5, 0.5, 0.5], 1.0),
        box_body([1.05, 0.5, 0.0], [0.5, 0.5, 0.5], 1.0),
        sphere_body([1.05, 1.6, 0.0], 0.4, 1.0),
    ];
    let mut w1 = make_world(&bodies);
    let mut w2 = make_world(&bodies);

    // ウォームアップ（全ペアが定常接触に入り初回容量確保を済ませる）。
    for _ in 0..30 {
        step_tick(&mut w1);
        step_tick(&mut w2);
    }

    let bvh_caps_before = w1.solver.bvh.test_buffer_capacities();
    let overlap_cap_before = w1.solver.overlap_buf.capacity();
    let pair_cap_before = w1.solver.pair_buf.capacity();
    let step_pairs_cap_before = w1.solver.step_contact_pairs.capacity();

    for t in 0..30 {
        step_tick(&mut w1);
        step_tick(&mut w2);
        // 決定論的ペア順序: 常に非空・昇順 (a < b) かつ 2 ワールド間で完全一致。
        let pairs1 = &w1.solver.overlap_buf;
        let pairs2 = &w2.solver.overlap_buf;
        assert!(
            !pairs1.is_empty(),
            "tick {t}: expected at least one broadphase overlap pair"
        );
        assert_eq!(pairs1, pairs2, "tick {t}: broadphase pairs diverged");
        for win in pairs1.windows(2) {
            assert!(
                win[0] < win[1],
                "tick {t}: pairs not strictly sorted: {win:?}"
            );
        }
        for &(a, b) in pairs1 {
            assert!(a < b, "tick {t}: pair not normalized (a < b): ({a}, {b})");
        }
    }

    assert_eq!(
        w1.solver.bvh.test_buffer_capacities(),
        bvh_caps_before,
        "BVH2 resident buffers must not grow during steady-state ticks"
    );
    assert_eq!(
        w1.solver.overlap_buf.capacity(),
        overlap_cap_before,
        "overlap_buf must not grow during steady-state ticks"
    );
    assert_eq!(
        w1.solver.pair_buf.capacity(),
        pair_cap_before,
        "pair_buf must not grow during steady-state ticks"
    );
    assert_eq!(
        w1.solver.step_contact_pairs.capacity(),
        step_pairs_cap_before,
        "step_contact_pairs must not grow during steady-state ticks"
    );

    // スリープ起床規則 (`wake_if_moving`) の維持確認:
    // 静止してスリープした箱へ高速な球をぶつけると起床すること。
    let sleeper = box_body([0.0, 0.5, 0.0], [0.5, 0.5, 0.5], 1.0);
    let mut striker = sphere_body([-3.0, 0.5, 0.0], 0.35, 1.0);
    striker.delta = [0.0; 3];
    let mut wake_w = make_world(&[sleeper, striker]);
    run_ticks(&mut wake_w, 100);
    assert!(
        is_sleeping(&wake_w, 0),
        "target box should sleep before impact"
    );

    // 球を箱の近くへ移し、ソルバーの内部状態へ直接水平初速を与えて衝突させる。
    wake_w.sheet.world_transforms[1].position = [-1.1, 0.5, 0.0];
    wake_w.solver.cols.v[1] = Vec3::new(4.0, 0.0, 0.0);
    wake_w.solver.cols.sleeping[1] = false;
    wake_w.solver.cols.x[1] = Vec3::new(-1.1, 0.5, 0.0);
    wake_w.solver.cols.last_pos[1] = [-1.1, 0.5, 0.0];
    run_ticks(&mut wake_w, 20);
    assert!(
        !is_sleeping(&wake_w, 0),
        "sleeping box must wake when struck"
    );
    assert!(
        body_pos(&wake_w, 0).x > 0.01,
        "woken box should move, got x={}",
        body_pos(&wake_w, 0).x
    );
}

#[test]
fn bvh2_broadphase_dense_same_x_256_cluster_avoids_quadratic_blowup() {
    // 同 X 座標帯 (x = 0.0) に 256 剛体を 16x16 の YZ 格子（間隔 1.2 m、半幅 0.45 m）で密集配置。
    // 旧 X 軸 SAP では全 256 体の X 範囲が完全重複し 256*255/2 = 32,640 ペアを走査するが、
    // BVH2 では空間分割により局所ペアのみに抑えられる。
    let mut bodies = Vec::with_capacity(256);
    for iy in 0..16 {
        for iz in 0..16 {
            let y = 0.5 + iy as f64 * 1.2;
            let z = (iz as f64 - 7.5) * 1.2;
            bodies.push(box_body([0.0, y, z], [0.45, 0.45, 0.45], 1.0));
        }
    }
    let mut w = make_world(&bodies);
    for t in 0..5 {
        step_tick(&mut w);
        let pair_count = w.solver.overlap_buf.len();
        // 旧 SAP 相当の O(n^2) = 32,640 ペアに対して桁違いに少ないこと。
        assert!(
            pair_count < 1024,
            "tick {t}: BVH2 overlap pair count {pair_count} should avoid O(n^2) blowup"
        );
    }
    for row in 0..256u32 {
        let p = body_pos(&w, row);
        let v = body_vel(&w, row);
        assert!(p.is_finite(), "row {row}: non-finite pos={p:?}");
        assert!(v.is_finite(), "row {row}: non-finite vel={v:?}");
    }
}

#[test]
fn edge_edge_45deg_box_corner_and_cross_bar_contacts_do_not_penetrate() {
    // 1) 45 度ロールして十字に交差する細長い 2 箱（辺-辺軸 X×Z = Y が最良 SAT 分離軸となり、
    //    どちらの頂点も相手の内部に入らない純粋なエッジ-エッジ接触配置）。
    let static_bar = rotated(
        box_body([0.0, 1.0, 0.0], [1.5, 0.15, 0.15], 0.0),
        Vec3::X,
        std::f32::consts::FRAC_PI_4,
    );
    let dyn_bar = rotated(
        box_body([0.0, 1.6, 0.0], [0.15, 0.15, 1.5], 1.0),
        Vec3::Z,
        std::f32::consts::FRAC_PI_4,
    );
    let mut cross_w = make_world(&[static_bar, dyn_bar]);

    let mut saw_edge_feature = false;
    for t in 0..120 {
        step_tick(&mut cross_w);
        for c in &cross_w.solver.contacts {
            if c.feature >= 64 {
                saw_edge_feature = true;
            }
        }
        let p = body_pos(&cross_w, 1);
        let v = body_vel(&cross_w, 1);
        assert!(p.is_finite() && v.is_finite(), "tick {t}: non-finite state");
        // 45 度回転した断面半幅 0.15 の稜線高さは 0.15 * sqrt(2) ≈ 0.212 → 2 本合計で約 0.424。
        // 静的バー中心 y = 1.0 なので、貫通していなければ y > 1.25 を保つ。
        assert!(
            p.y > 1.25,
            "tick {t}: cross bar penetrated through static bar (y={})",
            p.y
        );
    }
    assert!(
        saw_edge_feature,
        "crossed 45-deg bars must generate SAT edge-edge contact (feature >= 64)"
    );

    // 2) 45 度傾いた 2 箱の角衝突・斜め回転接触（静的傾き箱の上へ動的傾き箱を落とす）。
    let base_tilted = rotated(
        box_body([0.0, 1.0, 0.0], [0.5, 0.5, 0.5], 0.0),
        Vec3::Z,
        std::f32::consts::FRAC_PI_4,
    );
    let top_tilted = rotated(
        box_body([0.08, 2.55, 0.0], [0.5, 0.5, 0.5], 1.0),
        Vec3::X,
        std::f32::consts::FRAC_PI_4,
    );
    let mut corner_w = make_world(&[base_tilted, top_tilted]);
    for t in 0..180 {
        step_tick(&mut corner_w);
        let p = body_pos(&corner_w, 1);
        let v = body_vel(&corner_w, 1);
        assert!(
            p.is_finite() && v.is_finite(),
            "tick {t}: tilted box became non-finite: p={p:?} v={v:?}"
        );
        assert!(
            v.length() < 30.0,
            "tick {t}: tilted corner collision diverged in energy: |v|={}",
            v.length()
        );
        // 静的箱中心 (0, 1, 0) の中核へ大きく貫通していないこと。
        assert!(
            (p - Vec3::new(0.0, 1.0, 0.0)).length() > 0.75,
            "tick {t}: tilted box penetrated into static box center: p={p:?}"
        );
    }
}

#[test]
fn broadphase_and_lbvh_fail_closed_on_half_nan_or_inverted_aabb() {
    use crate::spatial::{Aabb, FlatLbvh, SceneBounds};

    // 1) 前姿勢 x0 は有限・予測姿勢 x が NaN の片側非有限行が BVH2 登録から fail-closed 除外されること。
    let mut w = make_world(&[
        sphere_body([0.0, 1.0, 0.0], 0.5, 1.0),
        sphere_body([0.1, 1.0, 0.0], 0.5, 1.0),
    ]);
    let tick_start = w.sheet.clone();
    w.solver.sync_from_sheet(&tick_start, &w.sheet, &w.rows, DT);
    w.solver.cols.x0[0] = Vec3::new(0.0, 1.0, 0.0);
    w.solver.cols.x[0] = Vec3::new(0.0, 1.0, 0.0);
    w.solver.cols.x0[1] = Vec3::new(0.1, 1.0, 0.0);
    w.solver.cols.x[1] = Vec3::new(f32::NAN, 1.0, 0.0);
    rebuild_contacts(&mut w);
    assert_eq!(
        w.solver.bvh.leaf_count(),
        1,
        "half-NaN row must be excluded from BVH2"
    );
    assert!(
        w.solver.overlap_buf.is_empty(),
        "half-NaN row must not produce overlap pairs"
    );

    // 2) FlatLbvh::rebuild_from_aabbs が非有限・逆転 AABB を fail-closed 除外すること。
    let mut bvh = FlatLbvh::default();
    let mk = |min, max| Aabb { min, max };
    let entries = [
        (0u32, mk([-1.0; 3], [1.0; 3])),
        (1u32, mk([f32::NAN, 0.0, 0.0], [1.0; 3])),
        (2u32, mk([2.0, 0.0, 0.0], [1.0; 3])),
    ];
    bvh.rebuild_from_aabbs(entries, SceneBounds::default());
    assert_eq!(bvh.leaf_count(), 1, "only valid finite AABB should remain");
}

#[test]
fn edge_edge_normal_orientation_and_non_finite_quarantine() {
    let bar_low = rotated(
        box_body([0.0, 1.0, 0.0], [1.5, 0.15, 0.15], 0.0),
        Vec3::X,
        std::f32::consts::FRAC_PI_4,
    );
    let bar_high = rotated(
        box_body([0.0, 1.42, 0.0], [0.15, 0.15, 1.5], 1.0),
        Vec3::Z,
        std::f32::consts::FRAC_PI_4,
    );
    // 正順 (row 0 = 下, row 1 = 上 → +Y) と逆順 (row 0 = 上, row 1 = 下 → -Y) で法線向き統一を検証。
    for (bodies, sign_y) in [
        ([bar_low, bar_high], 1.0f32),
        ([bar_high, bar_low], -1.0f32),
    ] {
        let mut w = make_world(&bodies);
        step_tick(&mut w);
        let cs: Vec<_> = w
            .solver
            .contacts
            .iter()
            .filter(|c| c.a == 0 && c.b == 1)
            .collect();
        assert!(
            !cs.is_empty(),
            "expected edge-edge contact (sign_y={sign_y})"
        );
        for c in cs {
            assert!(
                c.feature >= 64 && c.n.is_finite(),
                "invalid edge contact: {c:?}"
            );
            assert!(
                c.n.y * sign_y > 0.9,
                "normal must point a->b (sign={sign_y}), got {:?}",
                c.n
            );
        }
    }
    // 非有限姿勢 (NaN) に対して fail-closed でエッジ接触が 0 件になること。
    let mut nan_w = make_world(&[bar_low, bar_high]);
    let start = nan_w.sheet.clone();
    nan_w
        .solver
        .sync_from_sheet(&start, &nan_w.sheet, &nan_w.rows, DT);
    nan_w.solver.cols.x[1] = Vec3::new(f32::NAN, 1.42, 0.0);
    rebuild_contacts(&mut nan_w);
    assert!(nan_w
        .solver
        .contacts
        .iter()
        .all(|c| !(c.a == 0 && c.b == 1)));
}
