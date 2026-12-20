//! 接触データ構造・候補選別・ウォームスタート引き継ぎ。

use std::collections::HashMap;

use glam::Vec3;

use super::super::solve::{tangent_basis, world_to_tangent};
use super::super::solver::{
    BODY_FRICTION, BODY_RESTITUTION, GROUND_FRICTION, GROUND_RESTITUTION, MAX_PAIR_CONTACTS,
    PENALTY_DECAY, PENALTY_GROWTH_SCALE, PENALTY_INIT_SCALE, PENALTY_MAX_SCALE, WARM_START_DECAY,
};
use super::super::state::Columns;

/// 地面（静的・無限平面 `y = 0`）を表す仮想行。
pub(in super::super) const GROUND: u32 = u32::MAX;

/// 接触キー `(a 行, b 行, feature)`。
pub(in super::super) type ContactKey = (u32, u32, u32);

/// 前 tick の双対変数（ウォームスタート用）。
///
/// 接線力は接線基底に依存しない世界座標ベクトル `f_t = t1·λ1 + t2·λ2` で保持し、次 tick の基底へ
/// 射影し直す（法線の変化で基底の向きが切り替わると、旧基底の成分を別方向へ取り違えるため）。
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct WarmStart {
    pub lambda_n: f32,
    pub lambda_t: Vec3,
    pub k_n: f32,
    pub k_t: f32,
}

/// 接触 1 点（法線は `a` から `b` へ）。
///
/// 制約: `C_n = n·(p_b − p_a)`（分離が正）、`C_t = t·((p_b − p_a) − d0)`（摩擦の stick 基準）。
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct Contact {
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
pub(in super::super) struct Candidate {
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
pub(super) fn emit_pair(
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
