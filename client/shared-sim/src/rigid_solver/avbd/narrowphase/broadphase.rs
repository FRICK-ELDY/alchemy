//! SAP ブロードフェーズによる接触ペア列挙とスリープ起床判定。

use std::collections::HashMap;

use glam::{Mat3, Quat, Vec3};

use super::super::solver::{CONTACT_MARGIN, WAKE_SPEED};
use super::super::state::{Columns, Shape};
use super::contacts::{emit_pair, Candidate, Contact, ContactKey, WarmStart};
use super::shapes::{narrow_ground, narrow_pair};

/// 追跡ボディから接触を作り直す（`contacts` は毎 tick 全置換）。
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn build_contacts(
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
