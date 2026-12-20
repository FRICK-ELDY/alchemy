//! 3-axis ray hit-testing and single-pointer [`GizmoDrag`] session.

use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec3};

use super::snap::{
    collect_commit_entries, gizmo_frame, orthonormal_basis, GizmoAxis, GizmoCommitEntry, GizmoMode,
    GizmoSpace, GizmoTargetPose, SnapConfig,
};

/// Closest parameter `s` along an infinite axis line `(origin + dir * s)` to ray `(ray_origin + ray_dir * t)`.
/// Returns `Some((s, t, dist_sq))` when ray and axis are not near-parallel.
fn ray_axis_closest(
    ray_origin: Vec3,
    ray_dir: Vec3,
    axis_origin: Vec3,
    axis_dir: Vec3,
) -> Option<(f32, f32, f32)> {
    let rd = ray_dir.normalize_or_zero();
    let ad = axis_dir.normalize_or_zero();
    if rd.length_squared() < 0.5 || ad.length_squared() < 0.5 {
        return None;
    }
    let w0 = ray_origin - axis_origin;
    let a = rd.dot(rd);
    let b = rd.dot(ad);
    let c = ad.dot(ad);
    let d = rd.dot(w0);
    let e = ad.dot(w0);
    let denom = a * c - b * b;
    if denom.abs() < 1e-5 {
        return None;
    }
    let t = (b * e - c * d) / denom;
    let s = (a * e - b * d) / denom;
    let p_ray = ray_origin + rd * t;
    let p_axis = axis_origin + ad * s;
    let dist_sq = (p_ray - p_axis).length_squared();
    Some((s, t, dist_sq))
}

/// Intersect ray `(ray_origin + ray_dir * t)` with plane `(plane_origin, plane_normal)`.
fn ray_plane_intersect(
    ray_origin: Vec3,
    ray_dir: Vec3,
    plane_origin: Vec3,
    plane_normal: Vec3,
) -> Option<(Vec3, f32)> {
    let rd = ray_dir.normalize_or_zero();
    let pn = plane_normal.normalize_or_zero();
    let denom = rd.dot(pn);
    if denom.abs() < 1e-4 {
        return None;
    }
    let t = (plane_origin - ray_origin).dot(pn) / denom;
    if !t.is_finite() || t <= 0.0 {
        return None;
    }
    Some((ray_origin + rd * t, t))
}

/// Hit-test a 3D ray (Desktop mouse ray or OpenXR laser ray) against the Gizmo handles.
pub fn hit_test_gizmo(
    ray_origin: Vec3,
    ray_dir: Vec3,
    gizmo_origin: Vec3,
    gizmo_orient: Quat,
    mode: GizmoMode,
    gizmo_scale: f32,
) -> Option<GizmoAxis> {
    let rd = ray_dir.normalize_or_zero();
    if rd.length_squared() < 0.5 || !gizmo_scale.is_finite() || gizmo_scale <= 0.0 {
        return None;
    }
    match mode {
        GizmoMode::Translate | GizmoMode::Scale => {
            let mut best: Option<(GizmoAxis, f32)> = None;
            let seg_min = 0.12 * gizmo_scale;
            let seg_max = 1.12 * gizmo_scale;
            let hit_radius = 0.16 * gizmo_scale;
            let hit_radius_sq = hit_radius * hit_radius;
            for axis in GizmoAxis::ALL {
                let axis_dir = (gizmo_orient * axis.unit_vec()).normalize_or_zero();
                let Some((s, t, _)) = ray_axis_closest(ray_origin, rd, gizmo_origin, axis_dir)
                else {
                    continue;
                };
                if t <= 0.0 {
                    continue;
                }
                let s_clamped = s.clamp(seg_min, seg_max);
                let p_seg = gizmo_origin + axis_dir * s_clamped;
                // Recompute shortest distance from ray to clamped segment point.
                let t_proj = (p_seg - ray_origin).dot(rd);
                if t_proj <= 0.0 {
                    continue;
                }
                let p_ray = ray_origin + rd * t_proj;
                let dist_sq = (p_ray - p_seg).length_squared();
                if dist_sq <= hit_radius_sq {
                    let score = dist_sq + t_proj * 1e-4;
                    if best.is_none_or(|(_, b_score)| score < b_score) {
                        best = Some((axis, score));
                    }
                }
            }
            best.map(|(a, _)| a)
        }
        GizmoMode::Rotate => {
            let mut best: Option<(GizmoAxis, f32)> = None;
            let ring_r = 0.85 * gizmo_scale;
            let ring_tol = 0.15 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let normal = (gizmo_orient * axis.unit_vec()).normalize_or_zero();
                let Some((hit_p, t)) = ray_plane_intersect(ray_origin, rd, gizmo_origin, normal)
                else {
                    continue;
                };
                let radial_err = ((hit_p - gizmo_origin).length() - ring_r).abs();
                if radial_err <= ring_tol && best.is_none_or(|(_, bt)| t < bt) {
                    best = Some((axis, t));
                }
            }
            best.map(|(a, _)| a)
        }
    }
}

/// Active 3D Gizmo drag session (Desktop mouse or OpenXR laser).
#[derive(Clone, Debug)]
pub struct GizmoDrag {
    pub mode: GizmoMode,
    pub space: GizmoSpace,
    pub axis: GizmoAxis,
    pub pivot: Vec3,
    pub axis_dir: Vec3,
    pub gizmo_scale: f32,
    pub start_param: f32,
    pub prev_angle: f32,
    pub angle_lost: bool,
    pub accum_angle: f32,
    pub start_targets: Vec<GizmoTargetPose>,
    pub current_targets: Vec<GizmoTargetPose>,
}

impl GizmoDrag {
    /// Start a new drag on `axis` for `targets` from the initial pointer ray.
    pub fn begin(
        mode: GizmoMode,
        space: GizmoSpace,
        axis: GizmoAxis,
        targets: Vec<GizmoTargetPose>,
        ray_origin: Vec3,
        ray_dir: Vec3,
        gizmo_scale: f32,
    ) -> Option<Self> {
        let (pivot, orient) = gizmo_frame(&targets, space)?;
        let axis_dir = (orient * axis.unit_vec()).normalize_or_zero();
        if axis_dir.length_squared() < 0.5 {
            return None;
        }
        let (start_param, prev_angle) = match mode {
            GizmoMode::Translate | GizmoMode::Scale => {
                let (s, t, _) = ray_axis_closest(ray_origin, ray_dir, pivot, axis_dir)?;
                if !t.is_finite() || t <= 0.0 {
                    return None;
                }
                (s, 0.0)
            }
            GizmoMode::Rotate => {
                let angle = ray_ring_angle(ray_origin, ray_dir, pivot, axis_dir)?;
                (0.0, angle)
            }
        };
        let current_targets = targets.clone();
        Some(Self {
            mode,
            space,
            axis,
            pivot,
            axis_dir,
            gizmo_scale: gizmo_scale.max(0.1),
            start_param,
            prev_angle,
            angle_lost: false,
            accum_angle: 0.0,
            start_targets: targets,
            current_targets,
        })
    }

    /// Update the active drag with a new pointer ray and snap configuration.
    /// Returns `true` if `current_targets` changed.
    pub fn update(&mut self, ray_origin: Vec3, ray_dir: Vec3, snap: SnapConfig) -> bool {
        match self.mode {
            GizmoMode::Translate => {
                let Some((s, t, _)) =
                    ray_axis_closest(ray_origin, ray_dir, self.pivot, self.axis_dir)
                else {
                    return false;
                };
                if !t.is_finite() || t <= 0.0 {
                    return false;
                }
                let delta_s = snap.snap_distance((s - self.start_param).clamp(-50.0, 50.0));
                let delta = self.axis_dir * delta_s;
                for (cur, start) in self
                    .current_targets
                    .iter_mut()
                    .zip(self.start_targets.iter())
                {
                    cur.pos = [
                        start.pos[0] + delta.x as f64,
                        start.pos[1] + delta.y as f64,
                        start.pos[2] + delta.z as f64,
                    ];
                }
                true
            }
            GizmoMode::Rotate => {
                let Some(angle) = ray_ring_angle(ray_origin, ray_dir, self.pivot, self.axis_dir)
                else {
                    self.angle_lost = true;
                    return false;
                };
                if self.angle_lost {
                    // Resync cleanly without jumping after a grazing/behind-plane frame.
                    self.prev_angle = angle;
                    self.angle_lost = false;
                    return false;
                }
                let mut step = angle - self.prev_angle;
                if step > PI {
                    step -= TAU;
                } else if step < -PI {
                    step += TAU;
                }
                self.prev_angle = angle;
                self.accum_angle += step;
                let snapped_angle = snap.snap_angle_rad(self.accum_angle);
                let delta_q = Quat::from_axis_angle(self.axis_dir, snapped_angle);
                let multi = self.start_targets.len() > 1;
                for (cur, start) in self
                    .current_targets
                    .iter_mut()
                    .zip(self.start_targets.iter())
                {
                    let q = (delta_q * start.quat()).normalize();
                    cur.rot = [q.x, q.y, q.z, q.w];
                    if multi {
                        let rel = start.pos_vec3() - self.pivot;
                        let rotated = self.pivot + delta_q * rel;
                        cur.pos = [rotated.x as f64, rotated.y as f64, rotated.z as f64];
                    }
                }
                true
            }
            GizmoMode::Scale => {
                let Some((s, t, _)) =
                    ray_axis_closest(ray_origin, ray_dir, self.pivot, self.axis_dir)
                else {
                    return false;
                };
                if !t.is_finite() || t <= 0.0 {
                    return false;
                }
                let clamped_ds = (s - self.start_param).clamp(-50.0, 50.0);
                let raw_delta = clamped_ds / self.gizmo_scale;
                let factor = (1.0 + raw_delta).clamp(0.05, 25.0);
                let snapped_factor = snap.snap_scale(factor);
                let axis_idx = self.axis.index();
                let multi = self.start_targets.len() > 1;
                for (cur, start) in self
                    .current_targets
                    .iter_mut()
                    .zip(self.start_targets.iter())
                {
                    let mut sc = start.scale;
                    match self.space {
                        GizmoSpace::Local => {
                            sc[axis_idx] = snap.snap_scale(start.scale[axis_idx] * factor);
                        }
                        GizmoSpace::World => {
                            // Project world drag axis into the entity's local basis so rotated
                            // entities stretch along the visible world axis handle.
                            let local_w = (start.quat().inverse() * self.axis_dir).abs();
                            let w_sum = (local_w.x + local_w.y + local_w.z).max(1e-5);
                            let weights = [local_w.x / w_sum, local_w.y / w_sum, local_w.z / w_sum];
                            for i in 0..3 {
                                if weights[i] > 1e-4 {
                                    let axis_factor = 1.0 + (factor - 1.0) * weights[i];
                                    sc[i] = snap.snap_scale(start.scale[i] * axis_factor);
                                }
                            }
                        }
                    }
                    cur.scale = sc;
                    if multi {
                        let rel = start.pos_vec3() - self.pivot;
                        let along = rel.dot(self.axis_dir);
                        let new_pos =
                            start.pos_vec3() + self.axis_dir * (along * (snapped_factor - 1.0));
                        cur.pos = [new_pos.x as f64, new_pos.y as f64, new_pos.z as f64];
                    }
                }
                true
            }
        }
    }

    /// Finish the drag and collect all entities whose transform changed meaningfully.
    pub fn finish(self) -> Vec<GizmoCommitEntry> {
        collect_commit_entries(&self.start_targets, &self.current_targets)
    }
}

/// Angle of the ray/plane intersection around `axis_dir` at `pivot`.
fn ray_ring_angle(ray_origin: Vec3, ray_dir: Vec3, pivot: Vec3, axis_dir: Vec3) -> Option<f32> {
    let (hit_p, _) = ray_plane_intersect(ray_origin, ray_dir, pivot, axis_dir)?;
    let rel = hit_p - pivot;
    if rel.length_squared() < 1e-6 {
        return None;
    }
    let (u, v) = orthonormal_basis(axis_dir);
    Some(rel.dot(v).atan2(rel.dot(u)))
}
