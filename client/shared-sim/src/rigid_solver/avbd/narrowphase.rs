//! 接触生成（broadphase SAP・形状別ナローフェーズ・ウォームスタート）（s-790 Phase B）。
//!
//! Guarantees:
//! - 予測姿勢（`predict` 後）で接触を作る。接触の局所アンカーは予測姿勢基準で保持する。
//! - 1 ペアあたり最大 [`MAX_PAIR_CONTACTS`] 点。候補が多いときは最深点から始め、残りは既選択点から最も遠い点を選ぶ。
//! - 箱同士の面軸衝突は参照面の側面で入射面をクリップした接触点を出す（[`clip_face`]）。
//! - 接触キー `(a, b, feature)` で前 tick の双対変数を引き継ぐ（同一ペアの同一特徴点のみ）。
//! - 静止・スリープ体同士のペアは生成しない。覚醒体が速く動いて接触したとき、スリープ体を起こす。
//!
//! Non-guarantees:
//! - エッジ-エッジの厳密接触（辺軸が最良となる箱同士は頂点由来の点のみ）。
//! - 凹形状・連続衝突（高速体の貫通）。

#![forbid(unsafe_code)]

use std::collections::HashMap;

use glam::{Mat3, Quat, Vec3};

use super::solve::{tangent_basis, world_to_tangent};
use super::solver::{
    BODY_FRICTION, BODY_RESTITUTION, CONTACT_MARGIN, EDGE_AXIS_PENALTY, GROUND_FRICTION,
    GROUND_RESTITUTION, MAX_PAIR_CONTACTS, PENALTY_DECAY, PENALTY_GROWTH_SCALE, PENALTY_INIT_SCALE,
    PENALTY_MAX_SCALE, WAKE_SPEED, WARM_START_DECAY,
};
use super::state::{Columns, Shape};

/// 地面（静的・無限平面 `y = 0`）を表す仮想行。
pub(super) const GROUND: u32 = u32::MAX;

/// 接触キー `(a 行, b 行, feature)`。
pub(super) type ContactKey = (u32, u32, u32);

/// 前 tick の双対変数（ウォームスタート用）。
///
/// 接線力は接線基底に依存しない世界座標ベクトル `f_t = t1·λ1 + t2·λ2` で保持し、次 tick の基底へ
/// 射影し直す（法線の変化で基底の向きが切り替わると、旧基底の成分を別方向へ取り違えるため）。
#[derive(Clone, Copy, Debug)]
pub(super) struct WarmStart {
    pub lambda_n: f32,
    pub lambda_t: Vec3,
    pub k_n: f32,
    pub k_t: f32,
}

/// 接触 1 点（法線は `a` から `b` へ）。
///
/// 制約: `C_n = n·(p_b − p_a)`（分離が正）、`C_t = t·((p_b − p_a) − d0)`（摩擦の stick 基準）。
#[derive(Clone, Copy, Debug)]
pub(super) struct Contact {
    pub a: u32,
    pub b: u32,
    pub feature: u32,
    pub n: Vec3,
    /// 法線に直交する接線基底（生成時に一度だけ計算）。
    pub t: [Vec3; 2],
    /// `a` の局所アンカー（ボディ座標。地面のときは世界座標）。
    pub pa_local: Vec3,
    /// `b` の局所アンカー（ボディ座標）。
    pub pb_local: Vec3,
    /// 摩擦の基準ずれ（検出時の `p_b − p_a`）。
    pub d0: Vec3,
    /// ステップ開始時の既存の法線貫通 `min(0, n·d0)`（誤差安定化 α の基準）。
    /// 正の分離（投機的接触）は 0 とする。`α` による押し戻しバイアスを、まだ接触していない組に与えないため。
    pub c0_n: f32,
    pub mu: f32,
    pub restitution: f32,
    /// 検出時の接近速度 `n·(v_b − v_a)`（反発に使う）。
    pub closing: f32,
    /// 同一ペアの接触点数（反発インパルスの按分に使う）。
    pub pair_count: u32,
    pub lambda_n: f32,
    pub lambda_t: [f32; 2],
    /// 法線ペナルティ剛性。
    pub k_n: f32,
    /// 接線（摩擦）ペナルティ剛性。
    pub k_t: f32,
    pub k_max: f32,
    pub beta: f32,
}

/// 検出直後の候補点（ペアごとの上位選別に使う）。
#[derive(Clone, Copy, Debug)]
pub(super) struct Candidate {
    /// 法線の始点側の行（地面なら [`GROUND`]）。
    pub p: u32,
    /// 法線の終点側の行。
    pub q: u32,
    /// `p` から `q` への法線。
    pub n: Vec3,
    /// 世界座標の `p` 側接触点。
    pub pp: Vec3,
    /// 世界座標の `q` 側接触点。
    pub pq: Vec3,
    pub feature: u32,
    /// 符号付き分離距離（`n·(pq − pp)`）。小さいほど深い。
    pub sep: f32,
}

/// OBB のポーズ（中心・ローカル軸・半辺長）。
#[derive(Clone, Copy, Debug)]
struct BoxPose {
    c: Vec3,
    axes: [Vec3; 3],
    h: Vec3,
}

/// 追跡ボディから接触を作り直す（`contacts` は毎 tick 全置換）。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_contacts(
    cols: &mut Columns,
    tracked: &[u32],
    order: &mut Vec<u32>,
    pair_buf: &mut Vec<Candidate>,
    contacts: &mut Vec<Contact>,
    warm: &HashMap<ContactKey, WarmStart>,
    h: f32,
) {
    contacts.clear();
    let inv_h2 = 1.0 / (h * h);

    // 広域判定は step 開始姿勢と予測姿勢の両方を覆い、接触余白を足す（予測で離れたペアを落とさない）。
    for &row in tracked {
        let i = row as usize;
        let (mn0, mx0) = aabb_at(cols, i, cols.x0[i], cols.q0[i]);
        let (mn1, mx1) = aabb_at(cols, i, cols.x[i], cols.q[i]);
        let margin = Vec3::splat(CONTACT_MARGIN);
        cols.aabb_min[i] = mn0.min(mn1) - margin;
        cols.aabb_max[i] = mx0.max(mx1) + margin;
    }

    order.clear();
    order.extend_from_slice(tracked);
    order.sort_unstable_by(|&a, &b| {
        cols.aabb_min[a as usize]
            .x
            .total_cmp(&cols.aabb_min[b as usize].x)
    });

    for ii in 0..order.len() {
        let a = order[ii] as usize;
        for &row_b in &order[ii + 1..] {
            let b = row_b as usize;
            if cols.aabb_min[b].x > cols.aabb_max[a].x {
                break;
            }
            if cols.aabb_min[b].y > cols.aabb_max[a].y
                || cols.aabb_max[b].y < cols.aabb_min[a].y
                || cols.aabb_min[b].z > cols.aabb_max[a].z
                || cols.aabb_max[b].z < cols.aabb_min[a].z
            {
                continue;
            }
            wake_if_moving(cols, a, b);
            wake_if_moving(cols, b, a);
            if !(cols.is_awake(a) || cols.is_awake(b)) {
                continue;
            }
            pair_buf.clear();
            narrow_pair(cols, a, b, pair_buf);
            emit_pair(cols, pair_buf, contacts, warm, inv_h2);
        }
    }

    for &row in tracked {
        let i = row as usize;
        if !cols.is_awake(i) {
            continue;
        }
        pair_buf.clear();
        narrow_ground(cols, i, pair_buf);
        emit_pair(cols, pair_buf, contacts, warm, inv_h2);
    }
}

/// `mover` が速く動いていて `target` がスリープ中の動的体なら、`target` を起こす。
#[inline]
fn wake_if_moving(cols: &mut Columns, target: usize, mover: usize) {
    if cols.dynamic[target]
        && cols.sleeping[target]
        && (!cols.dynamic[mover] || cols.is_awake(mover))
        && (cols.v[mover].length() > WAKE_SPEED || cols.w[mover].length() > WAKE_SPEED)
    {
        cols.sleeping[target] = false;
        cols.sleep_timer[target] = 0.0;
    }
}

/// 候補のうち `keep` 点を選ぶ（先頭は最深点）。残りは既選択点から最も遠い点を順に選び、
/// 支持多角形が片側へ偏らないようにする（平行面で全候補の分離が等しいときも空間的に散らす）。
///
/// 前提: `buf` は分離の昇順に並んでいる。`keep <= buf.len()`。同一ペアの候補は法線 `n` を共有する。
/// 距離は法線方向の成分を除いた接触面上で測る（法線方向のずれで散らばりが歪まないように）。
fn spread_select(buf: &mut [Candidate], keep: usize) {
    let n = buf[0].n;
    let mid = |c: &Candidate| 0.5 * (c.pp + c.pq);
    let plane_d2 = |a: Vec3, b: Vec3| {
        let d = a - b;
        let along = d.dot(n);
        d.length_squared() - along * along
    };
    for k in 1..keep {
        let mut best = k;
        let mut best_d = -1.0f32;
        for i in k..buf.len() {
            let pi = mid(&buf[i]);
            let d = (0..k)
                .map(|j| plane_d2(pi, mid(&buf[j])))
                .fold(f32::INFINITY, f32::min);
            if d > best_d {
                best_d = d;
                best = i;
            }
        }
        buf.swap(k, best);
    }
}

/// 候補を符号付き距離の深い順に上位 [`MAX_PAIR_CONTACTS`] 点まで採用し、接触へ変換する。
/// 候補が上限を超えるときは [`spread_select`] で空間的に散らして選ぶ。
fn emit_pair(
    cols: &Columns,
    pair_buf: &mut Vec<Candidate>,
    contacts: &mut Vec<Contact>,
    warm: &HashMap<ContactKey, WarmStart>,
    inv_h2: f32,
) {
    if pair_buf.is_empty() {
        return;
    }
    pair_buf.sort_unstable_by(|x, y| x.sep.total_cmp(&y.sep));
    if pair_buf.len() > MAX_PAIR_CONTACTS {
        spread_select(pair_buf, MAX_PAIR_CONTACTS);
        pair_buf.truncate(MAX_PAIR_CONTACTS);
    }
    let count = pair_buf.len() as u32;
    for cand in pair_buf.iter() {
        contacts.push(make_contact(cols, cand, count, inv_h2, warm));
    }
}

/// 候補 → 接触（行の小さい方を `a` に揃え、局所アンカー・初期双対・ペナルティを決める）。
fn make_contact(
    cols: &Columns,
    cand: &Candidate,
    pair_count: u32,
    inv_h2: f32,
    warm: &HashMap<ContactKey, WarmStart>,
) -> Contact {
    let keep_order = cand.p == GROUND || (cand.q != GROUND && cand.p < cand.q);
    let (a, b, n, pa, pb) = if keep_order {
        (cand.p, cand.q, cand.n, cand.pp, cand.pq)
    } else {
        (cand.q, cand.p, -cand.n, cand.pq, cand.pp)
    };

    // 局所アンカーは予測姿勢基準。摩擦の基準（d0）は step 開始姿勢（x0, q0）で取り、
    // 予測からの接線変位を stick 制約の対象にする（予測姿勢で基準を取ると摩擦が効かない）。
    let pb_local = local_point(cols, b, pb);
    let pb_start = start_point(cols, b, pb_local);
    let (pa_local, pa_start) = if a == GROUND {
        // 地面の接点は step 開始時の接点の真下に固定する（法線成分は y のみで決まる）。
        let fixed = Vec3::new(pb_start.x, 0.0, pb_start.z);
        (fixed, fixed)
    } else {
        let local = local_point(cols, a, pa);
        (local, start_point(cols, a, local))
    };
    let closing = n.dot(vel_of(cols, b) - vel_of(cols, a));

    // 有効質量（覚醒動的体の最大）でペナルティを正規化する。
    // 最小質量に合わせると高質量比（重い箱が軽い箱の上に乗る場合）で重い側の慣性 M/h² に対して
    // ペナルティが不足し、偏心配置で初期沈み込みによる転倒が起きるため。
    // 軽い側の 6×6 ブロック降下は陰的解法であり、k が大きくても SPD を保って安定する。
    let mut m_eff = 0.0_f32;
    for row in [a, b] {
        if row != GROUND && cols.is_awake(row as usize) {
            m_eff = m_eff.max(1.0 / cols.inv_mass[row as usize]);
        }
    }
    if !(m_eff > 0.0 && m_eff.is_finite()) {
        m_eff = 1.0;
    }
    let scale = m_eff * inv_h2;
    let k0 = PENALTY_INIT_SCALE * scale;
    let k_max = PENALTY_MAX_SCALE * scale;
    let beta = PENALTY_GROWTH_SCALE * scale;

    // 接線基底は法線から決まるため、前 tick の接線力は世界座標から今の基底へ射影し直す。
    let t = {
        let (t1, t2) = tangent_basis(n);
        [t1, t2]
    };
    let key = (a, b, cand.feature);
    let (lambda_n, lambda_t, k_n, k_t) = match warm.get(&key) {
        Some(w) => {
            let lt = world_to_tangent(w.lambda_t, t).map(|v| v * WARM_START_DECAY);
            (
                w.lambda_n * WARM_START_DECAY,
                lt,
                (w.k_n * PENALTY_DECAY).clamp(k0, k_max),
                (w.k_t * PENALTY_DECAY).clamp(k0, k_max),
            )
        }
        None => (0.0, [0.0, 0.0], k0, k0),
    };

    Contact {
        a,
        b,
        feature: cand.feature,
        n,
        t,
        pa_local,
        pb_local,
        d0: pb_start - pa_start,
        c0_n: n.dot(pb_start - pa_start).min(0.0),
        mu: 0.5 * (friction_of(a) + friction_of(b)),
        restitution: 0.5 * (restitution_of(a) + restitution_of(b)),
        closing,
        pair_count,
        lambda_n,
        lambda_t,
        k_n,
        k_t,
        k_max,
        beta,
    }
}

#[inline]
fn friction_of(row: u32) -> f32 {
    if row == GROUND {
        GROUND_FRICTION
    } else {
        BODY_FRICTION
    }
}

#[inline]
fn restitution_of(row: u32) -> f32 {
    if row == GROUND {
        GROUND_RESTITUTION
    } else {
        BODY_RESTITUTION
    }
}

#[inline]
fn vel_of(cols: &Columns, row: u32) -> Vec3 {
    if row == GROUND {
        Vec3::ZERO
    } else {
        cols.v[row as usize]
    }
}

/// 世界座標の点を行のボディ座標へ変換する（地面は世界座標のまま）。
#[inline]
fn local_point(cols: &Columns, row: u32, p: Vec3) -> Vec3 {
    if row == GROUND {
        p
    } else {
        let i = row as usize;
        cols.q[i].conjugate() * (p - cols.x[i])
    }
}

/// ボディ座標の局所点を step 開始姿勢で世界座標へ（地面は恒等）。
#[inline]
fn start_point(cols: &Columns, row: u32, local: Vec3) -> Vec3 {
    if row == GROUND {
        local
    } else {
        let i = row as usize;
        cols.x0[i] + cols.q0[i] * local
    }
}

/// 行 `i` を姿勢 `(x, q)` に置いたときの AABB。
fn aabb_at(cols: &Columns, i: usize, x: Vec3, q: Quat) -> (Vec3, Vec3) {
    match cols.shape[i] {
        Shape::Sphere { r } => (x - Vec3::splat(r), x + Vec3::splat(r)),
        Shape::Box { h } => {
            let m = Mat3::from_quat(q);
            let ext = m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z;
            (x - ext, x + ext)
        }
    }
}

fn box_pose(cols: &Columns, i: usize) -> Option<BoxPose> {
    match cols.shape[i] {
        Shape::Box { h } => {
            let m = Mat3::from_quat(cols.q[i]);
            Some(BoxPose {
                c: cols.x[i],
                axes: [m.x_axis, m.y_axis, m.z_axis],
                h,
            })
        }
        Shape::Sphere { .. } => None,
    }
}

/// OBB のコーナー（`idx` の下位 3 ビットが各軸の符号）。
#[inline]
fn corner(pose: &BoxPose, idx: u32) -> Vec3 {
    let sx = if idx & 1 == 0 { -1.0 } else { 1.0 };
    let sy = if idx & 2 == 0 { -1.0 } else { 1.0 };
    let sz = if idx & 4 == 0 { -1.0 } else { 1.0 };
    pose.c
        + pose.axes[0] * (sx * pose.h.x)
        + pose.axes[1] * (sy * pose.h.y)
        + pose.axes[2] * (sz * pose.h.z)
}

/// ペア（`a`, `b`）の形状組み合わせに応じて候補を積む。
fn narrow_pair(cols: &Columns, a: usize, b: usize, out: &mut Vec<Candidate>) {
    match (cols.shape[a], cols.shape[b]) {
        (Shape::Sphere { r: ra }, Shape::Sphere { r: rb }) => {
            sphere_sphere(cols, a, ra, b, rb, out);
        }
        (Shape::Sphere { .. }, Shape::Box { .. }) => sphere_box(cols, b, a, out),
        (Shape::Box { .. }, Shape::Sphere { .. }) => sphere_box(cols, a, b, out),
        (Shape::Box { .. }, Shape::Box { .. }) => box_box(cols, a, b, out),
    }
}

/// 地面（上面 `y = 0`）との候補を積む。
fn narrow_ground(cols: &Columns, i: usize, out: &mut Vec<Candidate>) {
    let c = cols.x[i];
    match cols.shape[i] {
        Shape::Sphere { r } => {
            let sep = c.y - r;
            if sep <= CONTACT_MARGIN {
                out.push(Candidate {
                    p: GROUND,
                    q: i as u32,
                    n: Vec3::Y,
                    pp: Vec3::new(c.x, 0.0, c.z),
                    pq: c - Vec3::Y * r,
                    feature: 0,
                    sep,
                });
            }
        }
        Shape::Box { .. } => {
            let Some(pose) = box_pose(cols, i) else {
                return;
            };
            for idx in 0..8u32 {
                let v = corner(&pose, idx);
                if v.y <= CONTACT_MARGIN {
                    out.push(Candidate {
                        p: GROUND,
                        q: i as u32,
                        n: Vec3::Y,
                        pp: Vec3::new(v.x, 0.0, v.z),
                        pq: v,
                        feature: idx,
                        sep: v.y,
                    });
                }
            }
        }
    }
}

/// 面クリップで使う入射面の頂点数の上限（凸多角形を 4 側面で切ると最大 8 頂点）。
const CLIP_CAP: usize = 8;
/// 面クリップの側面交点に割り当てる feature の基準番号（隅 id `0..16` と衝突しない）。
const CLIP_ID_BASE: u32 = 16;

/// 球 `a`（半径 `ra`）と球 `b`（半径 `rb`）。法線は `a` → `b`。
fn sphere_sphere(cols: &Columns, a: usize, ra: f32, b: usize, rb: f32, out: &mut Vec<Candidate>) {
    let d = cols.x[b] - cols.x[a];
    let dist = d.length();
    let sep = dist - (ra + rb);
    if sep > CONTACT_MARGIN {
        return;
    }
    let n = if dist > 1e-9 { d / dist } else { Vec3::Y };
    out.push(Candidate {
        p: a as u32,
        q: b as u32,
        n,
        pp: cols.x[a] + n * ra,
        pq: cols.x[b] - n * rb,
        feature: 0,
        sep,
    });
}

/// OBB `box_row` と球 `sph_row`。法線は箱 → 球。
fn sphere_box(cols: &Columns, box_row: usize, sph_row: usize, out: &mut Vec<Candidate>) {
    let Some(pose) = box_pose(cols, box_row) else {
        return;
    };
    let Shape::Sphere { r } = cols.shape[sph_row] else {
        return;
    };
    let cs = cols.x[sph_row];
    let d = cs - pose.c;
    let u = Vec3::new(
        d.dot(pose.axes[0]),
        d.dot(pose.axes[1]),
        d.dot(pose.axes[2]),
    );
    let hv = pose.h.to_array();
    let uv = u.to_array();
    let q_local = Vec3::new(
        uv[0].clamp(-hv[0], hv[0]),
        uv[1].clamp(-hv[1], hv[1]),
        uv[2].clamp(-hv[2], hv[2]),
    );

    let outside = (u - q_local).length_squared() > 1e-12;
    let (n, p_box, sep) = if outside {
        let q_world =
            pose.c + pose.axes[0] * q_local.x + pose.axes[1] * q_local.y + pose.axes[2] * q_local.z;
        let dv = cs - q_world;
        let dist = dv.length();
        let sep = dist - r;
        if sep > CONTACT_MARGIN {
            return;
        }
        (dv / dist, q_world, sep)
    } else {
        // 球中心が箱の内部: 最も浅い面（最小貫通）の外向き法線を使う。
        let mut best = (f32::INFINITY, 0usize, 1.0f32);
        for i in 0..3 {
            let dd = hv[i] - uv[i].abs();
            if dd < best.0 {
                best = (dd, i, uv[i].signum());
            }
        }
        let (dd, axis, sign) = best;
        let n = pose.axes[axis] * sign;
        (n, cs + n * dd, -r - dd)
    };
    let p_sph = cs - n * r;
    out.push(Candidate {
        p: box_row as u32,
        q: sph_row as u32,
        n,
        pp: p_box,
        pq: p_sph,
        feature: 0,
        sep,
    });
}

/// 2 つの OBB。分離軸（SAT 15 軸）で法線と軸の種類を決める。
///
/// - 面軸（`0..3` は `a` の面、`3..6` は `b` の面）: 参照面へ入射面を側面クリップした接触点を作る（[`clip_face`]）。
/// - 辺軸（`6..15`）: 従来どおり両側の貫通頂点から接触点を作る（辺-辺の厳密解ではない）。
fn box_box(cols: &Columns, a: usize, b: usize, out: &mut Vec<Candidate>) {
    let (Some(pa), Some(pb)) = (box_pose(cols, a), box_pose(cols, b)) else {
        return;
    };
    let Some((n_ab, axis_kind)) = sat_normal(&pa, &pb) else {
        return;
    };
    let (a_row, b_row) = (a as u32, b as u32);
    match axis_kind {
        0..=2 => clip_face(&pa, &pb, n_ab, a_row, b_row, out),
        3..=5 => clip_face(&pb, &pa, -n_ab, b_row, a_row, out),
        _ => {
            // 頂点の feature は「どちらの箱の頂点か」で 8 ずらし、両側の特徴を分ける。
            let base_b = if b_row < a_row { 0 } else { 8 };
            let base_a = if a_row < b_row { 0 } else { 8 };
            box_vertices(&pa, &pb, n_ab, a_row, b_row, base_b, out);
            box_vertices(&pb, &pa, -n_ab, b_row, a_row, base_a, out);
        }
    }
}

/// 面軸の衝突。`recv` の面（外向き法線 `n`）を参照面とし、`pen` の入射面（最も反平行な面）を
/// 参照面の側面 4 枚でクリップする。残った点のうち参照面より内側（分離 ≤ 余白）のものを接触点にする。
///
/// feature（ウォームスタートの同一性キー）:
/// - 入射側の隅は `pen` の物理隅。下位行の箱は `0..8`、上位行の箱は `8..16`（[`box_vertices`] と同じ規約）。
/// - 側面クリップの交点は [`CLIP_ID_BASE`] 以降。参照側・参照面軸・側面・入退出（出口 / 入口）で一意に決める。
///
/// 側面は `CONTACT_MARGIN` だけ外側へ取る（面の縁の浮動小数点ノイズで点が割れるのを防ぐため）。
fn clip_face(
    recv: &BoxPose,
    pen: &BoxPose,
    n: Vec3,
    recv_row: u32,
    pen_row: u32,
    out: &mut Vec<Candidate>,
) {
    // 参照面の位置（外向き法線 `n` 方向の支持値）。
    let d_face = recv.c.dot(n)
        + recv.h.x * recv.axes[0].dot(n).abs()
        + recv.h.y * recv.axes[1].dot(n).abs()
        + recv.h.z * recv.axes[2].dot(n).abs();
    // 参照面に最も平行な recv 軸が面軸。残り 2 軸が側面の法線になる。
    let j_ref = most_aligned_axis(recv, n);
    // 入射面: `pen` のうち、面法線が `-n` に最も近い面（`-n` 側を向く）。
    let m_inc = most_aligned_axis(pen, n);
    let s_inc = if pen.axes[m_inc].dot(n) > 0.0 {
        -1.0
    } else {
        1.0
    };
    let (p_inc, q_inc) = other_axes(m_inc);
    let face_center = pen.c + pen.axes[m_inc] * (s_inc * pen.h[m_inc]);

    // 入射面の 4 隅（循環順）。隅 id は pen の隅ビット（軸 0/1/2 の正側）と箱の行規約から決める。
    let pen_base = if pen_row < recv_row { 0 } else { 8 };
    let bit = |axis: usize, positive: bool| -> u32 {
        if positive {
            1 << axis
        } else {
            0
        }
    };
    let face_bits = bit(m_inc, s_inc > 0.0);
    let mut poly = [(Vec3::ZERO, 0u32); CLIP_CAP];
    let mut len = 0;
    for (sp, sq) in [(1.0f32, 1.0f32), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
        let v = face_center
            + pen.axes[p_inc] * (sp * pen.h[p_inc])
            + pen.axes[q_inc] * (sq * pen.h[q_inc]);
        let id = pen_base + (face_bits | bit(p_inc, sp > 0.0) | bit(q_inc, sq > 0.0));
        poly[len] = (v, id);
        len += 1;
    }

    // 交点 id の鍵: 参照側（recv が上位行なら 1）× 参照面軸 × 側面 2 組（各 2 面）。
    let side = u32::from(recv_row > pen_row);
    let face_key = (side * 3 + j_ref as u32) * 4;
    let (i1, i2) = other_axes(j_ref);
    let planes = [(recv.axes[i1], recv.h[i1]), (recv.axes[i2], recv.h[i2])];
    let mut scratch = [(Vec3::ZERO, 0u32); CLIP_CAP];
    for (k, &(u, h)) in planes.iter().enumerate() {
        let mid = recv.c.dot(u);
        let half = h + CONTACT_MARGIN;
        let key_pos = face_key + 2 * k as u32;
        // u·x ≤ mid + half
        let l1 = clip_half(&poly[..len], u, mid + half, key_pos, &mut scratch);
        poly[..l1].copy_from_slice(&scratch[..l1]);
        len = l1;
        // -u·x ≤ -mid + half
        let l2 = clip_half(&poly[..len], -u, -mid + half, key_pos + 1, &mut scratch);
        poly[..l2].copy_from_slice(&scratch[..l2]);
        len = l2;
    }

    for &(v, id) in &poly[..len] {
        let sep = n.dot(v) - d_face;
        // 非有限の分離（NaN・無限大）は接触に含めない（fail-closed）。
        if !sep.is_finite() || sep > CONTACT_MARGIN {
            continue;
        }
        out.push(Candidate {
            p: recv_row,
            q: pen_row,
            n,
            pp: v - n * sep,
            pq: v,
            feature: id,
            sep,
        });
    }
}

/// 凸多角形の Sutherland–Hodgman 片側クリップ（`n·x ≤ d` を残す）。
///
/// 交点の id は `CLIP_ID_BASE + 2·key + hit`（`hit`: 内→外の出口は 0、外→内の入口は 1）。
/// 頂点数が 3 未満（線分・点へ縮退）のときは辺を作らず、残る頂点だけを返す（同一点の重複を作らない）。
/// 出力は `CLIP_CAP` を超えない。
fn clip_half(
    src: &[(Vec3, u32)],
    n: Vec3,
    d: f32,
    key: u32,
    dst: &mut [(Vec3, u32); CLIP_CAP],
) -> usize {
    let mut len = 0usize;
    let push = |dst: &mut [(Vec3, u32); CLIP_CAP], len: &mut usize, item: (Vec3, u32)| {
        if *len < CLIP_CAP {
            dst[*len] = item;
            *len += 1;
        }
    };
    // 辺の数: 3 頂点以上は多角形（全辺）、2 頂点は線分（辺は 1 本だけ。戻りの辺で交点を二重に作らない）、
    // 1 頂点以下は辺なし。
    let edges = match src.len() {
        0 | 1 => 0,
        2 => 1,
        k => k,
    };
    for i in 0..src.len() {
        let (cur, id_c) = src[i];
        let dc = n.dot(cur) - d;
        if dc <= 0.0 {
            push(dst, &mut len, (cur, id_c));
        }
        if i >= edges {
            continue;
        }
        let (nxt, _) = src[(i + 1) % src.len()];
        let dn = n.dot(nxt) - d;
        if (dc < 0.0 && dn > 0.0) || (dc > 0.0 && dn < 0.0) {
            let t = dc / (dc - dn);
            let hit = if dc < 0.0 { 0 } else { 1 };
            push(
                dst,
                &mut len,
                (cur + (nxt - cur) * t, CLIP_ID_BASE + key * 2 + hit),
            );
        }
    }
    len
}

/// 箱 `b` の軸（`0..3`）のうち、ベクトル `n` に最も平行な軸の index。
#[inline]
fn most_aligned_axis(b: &BoxPose, n: Vec3) -> usize {
    let mut best = 0;
    let mut best_dot = -1.0f32;
    for (i, axis) in b.axes.iter().enumerate() {
        let d = axis.dot(n).abs();
        if d > best_dot {
            best_dot = d;
            best = i;
        }
    }
    best
}

/// 軸 `i`（0..3）以外の 2 軸の index。
#[inline]
fn other_axes(i: usize) -> (usize, usize) {
    match i {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// SAT（15 軸）。分離していれば `None`、重なっていれば `a` → `b` の法線と、最良軸の番号（`0..15`）を返す。
fn sat_normal(pa: &BoxPose, pb: &BoxPose) -> Option<(Vec3, usize)> {
    let d = pb.c - pa.c;
    let mut axes = [Vec3::ZERO; 15];
    axes[..3].copy_from_slice(&pa.axes);
    axes[3..6].copy_from_slice(&pb.axes);
    for i in 0..3 {
        for j in 0..3 {
            // 縮退（ほぼ平行な辺）は正規化前の外積長で判定する。正規化すると微小外積がノイズ方向になる。
            let cross = pa.axes[i].cross(pb.axes[j]);
            axes[6 + 3 * i + j] = if cross.length_squared() < 1e-12 {
                Vec3::ZERO
            } else {
                cross.normalize()
            };
        }
    }

    let mut best = f32::INFINITY;
    let mut best_n = None;
    for (k, &axis) in axes.iter().enumerate() {
        // `best_n` と同時に最良軸の番号を保持する（面軸 / 辺軸の判定に使う）。
        if axis.length_squared() < 1e-12 {
            continue;
        }
        let ra = pa.h.x * pa.axes[0].dot(axis).abs()
            + pa.h.y * pa.axes[1].dot(axis).abs()
            + pa.h.z * pa.axes[2].dot(axis).abs();
        let rb = pb.h.x * pb.axes[0].dot(axis).abs()
            + pb.h.y * pb.axes[1].dot(axis).abs()
            + pb.h.z * pb.axes[2].dot(axis).abs();
        let dist = d.dot(axis);
        let overlap = ra + rb - dist.abs();
        if overlap < -CONTACT_MARGIN {
            return None;
        }
        let score = if k >= 6 {
            overlap + EDGE_AXIS_PENALTY
        } else {
            overlap
        };
        if score < best {
            best = score;
            best_n = Some((if dist >= 0.0 { axis } else { -axis }, k));
        }
    }
    best_n
}

/// `pen` の頂点のうち `recv` の内部にあるものを、`recv` の面（法線 `n`）上の点と組にする。
fn box_vertices(
    recv: &BoxPose,
    pen: &BoxPose,
    n: Vec3,
    recv_row: u32,
    pen_row: u32,
    base: u32,
    out: &mut Vec<Candidate>,
) {
    let top = recv.c.dot(n)
        + recv.h.x * recv.axes[0].dot(n).abs()
        + recv.h.y * recv.axes[1].dot(n).abs()
        + recv.h.z * recv.axes[2].dot(n).abs();
    let hr = recv.h.to_array();
    for idx in 0..8u32 {
        let v = corner(pen, idx);
        let depth = top - v.dot(n);
        if depth < -CONTACT_MARGIN {
            continue;
        }
        let rel = v - recv.c;
        let inside = (0..3).all(|i| rel.dot(recv.axes[i]).abs() <= hr[i] + CONTACT_MARGIN);
        if !inside {
            continue;
        }
        out.push(Candidate {
            p: recv_row,
            q: pen_row,
            n,
            pp: v + n * depth,
            pq: v,
            feature: base + idx,
            sep: -depth,
        });
    }
}
