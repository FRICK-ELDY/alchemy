//! AVBD の反復計算: 接触評価・6×6 ブロック降下・双対更新・事後の反発とスリープ（s-790 Phase B）。
//!
//! 定式化（要約）:
//! - 法線: 拡張ラグランジュ（不等式 `C_n ≥ 0`）。力 `f_n = min(0, λ_n + k·C_n)`、`λ_n ← f_n`。
//! - 接線: stick 基準のペナルティ `C_t`、力 `f_t = clamp(λ_t + k·C_t, ±μ·|λ_n|)`。
//! - ボディごと: 慣性（`m/h²`・`I_w/h²`）＋接触のヤコビアン積で 6×6 の `H Δu = −g` を解き、
//!   位置・姿勢を更新する（ガウス・ザイデル順）。
//!
//! Guarantees: 6×6 の Cholesky が失敗した（非正定値・非有限）ボディは、その反復の更新を捨てる。
//! Non-guarantees: 収束の厳密性（反復回数は固定）。反発は位置解の後の速度インパルスで近似する。

#![forbid(unsafe_code)]

use glam::{Mat3, Quat, Vec3};

use super::narrowphase::{Contact, GROUND};
use super::solver::{
    LAMBDA_EPS, MAX_STEP_DISP, MAX_STEP_ROT, RESTITUTION_MIN_SPEED, SLEEP_ANGULAR_SPEED,
    SLEEP_LINEAR_SPEED, SLEEP_TIME,
};
use super::state::Columns;

/// 接触 1 点の評価結果（現在姿勢）。
pub(super) struct Eval {
    /// 法線方向の分離 `n·(p_b − p_a)`。
    pub c_n: f32,
    /// 接線方向の stick 基準ずれ。
    pub c_t: [f32; 2],
    /// 接線基底 `[t1, t2]`。
    pub t: [Vec3; 2],
    /// `a` の重心からの世界オフセット。
    pub ra: Vec3,
    /// `b` の重心からの世界オフセット。
    pub rb: Vec3,
}

/// 単位四元数の回転ベクトル（最短弧）。`w < 0` の反対半球は符号反転し、角度を `[0, π]` に収める。
/// `glam` の `to_scaled_axis` は符号を揃えないため、差分の回転角が `2π` 近くへ飛ぶのを防ぐ。
/// `pub(super)` で solver の角速度導出からも共用する。
#[inline]
pub(super) fn rotvec(q: Quat) -> Vec3 {
    let q = if q.w < 0.0 { -q } else { q };
    q.to_scaled_axis()
}

/// 法線 `n` に直交する 2 本の接線を決定的に作る（接触生成時に一度だけ計算して保持する）。
#[inline]
pub(super) fn tangent_basis(n: Vec3) -> (Vec3, Vec3) {
    let helper = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let t1 = n.cross(helper).normalize_or_zero();
    let t2 = n.cross(t1);
    (t1, t2)
}

/// 行 `row` の局所点を世界座標へ（地面は恒等、戻り値は `(世界点, 重心からのオフセット)`）。
#[inline]
fn world_point(cols: &Columns, row: u32, local: Vec3) -> (Vec3, Vec3) {
    if row == GROUND {
        return (local, Vec3::ZERO);
    }
    let i = row as usize;
    let r = cols.q[i] * local;
    (cols.x[i] + r, r)
}

/// 現在姿勢で接触 `c` を評価する。
#[inline]
pub(super) fn eval(c: &Contact, cols: &Columns) -> Eval {
    let (pa, ra) = world_point(cols, c.a, c.pa_local);
    let (pb, rb) = world_point(cols, c.b, c.pb_local);
    let d = pb - pa;
    let dd = d - c.d0;
    Eval {
        c_n: c.n.dot(d),
        c_t: [c.t[0].dot(dd), c.t[1].dot(dd)],
        t: c.t,
        ra,
        rb,
    }
}

/// 方向 `dir`（`a`→`b`）の拘束について、行 `is_a` 側のヤコビアン（並進・回転）を返す。
#[inline]
fn side(dir: Vec3, r: Vec3, is_a: bool) -> (Vec3, Vec3) {
    let s = if is_a { -1.0 } else { 1.0 };
    (dir * s, r.cross(dir) * s)
}

#[inline]
fn jac(lin: Vec3, ang: Vec3) -> [f32; 6] {
    [lin.x, lin.y, lin.z, ang.x, ang.y, ang.z]
}

/// `g += f·J`、`H += k·J Jᵀ`（`k == 0` なら H は更新しない）。
#[inline]
fn add_row(g: &mut [f32; 6], hm: &mut [[f32; 6]; 6], j: &[f32; 6], f: f32, k: f32) {
    for (gp, jp) in g.iter_mut().zip(j.iter()) {
        *gp += f * jp;
    }
    if k != 0.0 {
        for (hrow, jp) in hm.iter_mut().zip(j.iter()) {
            for (cell, jq) in hrow.iter_mut().zip(j.iter()) {
                *cell += k * jp * jq;
            }
        }
    }
}

/// 対称正定値 6×6 の `A x = b` を Cholesky（微小正則化付き）で解く。失敗は `None`。
pub(super) fn solve6(mut a: [[f32; 6]; 6], b: [f32; 6]) -> Option<[f32; 6]> {
    let scale = (0..6).map(|i| a[i][i].abs()).fold(0.0f32, f32::max);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let reg = scale * 1e-6;
    for (i, row) in a.iter_mut().enumerate() {
        row[i] += reg;
    }

    let mut l = [[0.0f32; 6]; 6];
    for i in 0..6 {
        for j in 0..=i {
            let dot: f32 = (0..j).map(|k| l[i][k] * l[j][k]).sum();
            let s = a[i][j] - dot;
            if i == j {
                if s.is_nan() || s <= 0.0 || !s.is_finite() {
                    return None;
                }
                l[i][i] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }

    let mut y = [0.0f32; 6];
    for i in 0..6 {
        let mut s = b[i];
        for k in 0..i {
            s -= l[i][k] * y[k];
        }
        y[i] = s / l[i][i];
    }

    let mut x = [0.0f32; 6];
    for i in (0..6).rev() {
        let mut s = y[i];
        for k in (i + 1)..6 {
            s -= l[k][i] * x[k];
        }
        x[i] = s / l[i][i];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// 覚醒ボディ `row` の 6×6 ブロック降下（1 回）。`adj` はそのボディに関係する接触の添字。
pub(super) fn solve_body(
    cols: &mut Columns,
    contacts: &[Contact],
    adj: &[u32],
    row: usize,
    h: f32,
) {
    let inv_h2 = 1.0 / (h * h);
    let m = 1.0 / cols.inv_mass[row];
    let rot = Mat3::from_quat(cols.q[row]);
    let inertia_w = rot * Mat3::from_diagonal(cols.inertia[row]) * rot.transpose();

    // 慣性項: 並進 (m/h²)(x − x̃)、回転 (I_w/h²)·rotvec(q̃ q⁻¹) の勾配。
    let e_t = (cols.x[row] - cols.x_target[row]) * (m * inv_h2);
    let err = rotvec(cols.q_target[row] * cols.q[row].conjugate());
    let e_r = -(inertia_w * err) * inv_h2;

    let mut g = [0.0f32; 6];
    g[..3].copy_from_slice(&e_t.to_array());
    g[3..].copy_from_slice(&e_r.to_array());

    let mut hm = [[0.0f32; 6]; 6];
    for (p, hrow) in hm.iter_mut().enumerate().take(3) {
        hrow[p] = m * inv_h2;
    }
    for (p, hrow) in hm.iter_mut().enumerate().skip(3) {
        for (q, cell) in hrow.iter_mut().enumerate().skip(3) {
            *cell = inertia_w.col(q - 3)[p - 3] * inv_h2;
        }
    }

    for &ci in adj {
        let c = &contacts[ci as usize];
        let ev = eval(c, cols);
        let is_a = c.a == row as u32;
        let r = if is_a { ev.ra } else { ev.rb };

        let (lin, ang) = side(c.n, r, is_a);
        let jn = jac(lin, ang);
        let fr = c.lambda_n + c.k * ev.c_n;
        add_row(
            &mut g,
            &mut hm,
            &jn,
            fr.min(0.0),
            if fr < 0.0 { c.k } else { 0.0 },
        );

        // 摩擦上限は双対 λ_n（ウォームスタート）から取る。新規接触の初回 tick は上限 0 になる。
        // 反復内の `fr` や step 開始時の法線力推定（`k0·sep`）を基準にすると、落下中の大きな予測侵入で
        // 摩擦が暴れて箱の積層・傾き起立テストが発散したため採らない（実験で確認）。
        let bound = c.mu * (-c.lambda_n).max(0.0);
        for t in 0..2 {
            let (lin, ang) = side(ev.t[t], r, is_a);
            let jt = jac(lin, ang);
            let ft = c.lambda_t[t] + c.k * ev.c_t[t];
            add_row(
                &mut g,
                &mut hm,
                &jt,
                ft.clamp(-bound, bound),
                if ft.abs() < bound { c.k } else { 0.0 },
            );
        }
    }

    let rhs: [f32; 6] = std::array::from_fn(|i| -g[i]);
    if let Some(dx) = solve6(hm, rhs) {
        // 1 反復の並進・回転更新を制限し、線形化（r + dr × r）の破綻による速度・角速度爆発を防ぐ。
        let mut dp = Vec3::new(dx[0], dx[1], dx[2]);
        let dp_len = dp.length();
        if dp_len > MAX_STEP_DISP {
            dp *= MAX_STEP_DISP / dp_len;
        }
        cols.x[row] += dp;
        let mut dr = Vec3::new(dx[3], dx[4], dx[5]);
        let dr_len = dr.length();
        if dr_len > MAX_STEP_ROT {
            dr *= MAX_STEP_ROT / dr_len;
        }
        cols.q[row] = (Quat::from_scaled_axis(dr) * cols.q[row]).normalize();
    }
}

/// 双対変数（λ）とペナルティ `k` の更新（ステップごとに 1 回、反復の外で呼ぶ）。
/// 反復ごとに更新すると λ がウィンドアップして積み重ねが発散するため、この順序を採る（実験で確認）。
pub(super) fn dual_update(contacts: &mut [Contact], cols: &Columns) {
    for c in contacts.iter_mut() {
        let ev = eval(c, cols);
        let ln = (c.lambda_n + c.k * ev.c_n).min(0.0);
        c.lambda_n = ln;
        let bound = c.mu * (-ln);
        for (t, lam) in c.lambda_t.iter_mut().enumerate() {
            *lam = (*lam + c.k * ev.c_t[t]).clamp(-bound, bound);
        }
        if ev.c_n < 0.0 {
            c.k = (c.k + c.beta * (-ev.c_n)).min(c.k_max);
        }
    }
}

#[inline]
fn eff_inv(cols: &Columns, row: u32) -> f32 {
    if row == GROUND || !cols.is_awake(row as usize) {
        0.0
    } else {
        cols.inv_mass[row as usize]
    }
}

/// 反発: 力が効いた接触で、閾値以上の接近速度を `e·|接近速度|` の離反速度へ置き換える（並進のみ近似）。
/// 同一ペアの接触点数で按分し、点数倍の過剰な反発を防ぐ。
pub(super) fn apply_restitution(cols: &mut Columns, contacts: &[Contact]) {
    for c in contacts {
        if c.closing >= -RESTITUTION_MIN_SPEED || c.lambda_n >= -LAMBDA_EPS {
            continue;
        }
        let inv_a = eff_inv(cols, c.a);
        let inv_b = eff_inv(cols, c.b);
        let w_sum = inv_a + inv_b;
        if w_sum <= 0.0 {
            continue;
        }
        let va = if c.a == GROUND {
            Vec3::ZERO
        } else {
            cols.v[c.a as usize]
        };
        let vb = if c.b == GROUND {
            Vec3::ZERO
        } else {
            cols.v[c.b as usize]
        };
        let u = c.n.dot(vb - va);
        let target = -c.restitution * c.closing;
        // 同一ペアの接触点数で按分する近似。按分を外して完全反発にすると、箱の積層・傾き起立テストが
        // 不安定化したため（実験で確認）。反発は設計上の近似として非保証に明記する。
        let p = (target - u) / w_sum / c.pair_count.max(1) as f32;
        if !p.is_finite() || p <= 0.0 {
            continue;
        }
        if inv_a > 0.0 {
            cols.v[c.a as usize] -= c.n * (inv_a * p);
        }
        if inv_b > 0.0 {
            cols.v[c.b as usize] += c.n * (inv_b * p);
        }
    }
}

/// 静止が [`SLEEP_TIME`] 秒続いた覚醒体をスリープにする（速度は 0 に固定）。
pub(super) fn update_sleep(cols: &mut Columns, rows: &[u32], h: f32) {
    for &row in rows {
        let i = row as usize;
        let still =
            cols.v[i].length() < SLEEP_LINEAR_SPEED && cols.w[i].length() < SLEEP_ANGULAR_SPEED;
        cols.sleep_timer[i] = if still { cols.sleep_timer[i] + h } else { 0.0 };
        if cols.sleep_timer[i] >= SLEEP_TIME {
            cols.sleeping[i] = true;
            cols.v[i] = Vec3::ZERO;
            cols.w[i] = Vec3::ZERO;
            cols.sleep_timer[i] = 0.0;
        }
    }
}
