//! AVBD の反復計算: 接触評価・6×6 ブロック降下・双対更新・事後の反発とスリープ（s-790 Phase B）。
//!
//! 定式化（要約）:
//! - 法線: 拡張ラグランジュ（不等式 `C_n ≥ 0`）。力 `f_n = min(0, λ_n + k_n·C_n)`、`λ_n ← f_n`。
//! - 接線: stick 基準のペナルティ `C_t`、2D 等方クーロン円錐射影 `‖f_t‖ ≤ μ·|f_n|`。
//!   滑り時の接線 Hessian は 0 にせず Stiffness Rescaling（`k_t · (bound / ‖f_t‖)`）で SPD と連続性を保つ。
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

/// 基底 `t` の成分 `lt` を世界座標の接線力へ（ウォームスタートの保存用）。
#[inline]
pub(super) fn tangent_to_world(lt: [f32; 2], t: [Vec3; 2]) -> Vec3 {
    t[0] * lt[0] + t[1] * lt[1]
}

/// 世界座標の接線力を基底 `t` の成分へ射影する（ウォームスタートの読み出し用）。
#[inline]
pub(super) fn world_to_tangent(w: Vec3, t: [Vec3; 2]) -> [f32; 2] {
    [w.dot(t[0]), w.dot(t[1])]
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

/// 方向 `dir` の拘束（力 1 単位）の回転 2 次微分 `H(dir, r)` の列ノルム（回転 3 軸の対角近似）。
///
/// 回転は世界座標の左乗算増分 `exp([θ]×)` で与えるため、レバーアーム `r` の 2 次項は
/// `H_ij = ½(d_i r_j + d_j r_i) − δ_ij (d·r)`。AVBD 原論文 §3.5（Eq. 17）の対角近似 `G̃` の列ノルムに用いる。
#[inline]
pub(super) fn geom_diag(dir: Vec3, r: Vec3) -> Vec3 {
    let dr = dir.dot(r);
    let col = |j: usize| {
        let mut c = (dir * r[j] + r * dir[j]) * 0.5;
        c[j] -= dr;
        c.length()
    };
    Vec3::new(col(0), col(1), col(2))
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

/// 接線力 `ft` を 2D 等方クーロン円錐（半径 `bound`）へ射影する。
///
/// 戻り値: `(射影後の力, Stiffness Rescaling 係数 ∈ [0, 1], クランプ境界の厳密内側か)`。
#[inline]
pub(super) fn project_friction_cone(ft: [f32; 2], bound: f32) -> ([f32; 2], f32, bool) {
    if !bound.is_finite() || bound <= 0.0 {
        return ([0.0, 0.0], 0.0, false);
    }
    let norm_sq = ft[0] * ft[0] + ft[1] * ft[1];
    let bound_sq = bound * bound;
    if norm_sq.is_finite() && bound_sq.is_normal() {
        if norm_sq < bound_sq {
            return (ft, 1.0, true);
        }
        if norm_sq == bound_sq {
            return (ft, 1.0, false);
        }
        let scale = bound / norm_sq.sqrt();
        return ([ft[0] * scale, ft[1] * scale], scale, false);
    }
    // 二乗がオーバーフロー・アンダーフローまたは非有限になったときだけ `hypot` へフォールバック。
    let norm = ft[0].hypot(ft[1]);
    if !norm.is_finite() {
        return ([0.0, 0.0], 0.0, false);
    }
    if norm >= bound {
        if norm > bound {
            let scale = bound / norm;
            ([ft[0] * scale, ft[1] * scale], scale, false)
        } else {
            (ft, 1.0, false)
        }
    } else {
        (ft, 1.0, true)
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

    // 回転対角幾何剛性 G̃（力 × レバーアームの 2 次項の列ノルム。並進には寄与しない）。
    let mut geo = Vec3::ZERO;
    for &ci in adj {
        let c = &contacts[ci as usize];
        let ev = eval(c, cols);
        let is_a = c.a == row as u32;
        let r = if is_a { ev.ra } else { ev.rb };

        let (lin, ang) = side(c.n, r, is_a);
        let jn = jac(lin, ang);
        let fr = c.lambda_n + c.k_n * ev.c_n;
        let fn_clamped = fr.min(0.0);
        add_row(
            &mut g,
            &mut hm,
            &jn,
            fn_clamped,
            if fr < 0.0 { c.k_n } else { 0.0 },
        );
        if fn_clamped < 0.0 {
            geo += fn_clamped.abs() * geom_diag(c.n, r);
        }

        // 摩擦上限は現在法線力 `|f_n|` から取り（新規接触の初回 tick でも即座に立ち上げる）、
        // 2D 等方クーロン円錐 `‖f_t‖ ≤ μ|f_n|` へ射影する（AVBD 原論文 §3.2 / §3.3）。
        // 滑り時は Hessian を 0 にせず Stiffness Rescaling（`k_t · (bound / ‖f_t‖)`）で
        // SPD と連続性を保ち、オーバーシュート発散を防ぐ。
        let bound = c.mu * (-fn_clamped);
        if bound > 0.0 {
            let ft = [
                c.lambda_t[0] + c.k_t * ev.c_t[0],
                c.lambda_t[1] + c.k_t * ev.c_t[1],
            ];
            let (fs, scale, _) = project_friction_cone(ft, bound);
            let k_t_hess = c.k_t * scale;
            for (t, &ft_clamped) in fs.iter().enumerate() {
                let (lin, ang) = side(ev.t[t], r, is_a);
                let jt = jac(lin, ang);
                add_row(&mut g, &mut hm, &jt, ft_clamped, k_t_hess);
                if ft_clamped != 0.0 {
                    geo += ft_clamped.abs() * geom_diag(ev.t[t], r);
                }
            }
        }
    }
    for (p, hrow) in hm.iter_mut().enumerate().skip(3) {
        hrow[p] += geo[p - 3];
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

/// 双対変数（λ）とペナルティ `k_n` / `k_t` の更新（ステップごとに 1 回、反復の外で呼ぶ）。
/// 2D クーロン円錐へ射影し、ペナルティ成長はクランプ境界の厳密内側のみで行う（AVBD 原論文 §3.2）。
pub(super) fn dual_update(contacts: &mut [Contact], cols: &Columns) {
    for c in contacts.iter_mut() {
        let ev = eval(c, cols);
        let fr = c.lambda_n + c.k_n * ev.c_n;
        let ln = fr.min(0.0);
        c.lambda_n = ln;
        let bound = c.mu * (-ln);
        let ft = [
            c.lambda_t[0] + c.k_t * ev.c_t[0],
            c.lambda_t[1] + c.k_t * ev.c_t[1],
        ];
        let (lt, _, stick) = project_friction_cone(ft, bound);
        c.lambda_t = lt;
        if fr < 0.0 && ev.c_n < 0.0 {
            c.k_n = (c.k_n + c.beta * (-ev.c_n)).min(c.k_max);
        }
        if stick {
            let slip = ev.c_t[0].hypot(ev.c_t[1]);
            if slip > 0.0 {
                c.k_t = (c.k_t + c.beta * slip).min(c.k_max);
            }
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
