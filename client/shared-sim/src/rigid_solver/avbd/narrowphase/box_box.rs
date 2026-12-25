//! OBB 同士の SAT 判定・面クリップ（Sutherland–Hodgman）・エッジ-エッジ接触生成（s-1121）。

use glam::Vec3;

use super::super::solver::{CONTACT_MARGIN, EDGE_AXIS_PENALTY};
use super::super::state::Columns;
use super::contacts::Candidate;
use super::shapes::{box_pose, BoxPose};

/// 面クリップで使う入射面の頂点数の上限（凸多角形を 4 側面で切ると最大 8 頂点）。
const CLIP_CAP: usize = 8;
/// 面クリップの側面交点に割り当てる feature の基準番号（隅 id `0..16` と衝突しない）。
const CLIP_ID_BASE: u32 = 16;
/// エッジ-エッジ接触に割り当てる feature の基準番号（隅 `0..16`・面クリップ `16..64` と衝突しない）。
const EDGE_ID_BASE: u32 = 64;

/// 2 つの OBB。分離軸（SAT 15 軸）で法線と軸の種類を決める。
///
/// - 面軸（`0..3` は `a` の面、`3..6` は `b` の面）: 参照面へ入射面を側面クリップした接触点を作る（[`clip_face`]）。
/// - 辺軸（`6..15`）: 支持辺同士の最短距離点ペアからエッジ-エッジ接触点を作る（[`edge_edge_contact`]）。
pub(super) fn box_box(cols: &Columns, a: usize, b: usize, out: &mut Vec<Candidate>) {
    let (Some(pa), Some(pb)) = (box_pose(cols, a), box_pose(cols, b)) else {
        return;
    };
    let Some((n_ab, axis_kind)) = sat_normal(&pa, &pb) else {
        return;
    };
    let (a_row, b_row) = (a as u32, b as u32);
    match axis_kind {
        0..=2 => clip_face(&pa, &pb, n_ab, a_row, b_row, out),
        3..=5 => clip_face(&pb, &pa, -n_ab, b_row, a_row, out),
        6..=14 => edge_edge_contact(&pa, &pb, n_ab, axis_kind - 6, a_row, b_row, out),
        _ => {}
    }
}

/// 面軸の衝突。`recv` の面（外向き法線 `n`）を参照面とし、`pen` の入射面（最も反平行な面）を
/// 参照面の側面 4 枚でクリップする。残った点のうち参照面より内側（分離 ≤ 余白）のものを接触点にする。
///
/// feature（ウォームスタートの同一性キー）:
/// - 入射側の隅は `pen` の物理隅。下位行の箱は `0..8`、上位行の箱は `8..16`。
/// - 側面クリップの交点は [`CLIP_ID_BASE`] 以降。参照側・参照面軸・側面・入退出（出口 / 入口）で一意に決める。
///
/// 側面は `CONTACT_MARGIN` だけ外側へ取る（面の縁の浮動小数点ノイズで点が割れるのを防ぐため）。
fn clip_face(
    recv: &BoxPose,
    pen: &BoxPose,
    n: Vec3,
    recv_row: u32,
    pen_row: u32,
    out: &mut Vec<Candidate>,
) {
    // 参照面の位置（外向き法線 `n` 方向の支持値）。
    let d_face = recv.c.dot(n)
        + recv.h.x * recv.axes[0].dot(n).abs()
        + recv.h.y * recv.axes[1].dot(n).abs()
        + recv.h.z * recv.axes[2].dot(n).abs();
    // 参照面に最も平行な recv 軸が面軸。残り 2 軸が側面の法線になる。
    let j_ref = most_aligned_axis(recv, n);
    // 入射面: `pen` のうち、面法線が `-n` に最も近い面（`-n` 側を向く）。
    let m_inc = most_aligned_axis(pen, n);
    let s_inc = if pen.axes[m_inc].dot(n) > 0.0 {
        -1.0
    } else {
        1.0
    };
    let (p_inc, q_inc) = other_axes(m_inc);
    let face_center = pen.c + pen.axes[m_inc] * (s_inc * pen.h[m_inc]);

    // 入射面の 4 隅（循環順）。隅 id は pen の隅ビット（軸 0/1/2 の正側）と箱の行規約から決める。
    let pen_base = if pen_row < recv_row { 0 } else { 8 };
    let bit = |axis: usize, positive: bool| -> u32 {
        if positive {
            1 << axis
        } else {
            0
        }
    };
    let face_bits = bit(m_inc, s_inc > 0.0);
    let mut poly = [(Vec3::ZERO, 0u32); CLIP_CAP];
    let mut len = 0;
    for (sp, sq) in [(1.0f32, 1.0f32), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)] {
        let v = face_center
            + pen.axes[p_inc] * (sp * pen.h[p_inc])
            + pen.axes[q_inc] * (sq * pen.h[q_inc]);
        let id = pen_base + (face_bits | bit(p_inc, sp > 0.0) | bit(q_inc, sq > 0.0));
        poly[len] = (v, id);
        len += 1;
    }

    // 交点 id の鍵: 参照側（recv が上位行なら 1）× 参照面軸 × 側面 2 組（各 2 面）。
    let side = u32::from(recv_row > pen_row);
    let face_key = (side * 3 + j_ref as u32) * 4;
    let (i1, i2) = other_axes(j_ref);
    let planes = [(recv.axes[i1], recv.h[i1]), (recv.axes[i2], recv.h[i2])];
    let mut scratch = [(Vec3::ZERO, 0u32); CLIP_CAP];
    for (k, &(u, h)) in planes.iter().enumerate() {
        let mid = recv.c.dot(u);
        let half = h + CONTACT_MARGIN;
        let key_pos = face_key + 2 * k as u32;
        // u·x ≤ mid + half
        let l1 = clip_half(&poly[..len], u, mid + half, key_pos, &mut scratch);
        poly[..l1].copy_from_slice(&scratch[..l1]);
        len = l1;
        // -u·x ≤ -mid + half
        let l2 = clip_half(&poly[..len], -u, -mid + half, key_pos + 1, &mut scratch);
        poly[..l2].copy_from_slice(&scratch[..l2]);
        len = l2;
    }

    for &(v, id) in &poly[..len] {
        let sep = n.dot(v) - d_face;
        // 非有限の分離（NaN・無限大）は接触に含めない（fail-closed）。
        if !sep.is_finite() || sep > CONTACT_MARGIN {
            continue;
        }
        out.push(Candidate {
            p: recv_row,
            q: pen_row,
            n,
            pp: v - n * sep,
            pq: v,
            feature: id,
            sep,
        });
    }
}

/// 凸多角形の Sutherland–Hodgman 片側クリップ（`n·x ≤ d` を残す）。
///
/// 交点の id は `CLIP_ID_BASE + 2·key + hit`（`hit`: 内→外の出口は 0、外→内の入口は 1）。
/// 頂点数が 3 未満（線分・点へ縮退）のときは辺を作らず、残る頂点だけを返す（同一点の重複を作らない）。
/// 出力は `CLIP_CAP` を超えない。
fn clip_half(
    src: &[(Vec3, u32)],
    n: Vec3,
    d: f32,
    key: u32,
    dst: &mut [(Vec3, u32); CLIP_CAP],
) -> usize {
    let mut len = 0usize;
    let push = |dst: &mut [(Vec3, u32); CLIP_CAP], len: &mut usize, item: (Vec3, u32)| {
        if *len < CLIP_CAP {
            dst[*len] = item;
            *len += 1;
        }
    };
    // 辺の数: 3 頂点以上は多角形（全辺）、2 頂点は線分（辺は 1 本だけ。戻りの辺で交点を二重に作らない）、
    // 1 頂点以下は辺なし。
    let edges = match src.len() {
        0 | 1 => 0,
        2 => 1,
        k => k,
    };
    for i in 0..src.len() {
        let (cur, id_c) = src[i];
        let dc = n.dot(cur) - d;
        if dc <= 0.0 {
            push(dst, &mut len, (cur, id_c));
        }
        if i >= edges {
            continue;
        }
        let (nxt, _) = src[(i + 1) % src.len()];
        let dn = n.dot(nxt) - d;
        if (dc < 0.0 && dn > 0.0) || (dc > 0.0 && dn < 0.0) {
            let t = dc / (dc - dn);
            let hit = if dc < 0.0 { 0 } else { 1 };
            push(
                dst,
                &mut len,
                (cur + (nxt - cur) * t, CLIP_ID_BASE + key * 2 + hit),
            );
        }
    }
    len
}

/// 箱 `b` の軸（`0..3`）のうち、ベクトル `n` に最も平行な軸の index。
#[inline]
fn most_aligned_axis(b: &BoxPose, n: Vec3) -> usize {
    let mut best = 0;
    let mut best_dot = -1.0f32;
    for (i, axis) in b.axes.iter().enumerate() {
        let d = axis.dot(n).abs();
        if d > best_dot {
            best_dot = d;
            best = i;
        }
    }
    best
}

/// 軸 `i`（0..3）以外の 2 軸の index。
#[inline]
fn other_axes(i: usize) -> (usize, usize) {
    match i {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// SAT（15 軸）。分離していれば `None`、重なっていれば `a` → `b` の法線と、最良軸の番号（`0..15`）を返す。
fn sat_normal(pa: &BoxPose, pb: &BoxPose) -> Option<(Vec3, usize)> {
    let d = pb.c - pa.c;
    let mut axes = [Vec3::ZERO; 15];
    axes[..3].copy_from_slice(&pa.axes);
    axes[3..6].copy_from_slice(&pb.axes);
    for i in 0..3 {
        for j in 0..3 {
            // 縮退（ほぼ平行な辺）は正規化前の外積長で判定する。正規化すると微小外積がノイズ方向になる。
            let cross = pa.axes[i].cross(pb.axes[j]);
            axes[6 + 3 * i + j] = if cross.length_squared() < 1e-12 {
                Vec3::ZERO
            } else {
                cross.normalize()
            };
        }
    }

    let mut best = f32::INFINITY;
    let mut best_n = None;
    for (k, &axis) in axes.iter().enumerate() {
        // `best_n` と同時に最良軸の番号を保持する（面軸 / 辺軸の判定に使う）。
        if axis.length_squared() < 1e-12 {
            continue;
        }
        let ra = pa.h.x * pa.axes[0].dot(axis).abs()
            + pa.h.y * pa.axes[1].dot(axis).abs()
            + pa.h.z * pa.axes[2].dot(axis).abs();
        let rb = pb.h.x * pb.axes[0].dot(axis).abs()
            + pb.h.y * pb.axes[1].dot(axis).abs()
            + pb.h.z * pb.axes[2].dot(axis).abs();
        let dist = d.dot(axis);
        let overlap = ra + rb - dist.abs();
        if !overlap.is_finite() || overlap < -CONTACT_MARGIN {
            return None;
        }
        let score = if k >= 6 {
            overlap + EDGE_AXIS_PENALTY
        } else {
            overlap
        };
        if score < best {
            best = score;
            best_n = Some((if dist >= 0.0 { axis } else { -axis }, k));
        }
    }
    best_n
}

/// SAT 辺-辺分離軸（`edge_k = 3 * edge_a + edge_b`）に基づくエッジ-エッジ接触生成。
///
/// 法線 `n_ab` は `a` → `b` 向きに統一し、両 OBB の支持辺同士の最短距離点ペア `(ca, cb)` から
/// 1 点の接触候補を生成する。非有限値や縮退法線は fail-closed で棄却する。
fn edge_edge_contact(
    pa: &BoxPose,
    pb: &BoxPose,
    n_ab: Vec3,
    edge_k: usize,
    a_row: u32,
    b_row: u32,
    out: &mut Vec<Candidate>,
) {
    if !n_ab.is_finite() || n_ab.length_squared() < 1e-12 {
        return;
    }
    let edge_a = edge_k / 3;
    let edge_b = edge_k % 3;
    let (a0, a1, id_a) = support_edge(pa, edge_a, n_ab);
    let (b0, b1, id_b) = support_edge(pb, edge_b, -n_ab);
    let Some((ca, cb)) = closest_points_on_segments(a0, a1, b0, b1) else {
        return;
    };
    let sep = n_ab.dot(cb - ca);
    if !sep.is_finite() || sep > CONTACT_MARGIN {
        return;
    }
    let (low_id, high_id) = if a_row < b_row {
        (id_a, id_b)
    } else {
        (id_b, id_a)
    };
    let feature = EDGE_ID_BASE + low_id * 12 + high_id;
    out.push(Candidate {
        p: a_row,
        q: b_row,
        n: n_ab,
        pp: ca,
        pq: cb,
        feature,
        sep,
    });
}

/// 箱 `pose` の軸 `edge_axis` に沿う 4 本の辺のうち、方向 `dir` に最も突き出した支持辺の
/// 両端点と一意 ID（`0..12`）を返す。
#[inline]
fn support_edge(pose: &BoxPose, edge_axis: usize, dir: Vec3) -> (Vec3, Vec3, u32) {
    let (o1, o2) = other_axes(edge_axis);
    let s1 = if pose.axes[o1].dot(dir) >= 0.0 {
        1.0f32
    } else {
        -1.0f32
    };
    let s2 = if pose.axes[o2].dot(dir) >= 0.0 {
        1.0f32
    } else {
        -1.0f32
    };
    let mid = pose.c + pose.axes[o1] * (s1 * pose.h[o1]) + pose.axes[o2] * (s2 * pose.h[o2]);
    let half = pose.axes[edge_axis] * pose.h[edge_axis];
    let edge_id = (edge_axis as u32) * 4 + u32::from(s1 > 0.0) + (u32::from(s2 > 0.0) << 1);
    (mid - half, mid + half, edge_id)
}

/// 2 線分 `(p1, q1)` と `(p2, q2)` の最短距離点ペア `(ca, cb)`（Ericson §5.1.9）。
///
/// 平行・縮退線分でもゼロ除算せずクランプ解を返し、非有限値が生じた場合は `None`（fail-closed）。
#[inline]
fn closest_points_on_segments(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> Option<(Vec3, Vec3)> {
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);

    let (s, t) = if a <= 1e-12 && e <= 1e-12 {
        (0.0, 0.0)
    } else if a <= 1e-12 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= 1e-12 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom > 1e-12 * a * e {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };

    let ca = p1 + d1 * s;
    let cb = p2 + d2 * t;
    (ca.is_finite() && cb.is_finite()).then_some((ca, cb))
}
