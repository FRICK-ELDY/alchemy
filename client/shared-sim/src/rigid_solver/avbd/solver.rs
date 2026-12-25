//! [`AvbdRigidSolver`] 本体と 1 tick の手順（s-790 Phase B / s-1121）。
//!
//! `step` の流れ:
//! 0. `compute_ccd_substeps`: 覚醒動的体の予測変位が安全閾値を超えるときのみ `1..=CCD_MAX_SUBSTEPS` 分割
//! 1. `predict`: 動的・非スリープ行の慣性目標 `x̃ / q̃` を求め、反復の初期値にする
//! 2. `build_contacts`: 前姿勢＋予測姿勢の拡張 AABB → 64B 兄弟対 BVH2 → 形状別ナローフェーズ（ウォームスタート付き）
//! 3. `ITERATIONS` 回: 覚醒ボディごとに 6×6 ブロック降下の後、双対 λ とペナルティ `k` を更新（AVBD 原論文 Algorithm 1）
//! 4. `finish_step`: 速度導出 → 反発（事後インパルス）→ スリープ判定 → ウォームスタート更新
//!
//! Guarantees: 状態はすべて `Self` 内に保持し（x00e9 安定契約）、`step(dt)` 以外の入口を増やさない。
//! Non-guarantees: 反復回数に依存した収束の厳密性（[`ITERATIONS`] は固定値）、無限速度への厳密 CCD。

#![forbid(unsafe_code)]

use std::collections::HashMap;

use glam::{Quat, Vec3};

use super::narrowphase::{build_contacts, Candidate, Contact, ContactKey, WarmStart, GROUND};
use super::solve::{
    apply_restitution, dual_update, rotvec, solve_body, tangent_to_world, update_sleep,
};
use super::state::{Columns, Shape};
use crate::rigid_solver::RigidSolver;
use crate::spatial::FlatLbvh;

/// 地面（上面 `y = 0`）の既定重力（`m/s²`、-Y）。
pub(super) const GRAVITY_Y: f32 = -9.81;
/// 地面の摩擦係数（Phase A の `RapierRigidSolver` 地面と同値）。
pub(super) const GROUND_FRICTION: f32 = 0.6;
/// 動的ボディ同士の摩擦係数（Phase A と同値）。
pub(super) const BODY_FRICTION: f32 = 0.5;
/// 地面の反発係数（Phase A と同値）。
pub(super) const GROUND_RESTITUTION: f32 = 0.1;
/// 動的ボディ同士の反発係数（Phase A と同値）。
pub(super) const BODY_RESTITUTION: f32 = 0.15;
/// AVBD のブロック降下反復回数（固定。双対・ペナルティは各反復の後に更新）。
pub(super) const ITERATIONS: usize = 10;
/// speculative margin（m）。これより離れた候補は接触にしない。
pub(super) const CONTACT_MARGIN: f32 = 0.005;
/// 1 ペアあたりの接触点上限。
pub(super) const MAX_PAIR_CONTACTS: usize = 4;
/// 初期ペナルティ `k0 = scale · m_eff / h²`。
pub(super) const PENALTY_INIT_SCALE: f32 = 0.3;
/// ペナルティ上限 `k_max = scale · m_eff / h²`。
pub(super) const PENALTY_MAX_SCALE: f32 = 1.0e4;
/// 違反量に比例したペナルティ増分 `β = scale · m_eff / h²`（1 m あたり。反復ごとに加算）。
pub(super) const PENALTY_GROWTH_SCALE: f32 = 3.0;
/// ウォームスタート時の双対（λ）減衰係数（AVBD 参照実装の `α·γ` = 0.99·0.999 相当）。
/// 誤差安定化の `α`（[`STAB_ALPHA`]、0.95）とは別の係数。
pub(super) const WARM_START_DECAY: f32 = 0.98901;
/// ウォームスタート時のペナルティ（`k_n`・`k_t` の両方）減衰係数（AVBD 参照実装の `γ` = 0.999）。
pub(super) const PENALTY_DECAY: f32 = 0.999;

/// 誤差安定化 `α`（AVBD 原論文 §3.6・既定 0.95）。ステップ開始時の既存の貫通（負の分離）のうち `α` 倍を
/// 無視する。投機的接触（正の分離）には掛けない（[`narrowphase`] の `c0_n` を負側に制限）。
pub(super) const STAB_ALPHA: f32 = 0.95;
/// この接近速度（m/s）未満の衝突には反発を与えない。
pub(super) const RESTITUTION_MIN_SPEED: f32 = 0.5;
/// 双対が「力として効いている」とみなす下限（N）。
pub(super) const LAMBDA_EPS: f32 = 1.0e-6;
/// スリープ判定の並進速度閾値（m/s）。
pub(super) const SLEEP_LINEAR_SPEED: f32 = 0.02;
/// スリープ判定の角速度閾値（rad/s）。
pub(super) const SLEEP_ANGULAR_SPEED: f32 = 0.05;
/// この時間（s）静止し続けたらスリープする。
pub(super) const SLEEP_TIME: f32 = 0.5;
/// 覚醒中ボディの速度がこれを超えたら、接触先のスリープ体を起こす（m/s）。
pub(super) const WAKE_SPEED: f32 = 0.05;
/// OBB の辺-辺軸（SAT）に与える面軸優先のペナルティ（m）。
pub(super) const EDGE_AXIS_PENALTY: f32 = 0.002;
/// 1 反復の並進更新上限（m）。線形化の破綻による速度爆発を防ぐ。
pub(super) const MAX_STEP_DISP: f32 = 0.05;
/// 1 反復の回転更新上限（rad）。線形化（`r + dr × r`）の破綻による角速度爆発を防ぐ。
pub(super) const MAX_STEP_ROT: f32 = 0.2;
/// CCD サブステップ分割の最小特徴長下限（m）。極小形状での過剰分割を防ぐ。
pub(super) const CCD_MIN_FEATURE_SIZE: f32 = 0.02;
/// CCD 1 サブステップあたりの安全移動量（ボディ最小半幅に対する比率）。
pub(super) const CCD_HALF_EXTENT_RATIO: f32 = 0.5;
/// CCD 1 サブステップあたりの安全移動量上限（m）。通常速度帯ではサブステップ 1 を維持する。
pub(super) const CCD_MAX_SUBSTEP_DISP: f32 = 0.15;
/// CCD サブステップ分割回数の安全上限（無限速度での計算量爆発を防ぐ）。
pub(super) const CCD_MAX_SUBSTEPS: usize = 32;

/// AVBD 剛体ソルバー（s-790 Phase B / s-1121）。
///
/// 状態は [`EpochSheet`] の行（`row_id`）をインデックスとする SoA に保持する。
/// Rapier 版と同じ同期順序（`set_gravity` → `sync_from_sheet` → `step` → `write_back_to_sheet`
/// → `sync_sleeping_to_sheet`）で呼び出す。
pub struct AvbdRigidSolver {
    pub(super) gravity: Vec3,
    /// set_gravity で重力が変わったことを次の sync_from_sheet へ伝える（動的体を起こす）。
    pub(super) gravity_dirty: bool,
    pub(super) has_active_dynamic: bool,
    pub(super) cols: Columns,
    pub(super) tracked: Vec<u32>,
    pub(super) awake: Vec<u32>,
    pub(super) contacts: Vec<Contact>,
    pub(super) adj_start: Vec<u32>,
    pub(super) adj_cursor: Vec<u32>,
    pub(super) adj_list: Vec<u32>,
    pub(super) bvh: Box<FlatLbvh>,
    pub(super) overlap_buf: Vec<(u32, u32)>,
    pub(super) pair_buf: Vec<Candidate>,
    /// 1 tick（全 CCD サブステップ横断）で発生した body-body 接触ペア（昇順・重複排除済み、定常ゼロアロケーション）。
    pub(super) step_contact_pairs: Vec<(u32, u32)>,
    pub(super) warm_prev: HashMap<ContactKey, WarmStart>,
    pub(super) warm_next: HashMap<ContactKey, WarmStart>,
    #[cfg(test)]
    pub(super) last_substeps: usize,
}

impl Default for AvbdRigidSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl AvbdRigidSolver {
    /// 空のソルバーを作る（既定重力 `[0, -9.81, 0]`、追跡ボディなし）。
    pub fn new() -> Self {
        Self {
            gravity: Vec3::new(0.0, GRAVITY_Y, 0.0),
            gravity_dirty: false,
            has_active_dynamic: false,
            cols: Columns::default(),
            tracked: Vec::new(),
            awake: Vec::new(),
            contacts: Vec::new(),
            adj_start: Vec::new(),
            adj_cursor: Vec::new(),
            adj_list: Vec::new(),
            bvh: Box::default(),
            overlap_buf: Vec::new(),
            pair_buf: Vec::new(),
            step_contact_pairs: Vec::new(),
            warm_prev: HashMap::new(),
            warm_next: HashMap::new(),
            #[cfg(test)]
            last_substeps: 0,
        }
    }

    /// 追跡中の動的ボディ（スリープ中を含む）が 1 つでもあるか（Rapier 版と同じ判定）。
    #[inline]
    pub fn has_active_dynamic(&self) -> bool {
        self.has_active_dynamic
    }

    /// Collect body-body contact row pairs `(row_a, row_b)` matching `keep` from the last `step`
    /// (aggregated across all CCD substeps, excluding static ground contacts, capped at `max_pairs`,
    /// zero-alloc steady path · s-1112 / s-1121).
    pub fn collect_contact_row_pairs_matching_into(
        &self,
        mut keep: impl FnMut(u32, u32) -> bool,
        out: &mut Vec<(u32, u32)>,
        max_pairs: usize,
    ) {
        out.clear();
        for &pair in &self.step_contact_pairs {
            if out.len() >= max_pairs {
                break;
            }
            if keep(pair.0, pair.1) {
                out.push(pair);
            }
        }
    }

    /// 慣性目標を作り、反復の初期姿勢とする（覚醒ボディのみ予測、それ以外は現状維持）。
    fn predict(&mut self, h: f32) {
        let g = self.gravity;
        let cols = &mut self.cols;
        for &row in &self.tracked {
            let i = row as usize;
            cols.x0[i] = cols.x[i];
            cols.q0[i] = cols.q[i];
            if cols.is_awake(i) {
                let vd = cols.v[i] / (1.0 + h * cols.linear_damping[i]);
                let x_t = cols.x[i] + vd * h + g * (cols.gravity_scale[i] * h * h);
                let q_t = (Quat::from_scaled_axis(cols.w[i] * h) * cols.q[i]).normalize();
                cols.x[i] = x_t;
                cols.q[i] = q_t;
                cols.x_target[i] = x_t;
                cols.q_target[i] = q_t;
            } else {
                cols.x_target[i] = cols.x[i];
                cols.q_target[i] = cols.q[i];
            }
        }
    }

    /// 覚醒行の一覧 `awake` と、行ごとの接触隣接 CSR（`adj_start` / `adj_list`）を作る。
    fn build_adjacency(&mut self) {
        let n = self.cols.tracked.len();
        self.awake.clear();
        for &row in &self.tracked {
            if self.cols.is_awake(row as usize) {
                self.awake.push(row);
            }
        }

        self.adj_start.clear();
        self.adj_start.resize(n + 1, 0);
        for c in &self.contacts {
            for row in [c.a, c.b] {
                if row != GROUND && self.cols.is_awake(row as usize) {
                    self.adj_start[row as usize + 1] += 1;
                }
            }
        }
        for i in 0..n {
            self.adj_start[i + 1] += self.adj_start[i];
        }
        let total = self.adj_start[n] as usize;

        self.adj_cursor.clear();
        self.adj_cursor.extend_from_slice(&self.adj_start[..n]);
        self.adj_list.clear();
        self.adj_list.resize(total, 0);
        for (ci, c) in self.contacts.iter().enumerate() {
            for row in [c.a, c.b] {
                if row == GROUND || !self.cols.is_awake(row as usize) {
                    continue;
                }
                let i = row as usize;
                let slot = self.adj_cursor[i] as usize;
                self.adj_list[slot] = ci as u32;
                self.adj_cursor[i] += 1;
            }
        }
    }

    /// 速度導出・反発・スリープ・ウォームスタートキャッシュ更新。
    fn finish_step(&mut self, h: f32) {
        let inv_h = 1.0 / h;
        let cols = &mut self.cols;
        for &row in &self.awake {
            let i = row as usize;
            cols.v[i] = (cols.x[i] - cols.x0[i]) * inv_h;
            cols.w[i] = rotvec(cols.q[i] * cols.q0[i].conjugate()) * inv_h;
        }
        apply_restitution(cols, &self.contacts);
        update_sleep(cols, &self.awake, h);

        self.warm_next.clear();
        for c in &self.contacts {
            self.warm_next.insert(
                (c.a, c.b, c.feature),
                WarmStart {
                    lambda_n: c.lambda_n,
                    lambda_t: tangent_to_world(c.lambda_t, c.t),
                    k_n: c.k_n,
                    k_t: c.k_t,
                },
            );
        }
        std::mem::swap(&mut self.warm_prev, &mut self.warm_next);
    }
    /// 覚醒動的ボディの予測移動量から CCD サブステップ数（`1..=CCD_MAX_SUBSTEPS`）を決定する。
    ///
    /// 通常速度帯（全ボディが安全移動量以下）では `1` を返し、定常コストを増やさない。
    fn compute_ccd_substeps(&self, h: f32) -> usize {
        let g = self.gravity;
        let cols = &self.cols;
        let mut substeps = 1usize;
        for &row in &self.tracked {
            let i = row as usize;
            if !cols.is_awake(i) {
                continue;
            }
            let vd = cols.v[i] / (1.0 + h * cols.linear_damping[i]);
            let lin_disp = (vd * h + g * (cols.gravity_scale[i] * h * h)).length();
            let (min_r, max_r) = shape_extents(cols.shape[i]);
            let ang_disp = cols.w[i].length() * h * max_r;
            let disp = lin_disp + ang_disp;
            if disp.is_nan() {
                continue;
            }
            if disp.is_infinite() {
                substeps = CCD_MAX_SUBSTEPS;
                break;
            }
            let safe_disp =
                (min_r.max(CCD_MIN_FEATURE_SIZE) * CCD_HALF_EXTENT_RATIO).min(CCD_MAX_SUBSTEP_DISP);
            if disp > safe_disp {
                let needed = (disp / safe_disp).ceil() as usize;
                substeps = substeps.max(needed.min(CCD_MAX_SUBSTEPS));
                if substeps == CCD_MAX_SUBSTEPS {
                    break;
                }
            }
        }
        substeps
    }

    /// 1 サブステップ（時間幅 `h`）を実行する。
    fn step_substep(&mut self, h: f32) {
        self.predict(h);
        build_contacts(
            &mut self.cols,
            &self.tracked,
            &mut self.bvh,
            &mut self.overlap_buf,
            &mut self.pair_buf,
            &mut self.contacts,
            &self.warm_prev,
            h,
        );
        self.build_adjacency();

        for _ in 0..ITERATIONS {
            let (start, list) = (&self.adj_start, &self.adj_list);
            for &row in &self.awake {
                let i = row as usize;
                let adj = &list[start[i] as usize..start[i + 1] as usize];
                solve_body(&mut self.cols, &self.contacts, adj, i, h);
            }
            // 双対（λ）とペナルティ（k_n, k_t）は反復ごとに更新する（AVBD 原論文 Algorithm 1）。
            dual_update(&mut self.contacts, &self.cols);
        }

        self.finish_step(h);
        for c in &self.contacts {
            if c.a != GROUND && c.b != GROUND && c.a != c.b {
                let pair = if c.a < c.b { (c.a, c.b) } else { (c.b, c.a) };
                if self.step_contact_pairs.last() != Some(&pair) {
                    self.step_contact_pairs.push(pair);
                }
            }
        }
    }
}

impl RigidSolver for AvbdRigidSolver {
    fn step(&mut self, dt: f64) {
        self.step_contact_pairs.clear();
        if !self.has_active_dynamic {
            // 動的体が無い tick では前回のウォームスタートを捨てる（停止→再開で古い双対を引き継がない）。
            self.warm_prev.clear();
            self.contacts.clear();
            #[cfg(test)]
            {
                self.last_substeps = 0;
            }
            return;
        }
        let h = sanitize_dt(dt);
        let substeps = self.compute_ccd_substeps(h);
        #[cfg(test)]
        {
            self.last_substeps = substeps;
        }
        let sub_h = h / substeps as f32;
        for _ in 0..substeps {
            self.step_substep(sub_h);
        }
        self.step_contact_pairs.sort_unstable();
        self.step_contact_pairs.dedup();
    }
}

/// 形状の `(最小半幅, 最大半径)`（CCD の移動量判定用）。
#[inline]
fn shape_extents(shape: Shape) -> (f32, f32) {
    match shape {
        Shape::Sphere { r } => (r, r),
        Shape::Box { h, offset } => (h.min_element(), h.length() + offset.length()),
    }
}

/// 外部から渡された `dt` を検証する（Phase A と同じ規則）。
#[inline]
fn sanitize_dt(dt: f64) -> f32 {
    let raw = dt as f32;
    if raw.is_finite() && raw > 1e-6 {
        raw.min(0.1)
    } else {
        1.0 / 60.0
    }
}
