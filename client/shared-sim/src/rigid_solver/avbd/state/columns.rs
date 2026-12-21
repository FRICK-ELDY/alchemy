//! AVBD の行単位 SoA 列（`Columns`）・形状（`Shape`）・入力検証ユーティリティ。

use glam::{Quat, Vec3};

use crate::scene_store::{RIGID_BODY_DEFAULT_GRAVITY_SCALE, RIGID_BODY_DEFAULT_LINEAR_DAMPING};
use crate::tape::{ColliderShape, ReadinessMask, WorldTransformf64};

/// 外部編集とみなす位置乖離の二乗閾値（m²）。Phase A と同値。
pub(super) const EXTERNAL_POS_SYNC_EPS_SQ: f64 = 1e-10;
/// 書き戻しで変化とみなす位置差の二乗閾値（m²）。
pub(super) const WRITE_EPS_SQ: f64 = 1e-12;

/// 追跡ボディの形状（[`ColliderShape`] の AVBD 内部表現）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum Shape {
    /// 球（半径）。
    Sphere { r: f32 },
    /// OBB（半辺長、ローカル中心オフセット）。
    Box { h: Vec3, offset: Vec3 },
}

impl Default for Shape {
    fn default() -> Self {
        Self::Sphere { r: 0.0 }
    }
}

/// 行（sheet row）インデックスの SoA。全列は [`Columns::ensure_len`] で同長を保つ。
#[derive(Default)]
pub(in super::super) struct Columns {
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
    pub(in super::super) fn ensure_len(&mut self, n: usize) {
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
    pub(in super::super) fn is_awake(&self, i: usize) -> bool {
        self.dynamic[i] && !self.sleeping[i]
    }
}

/// 動的ボディの質量・慣性が f32 で有限かつ正か（入口の fail-closed ゲート）。
/// f64 の inv_mass が f32 へ縮小するとアンダーフロー（0）・オーバーフロー（INF）し得るため、変換後の値で検証する。
pub(super) fn dyn_params_ok(inv_mass: f64, shape: Shape) -> bool {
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
pub(super) fn dynamic_eligible(mask: ReadinessMask, t: &WorldTransformf64) -> bool {
    mask.contains(ReadinessMask::COLLIDER)
        && mask.contains(ReadinessMask::DYNAMIC)
        && !mask.contains(ReadinessMask::GRABBED)
        && t.inv_mass > 0.0
        && t.inv_mass.is_finite()
}

/// 外部編集（位置または姿勢の乖離）を検出する。
#[inline]
pub(super) fn pose_diverged(
    pos: [f64; 3],
    last_pos: [f64; 3],
    rot: [f32; 4],
    last_rot: [f32; 4],
) -> bool {
    dist_sq(pos, last_pos) > EXTERNAL_POS_SYNC_EPS_SQ || quat_diff_exceeds(rot, last_rot)
}

/// [`ColliderShape`] を AVBD の形状へ変換する（無効な寸法または非有限オフセットは `None`）。
pub(super) fn shape_from_collider(shape: Option<ColliderShape>) -> Option<Shape> {
    let s = shape?;
    match s.shape_type {
        ColliderShape::BOX => {
            let [hx, hy, hz] = s.extents;
            let [ox, oy, oz] = s.offset;
            (hx.is_finite()
                && hy.is_finite()
                && hz.is_finite()
                && hx > 0.0
                && hy > 0.0
                && hz > 0.0
                && ox.is_finite()
                && oy.is_finite()
                && oz.is_finite())
            .then_some(Shape::Box {
                h: Vec3::new(hx, hy, hz),
                offset: Vec3::new(ox, oy, oz),
            })
        }
        ColliderShape::SPHERE => {
            let r = s.extents[0];
            (r.is_finite() && r > 0.0).then_some(Shape::Sphere { r })
        }
        ColliderShape::CONE => {
            // Documented AVBD boundary contract (s-926): approximate cone with its enclosing OBB.
            let r = s.extents[0];
            let hh = s.extents[1];
            let [ox, oy, oz] = s.offset;
            (r.is_finite()
                && r > 0.0
                && hh.is_finite()
                && hh > 0.0
                && ox.is_finite()
                && oy.is_finite()
                && oz.is_finite())
            .then_some(Shape::Box {
                h: Vec3::new(r, hh, r),
                offset: Vec3::new(ox, oy, oz),
            })
        }
        _ => None,
    }
}

/// 質量 `m` の形状からボディ座標系の慣性テンソル対角 `I` を求める。
#[inline]
pub(super) fn inertia_local(shape: Shape, mass: f32) -> Vec3 {
    match shape {
        Shape::Sphere { r } => Vec3::splat(0.4 * mass * r * r),
        Shape::Box { h, offset } => {
            let k = mass / 3.0;
            let base = Vec3::new(
                k * (h.y * h.y + h.z * h.z),
                k * (h.x * h.x + h.z * h.z),
                k * (h.x * h.x + h.y * h.y),
            );
            // 平行軸の定理の対角成分（オフセット 0 では 0）。
            let parallel = Vec3::new(
                mass * (offset.y * offset.y + offset.z * offset.z),
                mass * (offset.x * offset.x + offset.z * offset.z),
                mass * (offset.x * offset.x + offset.y * offset.y),
            );
            base + parallel
        }
    }
}

#[inline]
pub(super) fn pos_is_finite(p: [f64; 3]) -> bool {
    p.iter().all(|v| v.is_finite()) && p.iter().all(|&v| (v as f32).is_finite())
}

#[inline]
pub(super) fn vec3_is_finite(v: Vec3) -> bool {
    v.to_array().iter().all(|c| c.is_finite())
}

#[inline]
pub(super) fn quat_is_finite(q: Quat) -> bool {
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
pub(super) fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// 姿勢が 1e-4 を超えて乖離しているか（外部編集検出用）。Phase A と同値。
#[inline]
fn quat_diff_exceeds(a: [f32; 4], b: [f32; 4]) -> bool {
    let dot = (f64::from(a[0]) * f64::from(b[0])
        + f64::from(a[1]) * f64::from(b[1])
        + f64::from(a[2]) * f64::from(b[2])
        + f64::from(a[3]) * f64::from(b[3]))
    .abs();
    !dot.is_finite() || (1.0 - dot) > 1e-4
}

#[inline]
pub(super) fn sanitize_gravity_scale(v: Option<f32>) -> f32 {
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
pub(super) fn sanitize_linear_damping(v: Option<f32>) -> f32 {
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
