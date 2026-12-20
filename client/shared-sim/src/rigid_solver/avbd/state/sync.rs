//! `AvbdRigidSolver` と `EpochSheet` 間の同期・書き戻し・スリープ反映。

use std::collections::HashSet;

use glam::Vec3;

use super::super::solver::{AvbdRigidSolver, GRAVITY_Y};
use super::columns::{
    dist_sq, dyn_params_ok, dynamic_eligible, inertia_local, pos_is_finite, pose_diverged,
    quat_from_xyzw, quat_is_finite, sanitize_gravity_scale, sanitize_linear_damping,
    shape_from_collider, vec3_from_f64, vec3_is_finite, vec3_to_f64, vel_from_delta, WRITE_EPS_SQ,
};
use crate::tape::{EpochSheet, ReadinessMask, WorldTransformf64};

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
