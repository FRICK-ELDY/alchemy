//! Local soft-distance XPBD over [`AvatarRigBuffer`] (x00e8).
//!
//! Same distance + compliance projection idea as [`crate::xpbd`], but on the
//! rig SoA only — no EpochSheet, topology coloring, LBVH, or Grab.
//!
//! Frame-to-frame Verlet: `prev_*` is updated inside each substep of [`step`]
//! and retained on the buffer across ticks. There is no separate
//! `commit_prev_from_curr` — secondary bones are Ring3-unpublished local state.

use super::buffer::{AvatarAnchorKind, AvatarAnchorWorld, AvatarRigBuffer, BONE_PINNED};
use super::dynamics::DRAG_REFERENCE_HZ;

/// Maximum frame `dt` accepted by [`step`] (1/30 s) to prevent XPBD blow-up on frame hitches.
pub const MAX_STEP_DT: f32 = 1.0 / 30.0;

/// Maximum substeps executed by [`step`] to bound per-frame CPU cost.
pub const MAX_STEP_SUBSTEPS: u32 = 8;

/// Hard upper bound on a secondary bone's length relative to its rest length.
///
/// Soft (compliant) distance constraints sag under gravity in proportion to
/// `compliance × load`; this clamp is the fail-closed guard that keeps strands
/// from stretching far past their rest pose. Only the child is moved, so every
/// link is satisfied exactly after one parent-to-child sweep.
pub const MAX_SECONDARY_STRETCH_RATIO: f32 = 1.2;

/// Floor for the stretch limit so zero-length rest bones do not collapse onto a division.
const MIN_STRETCH_LIMIT_M: f32 = 1e-4;

/// Fraction (`[0, 1]`) of a pin's per-step displacement carried rigidly into its secondary
/// bones (`pos` and `prev` both shifted by `d * s`).
///
/// `1.0` = pure anchor-relative frame (no translation inertia), `0.0` = raw world-space inertia
/// (whipped ≈54° in the regression test). `0.9` keeps a light trailing feel while walking.
pub const PIN_MOTION_COMPENSATION: f32 = 0.9;

/// Snap all pinned bones to `anchors` and place every secondary bone at its rest length
/// along its recorded rest direction from its parent with zero Verlet velocity (`prev = pos`).
///
/// Intended for initial placement and anchor teleport recovery so secondary chains do not
/// stretch across the world or collapse distinct strands onto a single line.
/// Non-finite anchor coordinates are ignored (keeping the bone's prior position while zeroing
/// its velocity).
pub fn snap_to_anchors(rig: &mut AvatarRigBuffer, anchors: &AvatarAnchorWorld) {
    let n = rig.bone_count();
    let px = &mut rig.pos_x;
    let py = &mut rig.pos_y;
    let pz = &mut rig.pos_z;
    let prev_x = &mut rig.prev_x;
    let prev_y = &mut rig.prev_y;
    let prev_z = &mut rig.prev_z;
    let parent = &rig.parent;
    let pin_anchor = &rig.pin_anchor;
    let rest_len = &rig.rest_len;
    let dir_x = &rig.rest_dir_x;
    let dir_y = &rig.rest_dir_y;
    let dir_z = &rig.rest_dir_z;

    for i in 0..n {
        let par = parent[i];
        if par == BONE_PINNED {
            if let Some(kind) = AvatarAnchorKind::from_discriminant(pin_anchor[i]) {
                if let Some(p) = anchors.get(kind) {
                    if p.iter().all(|v| v.is_finite()) {
                        px[i] = p[0];
                        py[i] = p[1];
                        pz[i] = p[2];
                    }
                }
            }
            prev_x[i] = px[i];
            prev_y[i] = py[i];
            prev_z[i] = pz[i];
            continue;
        }

        let a = par as usize;
        if a < n {
            let len = if rest_len[i].is_finite() && rest_len[i] >= 0.0 {
                rest_len[i]
            } else {
                0.0
            };
            let nx = px[a] + dir_x[i] * len;
            let ny = py[a] + dir_y[i] * len;
            let nz = pz[a] + dir_z[i] * len;
            if nx.is_finite() && ny.is_finite() && nz.is_finite() {
                px[i] = nx;
                py[i] = ny;
                pz[i] = nz;
            } else if px[a].is_finite() && py[a].is_finite() && pz[a].is_finite() {
                px[i] = px[a];
                py[i] = py[a];
                pz[i] = pz[a];
            }
        }
        prev_x[i] = px[i];
        prev_y[i] = py[i];
        prev_z[i] = pz[i];
    }
}

/// One local secondary-bone XPBD tick: Verlet predict → pin snap → rest-pose restore →
/// distance solve → stretch clamp → pin snap.
///
/// `dt` is clamped to [`MAX_STEP_DT`] (non-finite or `<= 0.0` is a no-op). `substeps` is
/// clamped to `1..=MAX_STEP_SUBSTEPS`. Non-finite `gravity` is treated as a fail-closed no-op.
/// Only the magnitude of `gravity` is used: each bone pulls along its own
/// [`super::SecondaryBoneDynamics::gravity_dir`] scaled by its `gravity_power`.
pub fn step(
    rig: &mut AvatarRigBuffer,
    anchors: &AvatarAnchorWorld,
    dt: f32,
    substeps: u32,
    gravity: [f32; 3],
) {
    if rig.bone_count() == 0
        || !dt.is_finite()
        || dt <= 0.0
        || !gravity.iter().all(|v| v.is_finite())
    {
        return;
    }
    let clamped_dt = dt.min(MAX_STEP_DT);
    let n_sub = substeps.clamp(1, MAX_STEP_SUBSTEPS);
    let sub_dt = clamped_dt / n_sub as f32;
    let gravity_mag =
        (gravity[0] * gravity[0] + gravity[1] * gravity[1] + gravity[2] * gravity[2]).sqrt();
    if !gravity_mag.is_finite() {
        // Squared components overflowed f32: fail-closed no-op rather than integrate `inf`.
        return;
    }
    let alpha_scale = if sub_dt > 0.0 {
        1.0 / (sub_dt * sub_dt)
    } else {
        0.0
    };

    compensate_pin_motion(rig, anchors);
    for _ in 0..n_sub {
        predict(rig, sub_dt, gravity_mag);
        snap_pins(rig, anchors);
        solve_restore(rig, sub_dt);
        solve_distances(rig, alpha_scale);
        clamp_stretch(rig);
        snap_pins(rig, anchors);
    }
}

/// Index of the pinned root bone that a secondary bone hangs from (`None` if the chain is broken).
fn root_pin_index(rig: &AvatarRigBuffer, i: usize) -> Option<usize> {
    let n = rig.bone_count();
    let mut cur = i;
    for _ in 0..n {
        let p = rig.parent[cur];
        if p == BONE_PINNED {
            return Some(cur);
        }
        let next = p as usize;
        if next >= n {
            return None;
        }
        cur = next;
    }
    None
}

/// Move each secondary bone with its pin's displacement this step, and shift its Verlet history
/// by the compensated share (see [`PIN_MOTION_COMPENSATION`]) so that the pin's translation is
/// not turned into a velocity kick.
fn compensate_pin_motion(rig: &mut AvatarRigBuffer, anchors: &AvatarAnchorWorld) {
    let n = rig.bone_count();
    for i in 0..n {
        if rig.parent[i] == BONE_PINNED {
            continue;
        }
        let Some(pin) = root_pin_index(rig, i) else {
            continue;
        };
        let Some(kind) = AvatarAnchorKind::from_discriminant(rig.pin_anchor[pin]) else {
            continue;
        };
        let Some(a) = anchors.get(kind) else {
            continue;
        };
        if !a.iter().all(|v| v.is_finite()) {
            continue;
        }
        // Carry `s` of the pin's displacement into both `pos` and `prev` so `pos - prev`
        // (substep velocity) is unchanged; the remaining `(1 - s)` lags naturally behind the pin.
        let s = PIN_MOTION_COMPENSATION;
        let dx = (a[0] - rig.pos_x[pin]) * s;
        let dy = (a[1] - rig.pos_y[pin]) * s;
        let dz = (a[2] - rig.pos_z[pin]) * s;
        if !(dx.is_finite() && dy.is_finite() && dz.is_finite()) {
            continue;
        }
        rig.pos_x[i] += dx;
        rig.pos_y[i] += dy;
        rig.pos_z[i] += dz;
        rig.prev_x[i] += dx;
        rig.prev_y[i] += dy;
        rig.prev_z[i] += dz;
    }
}

fn predict(rig: &mut AvatarRigBuffer, sub_dt: f32, gravity_mag: f32) {
    let dt2 = sub_dt * sub_dt;
    let n = rig.bone_count();
    let px = &mut rig.pos_x;
    let py = &mut rig.pos_y;
    let pz = &mut rig.pos_z;
    let prev_x = &mut rig.prev_x;
    let prev_y = &mut rig.prev_y;
    let prev_z = &mut rig.prev_z;
    let inv_mass = &rig.inv_mass;
    let parent = &rig.parent;
    let damping = &rig.damping;
    let gravity_power = &rig.gravity_power;
    let dir_x = &rig.gravity_dir_x;
    let dir_y = &rig.gravity_dir_y;
    let dir_z = &rig.gravity_dir_z;
    for i in 0..n {
        if parent[i] == BONE_PINNED || inv_mass[i] == 0.0 {
            continue;
        }
        // Fraction of velocity kept this substep; time-based so substep count does not change drag.
        let retain = if damping[i] == 0.0 {
            1.0
        } else {
            (1.0 - damping[i]).max(0.0).powf(sub_dt * DRAG_REFERENCE_HZ)
        };
        let accel = gravity_mag * gravity_power[i];
        let ax = accel * dir_x[i];
        let ay = accel * dir_y[i];
        let az = accel * dir_z[i];
        let cx = px[i];
        let cy = py[i];
        let cz = pz[i];
        let mut nx = cx + (cx - prev_x[i]) * retain + ax * dt2;
        let mut ny = cy + (cy - prev_y[i]) * retain + ay * dt2;
        let mut nz = cz + (cz - prev_z[i]) * retain + az * dt2;
        if !(nx.is_finite() && ny.is_finite() && nz.is_finite()) {
            nx = cx;
            ny = cy;
            nz = cz;
        }
        prev_x[i] = cx;
        prev_y[i] = cy;
        prev_z[i] = cz;
        px[i] = nx;
        py[i] = ny;
        pz[i] = nz;
    }
}

/// Soft point constraint pulling each secondary child toward its rest offset from its current
/// parent (`parent + rest_dir × rest_len`), with compliance `1 / restore_k`.
///
/// Steady state under a constant load `F` sits `F / restore_k` away from the rest target,
/// independent of `sub_dt`. Bones with `restore_k == 0` are unaffected.
fn solve_restore(rig: &mut AvatarRigBuffer, sub_dt: f32) {
    let n = rig.bone_count();
    let dt2 = sub_dt * sub_dt;
    let px = &mut rig.pos_x;
    let py = &mut rig.pos_y;
    let pz = &mut rig.pos_z;
    let parent = &rig.parent;
    let rest_len = &rig.rest_len;
    let dir_x = &rig.rest_dir_x;
    let dir_y = &rig.rest_dir_y;
    let dir_z = &rig.rest_dir_z;
    let restore_k = &rig.restore_k;
    for i in 0..n {
        let par = parent[i];
        let k = restore_k[i];
        if par == BONE_PINNED || k <= 0.0 {
            continue;
        }
        let a = par as usize;
        if a >= i {
            continue;
        }
        let tx = px[a] + dir_x[i] * rest_len[i];
        let ty = py[a] + dir_y[i] * rest_len[i];
        let tz = pz[a] + dir_z[i] * rest_len[i];
        // XPBD: w / (w + α̃) with w = 1 (child inverse mass) and α̃ = (1/k) / dt².
        let blend = 1.0 / (1.0 + 1.0 / (k * dt2));
        px[i] += (tx - px[i]) * blend;
        py[i] += (ty - py[i]) * blend;
        pz[i] += (tz - pz[i]) * blend;
    }
}

/// Pull each secondary child back inside [`MAX_SECONDARY_STRETCH_RATIO`] × rest length.
///
/// Parents are always pushed before children, so a single forward sweep over the child
/// moving only the child satisfies every link exactly and never disturbs an earlier link.
fn clamp_stretch(rig: &mut AvatarRigBuffer) {
    let n = rig.bone_count();
    let px = &mut rig.pos_x;
    let py = &mut rig.pos_y;
    let pz = &mut rig.pos_z;
    let parent = &rig.parent;
    let rest_len = &rig.rest_len;
    for i in 0..n {
        let par = parent[i];
        if par == BONE_PINNED {
            continue;
        }
        let a = par as usize;
        if a >= i {
            continue;
        }
        let dx = px[i] - px[a];
        let dy = py[i] - py[a];
        let dz = pz[i] - pz[a];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if !dist.is_finite() {
            continue;
        }
        let limit = (rest_len[i] * MAX_SECONDARY_STRETCH_RATIO).max(MIN_STRETCH_LIMIT_M);
        if dist <= limit {
            continue;
        }
        let s = limit / dist;
        px[i] = px[a] + dx * s;
        py[i] = py[a] + dy * s;
        pz[i] = pz[a] + dz * s;
    }
}

fn snap_pins(rig: &mut AvatarRigBuffer, anchors: &AvatarAnchorWorld) {
    let n = rig.bone_count();
    let px = &mut rig.pos_x;
    let py = &mut rig.pos_y;
    let pz = &mut rig.pos_z;
    let prev_x = &mut rig.prev_x;
    let prev_y = &mut rig.prev_y;
    let prev_z = &mut rig.prev_z;
    let parent = &rig.parent;
    let pin_anchor = &rig.pin_anchor;
    for i in 0..n {
        if parent[i] != BONE_PINNED {
            continue;
        }
        // Invalid discriminant: keep last pose (push_pinned rejects these;
        // defense in depth if SoA is ever patched by hand).
        let Some(kind) = AvatarAnchorKind::from_discriminant(pin_anchor[i]) else {
            continue;
        };
        let Some(p) = anchors.get(kind) else {
            continue;
        };
        // Non-finite anchor: keep last finite pin pose (do not yank to NaN).
        if !p.iter().all(|v| v.is_finite()) {
            continue;
        }
        px[i] = p[0];
        py[i] = p[1];
        pz[i] = p[2];
        prev_x[i] = p[0];
        prev_y[i] = p[1];
        prev_z[i] = p[2];
    }
}

fn solve_distances(rig: &mut AvatarRigBuffer, alpha_scale: f32) {
    let n = rig.bone_count();
    let px = &mut rig.pos_x;
    let py = &mut rig.pos_y;
    let pz = &mut rig.pos_z;
    let inv_mass = &rig.inv_mass;
    let parent = &rig.parent;
    let rest_len = &rig.rest_len;
    let compliance = &rig.compliance;
    // Two projection passes per substep (minimal path; coloring deferred).
    for _ in 0..2 {
        for (i, &par) in parent.iter().enumerate() {
            if par == BONE_PINNED {
                continue;
            }
            let a = par as usize;
            if a >= n {
                continue;
            }
            project_pair_slices(
                px,
                py,
                pz,
                inv_mass,
                rest_len,
                compliance,
                a,
                i,
                alpha_scale,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn project_pair_slices(
    px: &mut [f32],
    py: &mut [f32],
    pz: &mut [f32],
    inv_mass: &[f32],
    rest_len: &[f32],
    compliance: &[f32],
    a: usize,
    b: usize,
    alpha_scale: f32,
) {
    let rest = rest_len[b];
    let wa = inv_mass[a];
    let wb = inv_mass[b];
    if wa + wb == 0.0 {
        return;
    }
    let mut dx = px[a] - px[b];
    let mut dy = py[a] - py[b];
    let mut dz = pz[a] - pz[b];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    let dist = dist_sq.sqrt();
    if dist < 1e-8 {
        // Degenerate: prefer hang axis (sway bones sit under gravity).
        dx = 0.0;
        dy = -1.0;
        dz = 0.0;
    } else {
        let inv = 1.0 / dist;
        dx *= inv;
        dy *= inv;
        dz *= inv;
    }
    let c_err = dist - rest;
    let alpha = compliance[b] * alpha_scale;
    let denom = wa + wb + alpha;
    if denom == 0.0 {
        return;
    }
    let lambda = -c_err / denom;
    let corr_x = dx * lambda;
    let corr_y = dy * lambda;
    let corr_z = dz * lambda;
    if wa > 0.0 {
        let nx = px[a] + corr_x * wa;
        let ny = py[a] + corr_y * wa;
        let nz = pz[a] + corr_z * wa;
        if nx.is_finite() && ny.is_finite() && nz.is_finite() {
            px[a] = nx;
            py[a] = ny;
            pz[a] = nz;
        }
    }
    if wb > 0.0 {
        let nx = px[b] - corr_x * wb;
        let ny = py[b] - corr_y * wb;
        let nz = pz[b] - corr_z * wb;
        if nx.is_finite() && ny.is_finite() && nz.is_finite() {
            px[b] = nx;
            py[b] = ny;
            pz[b] = nz;
        }
    }
}
