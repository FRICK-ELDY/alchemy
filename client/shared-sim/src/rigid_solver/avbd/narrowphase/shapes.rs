//! 形状別ナローフェーズ（地面・球-球・球-OBB）と OBB ポーズ補助。

use glam::{Mat3, Vec3};

use super::super::solver::CONTACT_MARGIN;
use super::super::state::{Columns, Shape};
use super::box_box::box_box;
use super::contacts::{Candidate, GROUND};

/// OBB のポーズ（中心・ローカル軸・半辺長）。
#[derive(Clone, Copy, Debug)]
pub(super) struct BoxPose {
    pub c: Vec3,
    pub axes: [Vec3; 3],
    pub h: Vec3,
}

pub(super) fn box_pose(cols: &Columns, i: usize) -> Option<BoxPose> {
    match cols.shape[i] {
        Shape::Box { h, offset } => {
            let m = Mat3::from_quat(cols.q[i]);
            Some(BoxPose {
                c: cols.x[i] + m * offset,
                axes: [m.x_axis, m.y_axis, m.z_axis],
                h,
            })
        }
        Shape::Sphere { .. } => None,
    }
}

/// OBB のコーナー（`idx` の下位 3 ビットが各軸の符号）。
#[inline]
pub(super) fn corner(pose: &BoxPose, idx: u32) -> Vec3 {
    let sx = if idx & 1 == 0 { -1.0 } else { 1.0 };
    let sy = if idx & 2 == 0 { -1.0 } else { 1.0 };
    let sz = if idx & 4 == 0 { -1.0 } else { 1.0 };
    pose.c
        + pose.axes[0] * (sx * pose.h.x)
        + pose.axes[1] * (sy * pose.h.y)
        + pose.axes[2] * (sz * pose.h.z)
}

/// ペア（`a`, `b`）の形状組み合わせに応じて候補を積む。
pub(super) fn narrow_pair(cols: &Columns, a: usize, b: usize, out: &mut Vec<Candidate>) {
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
pub(super) fn narrow_ground(cols: &Columns, i: usize, out: &mut Vec<Candidate>) {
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
