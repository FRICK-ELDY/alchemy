//! AVBD の行単位 SoA 状態と [`EpochSheet`] との同期・書き戻し（s-790 Phase B）。
//!
//! Guarantees:
//! - 同期契約は Phase A（[`super::super::RapierRigidSolver`]）と同一。動的かつ `GRABBED` でない
//!   行は `tick_start` の姿勢を初期値とし、それ以外は `curr` の姿勢を使う（`xpbd` の二重積分防止）。
//! - 非有限の姿勢・形状・質量の行は追跡から外す（evict）。書き戻しの非有限値は直前の安全姿勢へ戻す。
//! - 外部編集（Inspector POS・Grab 解放・テレポート等）で姿勢が乖離したら、速度を 0 に戻して再同期する。
//!
//! Non-guarantees:
//! - 世代（generation）以外の ABA 検出。
//! - 跨 tick の厳密な速度保存（外部編集・再出現行では速度をリセットする）。

#![forbid(unsafe_code)]

use std::collections::HashSet;

use glam::{Quat, Vec3};

use super::solver::{AvbdRigidSolver, GRAVITY_Y};
use crate::scene_store::{RIGID_BODY_DEFAULT_GRAVITY_SCALE, RIGID_BODY_DEFAULT_LINEAR_DAMPING};
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

/// 外部編集とみなす位置乖離の二乗閾値（m²）。Phase A と同値。
pub(super) const EXTERNAL_POS_SYNC_EPS_SQ: f64 = 1e-10;
/// 書き戻しで変化とみなす位置差の二乗閾値（m²）。
const WRITE_EPS_SQ: f64 = 1e-12;

/// 追跡ボディの形状（[`ColliderShape`] の AVBD 内部表現）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shape {
    /// 球（半径）。
    Sphere { r: f32 },
    /// OBB（半辺長、ローカル軸）。
    Box { h: Vec3 },
}

impl Default for Shape {
    fn default() -> Self {
        Self::Sphere { r: 0.0 }
    }
}

/// 行（sheet row）インデックスの SoA。全列は [`Columns::ensure_len`] で同長を保つ。
#[derive(Default)]
pub(super) struct Columns {
    /// この行の状態が初期化済みか（追跡の出入りで false に戻る）。
    pub initialized: Vec<bool>,
    /// このステップで追跡中か。
    pub tracked: Vec<bool>,
    /// 同期時点の sheet 世代。世代が変われば状態を作り直す。
    pub generation: Vec<u32>,
    /// 動的（`RigidBody` 行かつ非 GRABBED・`inv_mass > 0`）か。
    pub dynamic: Vec<bool>,
    pub shape: Vec<Shape>,
    pub inv_mass: Vec<f32>,
    /// ボディ座標系の慣性テンソル対角（`I`、逆ではない）。
    pub inertia: Vec<Vec3>,
    pub gravity_scale: Vec<f32>,
    pub linear_damping: Vec<f32>,
    /// 位置（ステップ中は反復の現在値）。
    pub x: Vec<Vec3>,
    pub q: Vec<Quat>,
    pub v: Vec<Vec3>,
    pub w: Vec<Vec3>,
    /// ステップ開始時の姿勢（速度導出に使う）。
    pub x0: Vec<Vec3>,
    pub q0: Vec<Quat>,
    /// 慣性目標（反復の引き寄せ先）。
    pub x_target: Vec<Vec3>,
    pub q_target: Vec<Quat>,
    pub aabb_min: Vec<Vec3>,
    pub aabb_max: Vec<Vec3>,
    pub sleeping: Vec<bool>,
    pub sleep_timer: Vec<f32>,
    /// 最後に sheet へ書いた（または同期で受け取った）姿勢。外部編集検出・フォールバックに使う。
    pub last_pos: Vec<[f64; 3]>,
    pub last_rot: Vec<[f32; 4]>,
}

impl Columns {
    /// 行数を `n` まで拡張する（既存行は変更しない）。
    pub(super) fn ensure_len(&mut self, n: usize) {
        while self.tracked.len() < n {
            self.initialized.push(false);
            self.tracked.push(false);
            self.generation.push(0);
            self.dynamic.push(false);
            self.shape.push(Shape::default());
            self.inv_mass.push(0.0);
            self.inertia.push(Vec3::ONE);
            self.gravity_scale.push(RIGID_BODY_DEFAULT_GRAVITY_SCALE);
            self.linear_damping.push(RIGID_BODY_DEFAULT_LINEAR_DAMPING);
            self.x.push(Vec3::ZERO);
            self.q.push(Quat::IDENTITY);
            self.v.push(Vec3::ZERO);
            self.w.push(Vec3::ZERO);
            self.x0.push(Vec3::ZERO);
            self.q0.push(Quat::IDENTITY);
            self.x_target.push(Vec3::ZERO);
            self.q_target.push(Quat::IDENTITY);
            self.aabb_min.push(Vec3::ZERO);
            self.aabb_max.push(Vec3::ZERO);
            self.sleeping.push(false);
            self.sleep_timer.push(0.0);
            self.last_pos.push([0.0; 3]);
            self.last_rot.push([0.0, 0.0, 0.0, 1.0]);
        }
    }

    /// 覚醒中（動的かつ非スリープ）か。
    #[inline]
    pub(super) fn is_awake(&self, i: usize) -> bool {
        self.dynamic[i] && !self.sleeping[i]
    }
}

impl AvbdRigidSolver {
    /// 重力ベクトルを設定する（非有限入力は既定 `[0, -9.81, 0]` へ fail-closed）。
    #[inline]
    pub fn set_gravity(&mut self, gravity: [f32; 3]) {
        let next = if gravity.iter().all(|v| v.is_finite()) {
            Vec3::from_array(gravity)
        } else {
            Vec3::new(0.0, GRAVITY_Y, 0.0)
        };
        if next != self.gravity {
            // 次の `sync_from_sheet` で動的体を起こす（スリープ中の体は新しい重力を受けるべき）。
            self.gravity_dirty = true;
        }
        self.gravity = next;
    }

    /// [`EpochSheet`] の行を追跡状態へ同期する（`step` の前に呼ぶ）。
    ///
    /// - `tick_start`: `xpbd::step` 前のシート（動的ボディの初期姿勢に使う）。
    /// - `curr`: `xpbd::step` 後のシート（それ以外の姿勢に使う）。
    /// - `rigid_body_rows`: 動的 `RigidBody` 行の集合。
    pub fn sync_from_sheet(
        &mut self,
        tick_start: &EpochSheet,
        curr: &EpochSheet,
        rigid_body_rows: &HashSet<u32>,
        dt: f64,
    ) {
        let n = curr.world_transforms.len().min(curr.readiness.len());
        self.cols.ensure_len(n);
        let dt_inv = if dt.is_finite() && dt > 1e-6 {
            (1.0 / dt) as f32
        } else {
            60.0
        };
        // 重力が変わった tick は動的体を全て起こす（新しい重力で再度解く）。
        let gravity_changed = std::mem::take(&mut self.gravity_dirty);
        let mut warm_invalidated = false;

        self.has_active_dynamic = rigid_body_rows.iter().any(|&row| {
            let i = row as usize;
            i < n
                && dynamic_eligible(curr.readiness[i], &curr.world_transforms[i])
                && pos_is_finite(curr.world_transforms[i].position)
                && tick_start
                    .world_transforms
                    .get(i)
                    .is_some_and(|t| pos_is_finite(t.position))
                && shape_from_collider(curr.colliders.get(i).copied())
                    .is_some_and(|s| dyn_params_ok(curr.world_transforms[i].inv_mass, s))
        });

        let cols = &mut self.cols;
        self.tracked.clear();
        for i in n..cols.tracked.len() {
            cols.tracked[i] = false;
            cols.initialized[i] = false;
        }
        for i in 0..n {
            let row = i as u32;
            let mask = curr.readiness[i];
            let curr_t = curr.world_transforms[i];
            let shape_opt = shape_from_collider(curr.colliders.get(i).copied());
            let is_dyn = rigid_body_rows.contains(&row)
                && dynamic_eligible(mask, &curr_t)
                && shape_opt.is_some_and(|s| dyn_params_ok(curr_t.inv_mass, s));
            let src: WorldTransformf64 = if is_dyn && i < tick_start.world_transforms.len() {
                tick_start.world_transforms[i]
            } else {
                curr_t
            };
            let valid = mask.contains(ReadinessMask::COLLIDER)
                && shape_opt.is_some()
                && pos_is_finite(src.position);
            let Some(shape) = shape_opt.filter(|_| valid) else {
                cols.tracked[i] = false;
                cols.initialized[i] = false;
                continue;
            };

            let generation = curr.generation(row).unwrap_or(0);
            let fresh = !cols.initialized[i] || cols.generation[i] != generation;
            if fresh {
                // 行が新規・再利用された場合、その行を含む古いウォームスタートは引き継がない（キャッシュ全体を捨てる）。
                warm_invalidated = true;
            }
            let was_dynamic = cols.dynamic[i];
            let rot = quat_from_xyzw(src.rotation);
            let rot_arr = rot.to_array();
            let external =
                !fresh && pose_diverged(src.position, cols.last_pos[i], rot_arr, cols.last_rot[i]);

            // 外部編集の検出用に、上書き前の形状・質量・重力スケールを保持する。
            let prev_shape = cols.shape[i];
            let prev_inv_mass = cols.inv_mass[i];
            let prev_gravity_scale = cols.gravity_scale[i];
            let sleep_cleared_externally =
                cols.sleeping[i] && !mask.contains(ReadinessMask::SLEEPING);

            cols.initialized[i] = true;
            cols.tracked[i] = true;
            cols.generation[i] = generation;
            cols.shape[i] = shape;
            cols.dynamic[i] = is_dyn;
            cols.gravity_scale[i] = sanitize_gravity_scale(curr.gravity_scale.get(i).copied());
            cols.linear_damping[i] = sanitize_linear_damping(curr.linear_damping.get(i).copied());

            if is_dyn {
                let mass = 1.0 / curr_t.inv_mass as f32;
                cols.inv_mass[i] = curr_t.inv_mass as f32;
                cols.inertia[i] = inertia_local(shape, mass);
                // 質量・形状・重力スケールの外部変更、SLEEPING の外部解除、重力変更は起床させる（Rapier 版と同じ契約）。
                let edited = !fresh
                    && was_dynamic
                    && (prev_shape != shape
                        || prev_inv_mass != cols.inv_mass[i]
                        || prev_gravity_scale != cols.gravity_scale[i]
                        || sleep_cleared_externally
                        || gravity_changed);
                if edited {
                    cols.sleeping[i] = false;
                    cols.sleep_timer[i] = 0.0;
                }
                if fresh || !was_dynamic || external {
                    cols.x[i] = vec3_from_f64(src.position);
                    cols.q[i] = rot;
                    cols.v[i] = if fresh || !was_dynamic {
                        vel_from_delta(src.frame_delta_xyz, dt_inv)
                    } else {
                        Vec3::ZERO
                    };
                    cols.w[i] = Vec3::ZERO;
                    cols.sleeping[i] = false;
                    cols.sleep_timer[i] = 0.0;
                    cols.last_pos[i] = src.position;
                    cols.last_rot[i] = rot_arr;
                }
            } else {
                // 静的・GRABBED・非 RigidBody 行は障害物として扱う（速度は見かけの移動量）。
                cols.inv_mass[i] = 0.0;
                cols.inertia[i] = Vec3::ONE;
                cols.x[i] = vec3_from_f64(src.position);
                cols.q[i] = rot;
                cols.v[i] = vel_from_delta(curr_t.frame_delta_xyz, dt_inv);
                cols.w[i] = Vec3::ZERO;
                cols.sleeping[i] = false;
                cols.sleep_timer[i] = 0.0;
                cols.last_pos[i] = src.position;
                cols.last_rot[i] = rot_arr;
            }
        }

        if warm_invalidated {
            self.warm_prev.clear();
        }
        for (i, &is_tracked) in cols.tracked[..n].iter().enumerate() {
            if is_tracked {
                self.tracked.push(i as u32);
            }
        }
    }

    /// 動的・非 GRABBED 行の位置・姿勢を [`EpochSheet`] へ書き戻す（非有限は直前の安全姿勢へ戻す）。
    pub fn write_back_to_sheet(&mut self, curr: &mut EpochSheet) {
        let cols = &mut self.cols;
        for &row in &self.tracked {
            let i = row as usize;
            if i >= curr.readiness.len() || i >= curr.world_transforms.len() {
                continue;
            }
            if !cols.dynamic[i] || curr.generation(row) != Some(cols.generation[i]) {
                continue;
            }
            let mask = curr.readiness[i];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            let finite = vec3_is_finite(cols.x[i]) && quat_is_finite(cols.q[i]);
            if !finite {
                // Fail-closed: 直前の安全姿勢と速度 0 へ戻し、sheet にもその姿勢を書く。
                cols.x[i] = vec3_from_f64(cols.last_pos[i]);
                cols.q[i] = quat_from_xyzw(cols.last_rot[i]);
                cols.v[i] = Vec3::ZERO;
                cols.w[i] = Vec3::ZERO;
                let t = &mut curr.world_transforms[i];
                t.position = cols.last_pos[i];
                t.rotation = cols.last_rot[i];
                curr.mark_dirty(row);
                continue;
            }
            let pos = vec3_to_f64(cols.x[i]);
            let rot = cols.q[i].to_array();
            let changed = dist_sq(pos, cols.last_pos[i]) > WRITE_EPS_SQ || rot != cols.last_rot[i];
            if changed {
                let t = &mut curr.world_transforms[i];
                t.position = pos;
                t.rotation = rot;
                curr.mark_dirty(row);
                cols.last_pos[i] = pos;
                cols.last_rot[i] = rot;
            }
        }
    }

    /// `update_sleep` の結果（スリープ状態）を `curr.readiness` の `SLEEPING` ビットへ反映する。
    pub fn sync_sleeping_to_sheet(&self, curr: &mut EpochSheet) {
        for &row in &self.tracked {
            let i = row as usize;
            if i >= curr.readiness.len() {
                continue;
            }
            if !self.cols.dynamic[i] || curr.generation(row) != Some(self.cols.generation[i]) {
                continue;
            }
            let mask = curr.readiness[i];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            curr.readiness[i] = if self.cols.sleeping[i] {
                mask.with_bits(ReadinessMask::SLEEPING)
            } else {
                mask.without_bits(ReadinessMask::SLEEPING)
            };
        }
    }
}

/// 動的ボディの質量・慣性が f32 で有限かつ正か（入口の fail-closed ゲート）。
/// f64 の inv_mass が f32 へ縮小するとアンダーフロー（0）・オーバーフロー（INF）し得るため、変換後の値で検証する。
fn dyn_params_ok(inv_mass: f64, shape: Shape) -> bool {
    let inv = inv_mass as f32;
    if !(inv.is_finite() && inv > 0.0) {
        return false;
    }
    let mass = 1.0 / inv;
    if !mass.is_finite() {
        return false;
    }
    let inertia = inertia_local(shape, mass);
    inertia.is_finite() && inertia.min_element() > 0.0
}

/// 動的ボディとして扱える行か（`DYNAMIC`・非 GRABBED・有限かつ正の `inv_mass`）。
#[inline]
fn dynamic_eligible(mask: ReadinessMask, t: &WorldTransformf64) -> bool {
    mask.contains(ReadinessMask::COLLIDER)
        && mask.contains(ReadinessMask::DYNAMIC)
        && !mask.contains(ReadinessMask::GRABBED)
        && t.inv_mass > 0.0
        && t.inv_mass.is_finite()
}

/// 外部編集（位置または姿勢の乖離）を検出する。
#[inline]
fn pose_diverged(pos: [f64; 3], last_pos: [f64; 3], rot: [f32; 4], last_rot: [f32; 4]) -> bool {
    dist_sq(pos, last_pos) > EXTERNAL_POS_SYNC_EPS_SQ || quat_diff_exceeds(rot, last_rot)
}

/// [`ColliderShape`] を AVBD の形状へ変換する（無効な寸法は `None`）。
pub(super) fn shape_from_collider(shape: Option<ColliderShape>) -> Option<Shape> {
    let s = shape?;
    match s.shape_type {
        ColliderShape::BOX => {
            let [hx, hy, hz] = s.extents;
            (hx.is_finite() && hy.is_finite() && hz.is_finite() && hx > 0.0 && hy > 0.0 && hz > 0.0)
                .then_some(Shape::Box {
                    h: Vec3::new(hx, hy, hz),
                })
        }
        ColliderShape::SPHERE => {
            let r = s.extents[0];
            (r.is_finite() && r > 0.0).then_some(Shape::Sphere { r })
        }
        _ => None,
    }
}

/// 質量 `m` の形状からボディ座標系の慣性テンソル対角 `I` を求める。
#[inline]
pub(super) fn inertia_local(shape: Shape, mass: f32) -> Vec3 {
    match shape {
        Shape::Sphere { r } => Vec3::splat(0.4 * mass * r * r),
        Shape::Box { h } => {
            let k = mass / 3.0;
            Vec3::new(
                k * (h.y * h.y + h.z * h.z),
                k * (h.x * h.x + h.z * h.z),
                k * (h.x * h.x + h.y * h.y),
            )
        }
    }
}

#[inline]
fn pos_is_finite(p: [f64; 3]) -> bool {
    p.iter().all(|v| v.is_finite()) && p.iter().all(|&v| (v as f32).is_finite())
}

#[inline]
fn vec3_is_finite(v: Vec3) -> bool {
    v.to_array().iter().all(|c| c.is_finite())
}

#[inline]
fn quat_is_finite(q: Quat) -> bool {
    q.to_array().iter().all(|c| c.is_finite())
}

#[inline]
pub(super) fn vec3_from_f64(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

#[inline]
pub(super) fn vec3_to_f64(v: Vec3) -> [f64; 3] {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

/// `[x, y, z, w]` の姿勢を単位四元数へ変換する（不正なら恒等）。
#[inline]
pub(super) fn quat_from_xyzw(q: [f32; 4]) -> Quat {
    let norm_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if norm_sq.is_finite() && norm_sq > 1e-8 {
        Quat::from_array(q).normalize()
    } else {
        Quat::IDENTITY
    }
}

/// フレーム差分（`frame_delta_xyz`）から速度を求める（非有限は 0）。
#[inline]
pub(super) fn vel_from_delta(delta: [f32; 3], dt_inv: f32) -> Vec3 {
    let v = Vec3::new(delta[0], delta[1], delta[2]) * dt_inv;
    if vec3_is_finite(v) {
        v
    } else {
        Vec3::ZERO
    }
}

#[inline]
fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// 姿勢が 1e-4 を超えて乖離しているか（外部編集検出用）。Phase A と同値。
#[inline]
pub(super) fn quat_diff_exceeds(a: [f32; 4], b: [f32; 4]) -> bool {
    let dot = (f64::from(a[0]) * f64::from(b[0])
        + f64::from(a[1]) * f64::from(b[1])
        + f64::from(a[2]) * f64::from(b[2])
        + f64::from(a[3]) * f64::from(b[3]))
    .abs();
    !dot.is_finite() || (1.0 - dot) > 1e-4
}

#[inline]
fn sanitize_gravity_scale(v: Option<f32>) -> f32 {
    match v {
        Some(g)
            if g.is_finite()
                && (crate::RIGID_BODY_GRAVITY_SCALE_MIN..=crate::RIGID_BODY_GRAVITY_SCALE_MAX)
                    .contains(&g) =>
        {
            g
        }
        _ => RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    }
}

#[inline]
fn sanitize_linear_damping(v: Option<f32>) -> f32 {
    match v {
        Some(d)
            if d.is_finite()
                && (crate::RIGID_BODY_LINEAR_DAMPING_MIN
                    ..=crate::RIGID_BODY_LINEAR_DAMPING_MAX)
                    .contains(&d) =>
        {
            d
        }
        _ => RIGID_BODY_DEFAULT_LINEAR_DAMPING,
    }
}
