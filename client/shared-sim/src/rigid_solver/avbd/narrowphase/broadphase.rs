//! BVH2 ブロードフェーズ（`spatial::FlatLbvh` 64B 兄弟対 BVH2）による接触ペア列挙とスリープ起床判定（s-1121）。
//!
//! Guarantees:
//! - 前 tick 姿勢 `(x0, q0)` と予測姿勢 `(x, q)` の両方を包含する拡張 AABB（± `CONTACT_MARGIN`）で
//!   [`FlatLbvh`] を O(n) 再構築し、固定スタック反復トラバーサルでオーバーラップペアを列挙する。
//! - 列挙ペアは `(min, max)` 昇順の決定論的順序で処理し、スリープ起床規則 [`wake_if_moving`] を維持する。
//! - [`FlatLbvh`] と `overlap_buf` の常駐容量を再利用し、定常 tick でヒープ確保しない。
//! - 非有限 AABB の行は fail-closed で BVH 登録から除外する。

use std::collections::HashMap;

use glam::{Mat3, Quat, Vec3};

use super::super::solver::{CONTACT_MARGIN, WAKE_SPEED};
use super::super::state::{Columns, Shape};
use super::contacts::{emit_pair, Candidate, Contact, ContactKey, WarmStart};
use super::shapes::{narrow_ground, narrow_pair};
use crate::spatial::{Aabb, FlatLbvh, SceneBounds};

/// 追跡ボディから接触を作り直す（`contacts` は毎 tick 全置換）。
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn build_contacts(
    cols: &mut Columns,
    tracked: &[u32],
    bvh: &mut FlatLbvh,
    overlap_buf: &mut Vec<(u32, u32)>,
    pair_buf: &mut Vec<Candidate>,
    contacts: &mut Vec<Contact>,
    warm: &HashMap<ContactKey, WarmStart>,
    h: f32,
) {
    contacts.clear();
    let inv_h2 = 1.0 / (h * h);

    // 広域判定は step 開始姿勢と予測姿勢の両方を覆い、接触余白を足す（予測で離れたペアを落とさない）。
    // 片側姿勢だけ NaN のとき glam::Vec3::min/max が他方の有限値を返さないよう、合成前に有限性を検証する。
    let margin = Vec3::splat(CONTACT_MARGIN);
    let mut bounds_min = Vec3::splat(f32::INFINITY);
    let mut bounds_max = Vec3::splat(f32::NEG_INFINITY);
    let mut finite_count = 0usize;
    for &row in tracked {
        let i = row as usize;
        let (mn0, mx0) = aabb_at(cols, i, cols.x0[i], cols.q0[i]);
        let (mn1, mx1) = aabb_at(cols, i, cols.x[i], cols.q[i]);
        let inputs_finite =
            mn0.is_finite() && mx0.is_finite() && mn1.is_finite() && mx1.is_finite();
        if !inputs_finite {
            cols.aabb_min[i] = Vec3::NAN;
            cols.aabb_max[i] = Vec3::NAN;
            continue;
        }
        let mn = mn0.min(mn1) - margin;
        let mx = mx0.max(mx1) + margin;
        let center = 0.5 * (mn + mx);
        if mn.is_finite() && mx.is_finite() && center.is_finite() {
            cols.aabb_min[i] = mn;
            cols.aabb_max[i] = mx;
            bounds_min = bounds_min.min(center);
            bounds_max = bounds_max.max(center);
            finite_count += 1;
        } else {
            cols.aabb_min[i] = Vec3::NAN;
            cols.aabb_max[i] = Vec3::NAN;
        }
    }

    let bounds = if finite_count > 0 {
        SceneBounds {
            min: bounds_min.to_array(),
            max: bounds_max.to_array(),
        }
    } else {
        SceneBounds::default()
    };

    let (aabb_min, aabb_max) = (&cols.aabb_min, &cols.aabb_max);
    bvh.rebuild_from_aabbs(
        tracked.iter().copied().filter_map(|row| {
            let i = row as usize;
            let mn = aabb_min[i];
            let mx = aabb_max[i];
            let center = 0.5 * (mn + mx);
            (mn.is_finite() && mx.is_finite() && center.is_finite()).then_some((
                row,
                Aabb {
                    min: mn.to_array(),
                    max: mx.to_array(),
                },
            ))
        }),
        bounds,
    );
    bvh.collect_overlap_pairs_sorted_into(overlap_buf);

    for &(row_a, row_b) in overlap_buf.iter() {
        let a = row_a as usize;
        let b = row_b as usize;
        wake_if_moving(cols, a, b);
        wake_if_moving(cols, b, a);
        if !(cols.is_awake(a) || cols.is_awake(b)) {
            continue;
        }
        pair_buf.clear();
        narrow_pair(cols, a, b, pair_buf);
        emit_pair(cols, pair_buf, contacts, warm, inv_h2);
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

/// 行 `i` を姿勢 `(x, q)` に置いたときの AABB。
fn aabb_at(cols: &Columns, i: usize, x: Vec3, q: Quat) -> (Vec3, Vec3) {
    match cols.shape[i] {
        Shape::Sphere { r } => (x - Vec3::splat(r), x + Vec3::splat(r)),
        Shape::Box { h, offset } => {
            let m = Mat3::from_quat(q);
            let c = x + m * offset;
            let ext = m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z;
            (c - ext, c + ext)
        }
    }
}
