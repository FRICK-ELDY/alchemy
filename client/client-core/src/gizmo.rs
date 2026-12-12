//! 3D Direct-Manipulation Gizmo & VR two-hand manipulation core (S14).
//!
//! Guarantees:
//! - Pure geometry/math core in `alchemy-client-core` (zero GPU / network / Instant; shared by Desktop & OpenXR)
//! - Distance-scaled 3-axis ray hit-testing for Translate (arrows), Rotate (rings), Scale (cubes)
//! - World / Local coordinate frame switching and deterministic Grid / Angle / Scale snapping
//! - Single-entity and multi-selection (up to `MAX_EDIT_BATCH_OPS`) batch transform preview & commit
//! - OpenXR two-hand grab uniform scale + rotation + midpoint move with snapping
//! - Single-draw-call colored triangle mesh generation for `wgpu_overlays::GizmoOverlay`
//!
//! Non-guarantees:
//! - GPU rendering (→ `surface/xr/wgpu_overlays.rs`)
//! - Wire scrub / edit signing & publishing (→ `spatial_lens/inspector_edit.rs`)
//! - Host-side authority arbitration (→ `host-server::live_edit`)

#![forbid(unsafe_code)]

use std::f32::consts::{PI, TAU};

use alchemy_protocol::scrub_dirty;
use glam::{Quat, Vec3};

/// Minimum valid uniform/axis scale matching host `edit.rs` / `scrub.rs`.
pub const GIZMO_SCALE_MIN: f32 = 0.01;
/// Maximum valid uniform/axis scale matching host `edit.rs` / `scrub.rs`.
pub const GIZMO_SCALE_MAX: f32 = 100.0;

/// Minimum displacement (m) to count as a meaningful Translate commit.
pub const GIZMO_POS_COMMIT_EPS: f64 = 1e-4;
/// Minimum rotation angle (rad) to count as a meaningful Rotate commit.
pub const GIZMO_ROT_COMMIT_EPS: f32 = 1e-3;
/// Minimum per-axis scale delta to count as a meaningful Scale commit.
pub const GIZMO_SCALE_COMMIT_EPS: f32 = 1e-3;

/// Grid snap presets in meters (`0.0` = Off).
pub const GRID_SNAP_PRESETS_M: &[f32] = &[0.0, 0.1, 0.25, 0.5, 1.0];
/// Angle snap presets in degrees (`0.0` = Off).
pub const ANGLE_SNAP_PRESETS_DEG: &[f32] = &[0.0, 15.0, 45.0];
/// Scale snap presets (`0.0` = Off).
pub const SCALE_SNAP_PRESETS: &[f32] = &[0.0, 0.1, 0.25];

/// Active 3D Gizmo manipulation mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GizmoMode {
    #[default]
    Translate,
    Rotate,
    Scale,
}

impl GizmoMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Translate => "Move",
            Self::Rotate => "Rot",
            Self::Scale => "Scale",
        }
    }
}

/// Gizmo coordinate frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GizmoSpace {
    #[default]
    World,
    Local,
}

impl GizmoSpace {
    pub fn label(self) -> &'static str {
        match self {
            Self::World => "World",
            Self::Local => "Local",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::World => Self::Local,
            Self::Local => Self::World,
        }
    }
}

/// Primary 3D manipulation axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoAxis {
    X,
    Y,
    Z,
}

impl GizmoAxis {
    pub const ALL: [GizmoAxis; 3] = [GizmoAxis::X, GizmoAxis::Y, GizmoAxis::Z];

    #[inline]
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    #[inline]
    pub fn unit_vec(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
        }
    }

    #[inline]
    pub fn color(self, highlighted: bool) -> [f32; 4] {
        if highlighted {
            return [1.0, 0.92, 0.20, 0.98];
        }
        match self {
            Self::X => [0.95, 0.24, 0.24, 0.94],
            Self::Y => [0.22, 0.88, 0.34, 0.94],
            Self::Z => [0.24, 0.56, 0.98, 0.94],
        }
    }
}

/// Grid / Angle / Scale snapping configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SnapConfig {
    /// Translation snap step in meters (`0.0` = disabled).
    pub grid_step_m: f32,
    /// Rotation snap step in degrees (`0.0` = disabled).
    pub angle_step_deg: f32,
    /// Scale snap step (`0.0` = disabled).
    pub scale_step: f32,
}

impl SnapConfig {
    pub fn cycle_for_mode(&mut self, mode: GizmoMode) {
        match mode {
            GizmoMode::Translate => {
                self.grid_step_m = next_preset(self.grid_step_m, GRID_SNAP_PRESETS_M);
            }
            GizmoMode::Rotate => {
                self.angle_step_deg = next_preset(self.angle_step_deg, ANGLE_SNAP_PRESETS_DEG);
            }
            GizmoMode::Scale => {
                self.scale_step = next_preset(self.scale_step, SCALE_SNAP_PRESETS);
            }
        }
    }

    /// Zero-allocation static badge label for the active Gizmo mode's snap step.
    pub fn badge_label(&self, mode: GizmoMode) -> &'static str {
        match mode {
            GizmoMode::Translate => {
                if self.grid_step_m <= 0.0 {
                    "Snap:Off"
                } else if (self.grid_step_m - 0.1).abs() < 1e-4 {
                    "Snap:0.10m"
                } else if (self.grid_step_m - 0.25).abs() < 1e-4 {
                    "Snap:0.25m"
                } else if (self.grid_step_m - 0.5).abs() < 1e-4 {
                    "Snap:0.50m"
                } else if (self.grid_step_m - 1.0).abs() < 1e-4 {
                    "Snap:1.00m"
                } else {
                    "Snap:On"
                }
            }
            GizmoMode::Rotate => {
                if self.angle_step_deg <= 0.0 {
                    "Snap:Off"
                } else if (self.angle_step_deg - 15.0).abs() < 1e-4 {
                    "Snap:15d"
                } else if (self.angle_step_deg - 45.0).abs() < 1e-4 {
                    "Snap:45d"
                } else {
                    "Snap:On"
                }
            }
            GizmoMode::Scale => {
                if self.scale_step <= 0.0 {
                    "Snap:Off"
                } else if (self.scale_step - 0.1).abs() < 1e-4 {
                    "Snap:0.10x"
                } else if (self.scale_step - 0.25).abs() < 1e-4 {
                    "Snap:0.25x"
                } else {
                    "Snap:On"
                }
            }
        }
    }

    #[inline]
    pub fn snap_distance(&self, value: f32) -> f32 {
        snap_scalar(value, self.grid_step_m)
    }

    #[inline]
    pub fn snap_angle_rad(&self, rad: f32) -> f32 {
        if self.angle_step_deg <= 0.0 || !self.angle_step_deg.is_finite() {
            return rad;
        }
        let step_rad = self.angle_step_deg.to_radians();
        snap_scalar(rad, step_rad)
    }

    #[inline]
    pub fn snap_scale(&self, value: f32) -> f32 {
        let snapped = snap_scalar(value, self.scale_step);
        snapped.clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX)
    }
}

fn next_preset(current: f32, presets: &[f32]) -> f32 {
    if presets.is_empty() {
        return 0.0;
    }
    let idx = presets
        .iter()
        .position(|&p| (p - current).abs() < 1e-4)
        .unwrap_or(0);
    presets[(idx + 1) % presets.len()]
}

#[inline]
pub fn snap_scalar(value: f32, step: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    if step <= 0.0 || !step.is_finite() {
        return value;
    }
    (value / step).round() * step
}

/// World-space TRS snapshot for one selected entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GizmoTargetPose {
    pub entity_id: u32,
    pub pos: [f64; 3],
    pub rot: [f32; 4],
    pub scale: [f32; 3],
}

impl GizmoTargetPose {
    #[inline]
    pub fn pos_vec3(&self) -> Vec3 {
        Vec3::new(self.pos[0] as f32, self.pos[1] as f32, self.pos[2] as f32)
    }

    #[inline]
    pub fn quat(&self) -> Quat {
        let q = Quat::from_xyzw(self.rot[0], self.rot[1], self.rot[2], self.rot[3]);
        if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            Quat::IDENTITY
        }
    }
}

/// Completed drag/two-hand manipulation result ready to commit via `…/edit`.
#[derive(Clone, Debug, PartialEq)]
pub struct GizmoCommitEntry {
    pub entity_id: u32,
    pub before: GizmoTargetPose,
    pub after: GizmoTargetPose,
    pub pos_dirty: bool,
    pub rot_dirty: bool,
    pub scale_dirty: bool,
}

/// Distance-proportional world size of the Gizmo so handles stay ergonomic at any distance.
#[inline]
pub fn gizmo_scale_for_distance(camera_pos: Vec3, gizmo_origin: Vec3) -> f32 {
    let d = (camera_pos - gizmo_origin).length();
    if !d.is_finite() {
        return 0.45;
    }
    (d.clamp(0.8, 28.0) * 0.16).clamp(0.16, 3.6)
}

/// Compute the gizmo pivot (centroid) and frame orientation for a set of selected targets.
pub fn gizmo_frame(targets: &[GizmoTargetPose], space: GizmoSpace) -> Option<(Vec3, Quat)> {
    if targets.is_empty() {
        return None;
    }
    let mut sum = [0.0f64; 3];
    let mut count = 0usize;
    let mut first_orient: Option<Quat> = None;
    for t in targets {
        if !t.pos.iter().all(|v| v.is_finite()) {
            continue;
        }
        sum[0] += t.pos[0];
        sum[1] += t.pos[1];
        sum[2] += t.pos[2];
        if first_orient.is_none() {
            first_orient = Some(t.quat());
        }
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let inv = 1.0 / (count as f64);
    let pivot = Vec3::new(
        (sum[0] * inv) as f32,
        (sum[1] * inv) as f32,
        (sum[2] * inv) as f32,
    );
    if !pivot.is_finite() {
        return None;
    }
    let orient = match space {
        GizmoSpace::World => Quat::IDENTITY,
        GizmoSpace::Local => first_orient.unwrap_or(Quat::IDENTITY),
    };
    Some((pivot, orient))
}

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

#[inline]
fn orthonormal_basis(n: Vec3) -> (Vec3, Vec3) {
    let ref_v = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let u = n.cross(ref_v).normalize_or_zero();
    let v = n.cross(u).normalize_or_zero();
    (u, v)
}

/// OpenXR two-hand direct manipulation state (both grips held simultaneously · S14).
///
/// Computes midpoint translation, two-hand chord twist/aim rotation, and distance-ratio
/// uniform scale for one or more selected entities.
#[derive(Clone, Debug)]
pub struct TwoHandManipState {
    pub start_mid: Vec3,
    pub prev_chord: Vec3,
    pub accum_rot: Quat,
    pub start_dist: f32,
    pub start_targets: Vec<GizmoTargetPose>,
    pub current_targets: Vec<GizmoTargetPose>,
}

impl TwoHandManipState {
    /// Start two-hand manipulation when both hand positions are valid and separated by >= 3 cm.
    pub fn begin(left_pos: Vec3, right_pos: Vec3, targets: Vec<GizmoTargetPose>) -> Option<Self> {
        if targets.is_empty() || !left_pos.is_finite() || !right_pos.is_finite() {
            return None;
        }
        let chord = right_pos - left_pos;
        let dist = chord.length();
        if dist < 0.03 {
            return None;
        }
        let start_mid = (left_pos + right_pos) * 0.5;
        let current_targets = targets.clone();
        Some(Self {
            start_mid,
            prev_chord: chord / dist,
            accum_rot: Quat::IDENTITY,
            start_dist: dist,
            start_targets: targets,
            current_targets,
        })
    }

    /// Update two-hand transform from current left/right hand positions and snap settings.
    pub fn update(&mut self, left_pos: Vec3, right_pos: Vec3, snap: SnapConfig) -> bool {
        if !left_pos.is_finite() || !right_pos.is_finite() {
            return false;
        }
        let chord = right_pos - left_pos;
        let dist = chord.length();
        if dist < 0.03 {
            return false;
        }
        let cur_dir = chord / dist;
        let raw_ratio = (dist / self.start_dist).clamp(0.05, 20.0);
        let scale_ratio = if snap.scale_step > 0.0 {
            snap_scalar(raw_ratio, snap.scale_step)
                .max(snap.scale_step)
                .clamp(0.05, 20.0)
        } else {
            raw_ratio
        };

        // Incremental chord rotation avoids 180-degree antiparallel axis flip discontinuities.
        let dot = self.prev_chord.dot(cur_dir).clamp(-1.0, 1.0);
        let step_rot = if dot < -0.999 {
            let (u, _) = orthonormal_basis(self.prev_chord);
            Quat::from_axis_angle(u, PI)
        } else {
            Quat::from_rotation_arc(self.prev_chord, cur_dir)
        };
        if step_rot.is_finite() {
            self.accum_rot = (step_rot * self.accum_rot).normalize();
            self.prev_chord = cur_dir;
        }
        let (rot_axis, raw_angle) = self.accum_rot.to_axis_angle();
        let snapped_angle = snap.snap_angle_rad(raw_angle);
        let delta_rot = if rot_axis.is_finite() && rot_axis.length_squared() > 0.5 {
            Quat::from_axis_angle(rot_axis.normalize(), snapped_angle)
        } else {
            Quat::IDENTITY
        };

        let mid = (left_pos + right_pos) * 0.5;
        let raw_delta_mid = mid - self.start_mid;
        let delta_mid = Vec3::new(
            snap.snap_distance(raw_delta_mid.x),
            snap.snap_distance(raw_delta_mid.y),
            snap.snap_distance(raw_delta_mid.z),
        );

        for (cur, start) in self
            .current_targets
            .iter_mut()
            .zip(self.start_targets.iter())
        {
            let rel = start.pos_vec3() - self.start_mid;
            let new_pos = self.start_mid + delta_mid + delta_rot * (rel * scale_ratio);
            cur.pos = [new_pos.x as f64, new_pos.y as f64, new_pos.z as f64];

            let q = (delta_rot * start.quat()).normalize();
            cur.rot = [q.x, q.y, q.z, q.w];

            cur.scale = [
                (start.scale[0] * scale_ratio).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX),
                (start.scale[1] * scale_ratio).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX),
                (start.scale[2] * scale_ratio).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX),
            ];
        }
        true
    }

    /// Finish two-hand manipulation and return all changed entities ready for Commit.
    pub fn finish(self) -> Vec<GizmoCommitEntry> {
        collect_commit_entries(&self.start_targets, &self.current_targets)
    }
}

fn collect_commit_entries(
    before: &[GizmoTargetPose],
    after: &[GizmoTargetPose],
) -> Vec<GizmoCommitEntry> {
    let mut out = Vec::with_capacity(before.len());
    for (&b, &a) in before.iter().zip(after.iter()) {
        let pos_dirty = (0..3).any(|i| (a.pos[i] - b.pos[i]).abs() > GIZMO_POS_COMMIT_EPS);
        let q_dot = b.quat().dot(a.quat()).abs().clamp(0.0, 1.0);
        let rot_dirty = 2.0 * q_dot.acos() > GIZMO_ROT_COMMIT_EPS;
        let scale_dirty = (0..3).any(|i| (a.scale[i] - b.scale[i]).abs() > GIZMO_SCALE_COMMIT_EPS);
        if pos_dirty || rot_dirty || scale_dirty {
            out.push(GizmoCommitEntry {
                entity_id: b.entity_id,
                before: b,
                after: a,
                pos_dirty,
                rot_dirty,
                scale_dirty,
            });
        }
    }
    out
}

/// Single colored vertex for `wgpu_overlays::GizmoOverlay` (triangle list).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GizmoVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

/// CPU-built triangle mesh for a 3D Gizmo + optional multi-selection highlight markers.
#[derive(Clone, Debug, Default)]
pub struct GizmoMeshData {
    pub vertices: Vec<GizmoVertex>,
    pub indices: Vec<u32>,
    /// Monotonic generation stamped on rebuild so GPU overlay can skip redundant buffer writes.
    pub generation: u64,
}

impl GizmoMeshData {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Build the 3D triangle mesh for the Gizmo at `(origin, orient, scale)` in `mode`,
/// plus small cyan diamond markers on secondary multi-selected entities.
#[cfg(test)]
pub fn build_gizmo_mesh(
    origin: Vec3,
    orient: Quat,
    mode: GizmoMode,
    gizmo_scale: f32,
    highlighted: Option<GizmoAxis>,
    secondary_markers: &[Vec3],
) -> GizmoMeshData {
    let mut mesh = GizmoMeshData {
        vertices: Vec::with_capacity(512),
        indices: Vec::with_capacity(1024),
        generation: 1,
    };
    build_gizmo_mesh_into(
        &mut mesh,
        origin,
        orient,
        mode,
        gizmo_scale,
        highlighted,
        secondary_markers,
    );
    mesh
}

/// Populate `mesh` in place (clearing prior geometry while reusing heap capacity).
pub fn build_gizmo_mesh_into(
    mesh: &mut GizmoMeshData,
    origin: Vec3,
    orient: Quat,
    mode: GizmoMode,
    gizmo_scale: f32,
    highlighted: Option<GizmoAxis>,
    secondary_markers: &[Vec3],
) {
    mesh.vertices.clear();
    mesh.indices.clear();
    if !origin.is_finite() || !orient.is_finite() || !gizmo_scale.is_finite() || gizmo_scale <= 0.0
    {
        return;
    }

    // Small white center pivot cube so origin is clearly anchored.
    push_box(
        mesh,
        origin,
        orient,
        Vec3::splat(0.06 * gizmo_scale),
        [0.96, 0.96, 0.98, 0.95],
    );

    match mode {
        GizmoMode::Translate => {
            let shaft_r = 0.028 * gizmo_scale;
            let shaft_len = 0.82 * gizmo_scale;
            let head_r = 0.085 * gizmo_scale;
            let head_len = 0.24 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let dir = (orient * axis.unit_vec()).normalize_or_zero();
                let color = axis.color(highlighted == Some(axis));
                push_prism_segment(
                    mesh,
                    origin + dir * (0.06 * gizmo_scale),
                    origin + dir * shaft_len,
                    shaft_r,
                    color,
                );
                push_cone(mesh, origin + dir * shaft_len, dir, head_r, head_len, color);
            }
        }
        GizmoMode::Rotate => {
            let ring_r = 0.85 * gizmo_scale;
            let tube_r = 0.026 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let normal = (orient * axis.unit_vec()).normalize_or_zero();
                let color = axis.color(highlighted == Some(axis));
                push_ring(mesh, origin, normal, ring_r, tube_r, 32, color);
            }
        }
        GizmoMode::Scale => {
            let shaft_r = 0.028 * gizmo_scale;
            let shaft_len = 0.84 * gizmo_scale;
            let tip_half = 0.075 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let dir = (orient * axis.unit_vec()).normalize_or_zero();
                let color = axis.color(highlighted == Some(axis));
                push_prism_segment(
                    mesh,
                    origin + dir * (0.06 * gizmo_scale),
                    origin + dir * shaft_len,
                    shaft_r,
                    color,
                );
                push_box(
                    mesh,
                    origin + dir * (shaft_len + tip_half),
                    orient,
                    Vec3::splat(tip_half),
                    color,
                );
            }
        }
    }

    // Secondary multi-select markers (bright cyan cubes at each selected entity center).
    let marker_half = Vec3::splat(0.055 * gizmo_scale);
    for &p in secondary_markers {
        if p.is_finite() {
            push_box(
                mesh,
                p,
                Quat::IDENTITY,
                marker_half,
                [0.20, 0.92, 1.0, 0.92],
            );
        }
    }
}

fn push_prism_segment(mesh: &mut GizmoMeshData, a: Vec3, b: Vec3, radius: f32, color: [f32; 4]) {
    let dir = (b - a).normalize_or_zero();
    if dir.length_squared() < 0.5 {
        return;
    }
    let (u, v) = orthonormal_basis(dir);
    let base = mesh.vertices.len() as u32;
    let offsets = [u * radius, v * radius, -u * radius, -v * radius];
    for &off in &offsets {
        mesh.vertices.push(GizmoVertex {
            pos: (a + off).to_array(),
            color,
        });
    }
    for &off in &offsets {
        mesh.vertices.push(GizmoVertex {
            pos: (b + off).to_array(),
            color,
        });
    }
    for i in 0..4u32 {
        let next = (i + 1) % 4;
        let a0 = base + i;
        let a1 = base + next;
        let b0 = base + 4 + i;
        let b1 = base + 4 + next;
        mesh.indices.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
    }
}

fn push_cone(
    mesh: &mut GizmoMeshData,
    base_center: Vec3,
    dir: Vec3,
    radius: f32,
    height: f32,
    color: [f32; 4],
) {
    let (u, v) = orthonormal_basis(dir);
    let sides = 8u32;
    let base_idx = mesh.vertices.len() as u32;
    let tip = base_center + dir * height;
    mesh.vertices.push(GizmoVertex {
        pos: tip.to_array(),
        color,
    });
    mesh.vertices.push(GizmoVertex {
        pos: base_center.to_array(),
        color,
    });
    for i in 0..sides {
        let ang = (i as f32 / sides as f32) * TAU;
        let p = base_center + (u * ang.cos() + v * ang.sin()) * radius;
        mesh.vertices.push(GizmoVertex {
            pos: p.to_array(),
            color,
        });
    }
    let tip_idx = base_idx;
    let center_idx = base_idx + 1;
    let ring_start = base_idx + 2;
    for i in 0..sides {
        let r0 = ring_start + i;
        let r1 = ring_start + ((i + 1) % sides);
        mesh.indices.extend_from_slice(&[tip_idx, r0, r1]);
        mesh.indices.extend_from_slice(&[center_idx, r1, r0]);
    }
}

fn push_ring(
    mesh: &mut GizmoMeshData,
    center: Vec3,
    normal: Vec3,
    radius: f32,
    tube_r: f32,
    segments: u32,
    color: [f32; 4],
) {
    let (u, v) = orthonormal_basis(normal);
    for i in 0..segments {
        let a0 = (i as f32 / segments as f32) * TAU;
        let a1 = ((i + 1) as f32 / segments as f32) * TAU;
        let p0 = center + (u * a0.cos() + v * a0.sin()) * radius;
        let p1 = center + (u * a1.cos() + v * a1.sin()) * radius;
        push_prism_segment(mesh, p0, p1, tube_r, color);
    }
}

fn push_box(mesh: &mut GizmoMeshData, center: Vec3, orient: Quat, half: Vec3, color: [f32; 4]) {
    let base = mesh.vertices.len() as u32;
    let corners = [
        Vec3::new(-half.x, -half.y, -half.z),
        Vec3::new(half.x, -half.y, -half.z),
        Vec3::new(half.x, half.y, -half.z),
        Vec3::new(-half.x, half.y, -half.z),
        Vec3::new(-half.x, -half.y, half.z),
        Vec3::new(half.x, -half.y, half.z),
        Vec3::new(half.x, half.y, half.z),
        Vec3::new(-half.x, half.y, half.z),
    ];
    for c in corners {
        let p = center + orient * c;
        mesh.vertices.push(GizmoVertex {
            pos: p.to_array(),
            color,
        });
    }
    const FACES: [[u32; 6]; 6] = [
        [0, 2, 1, 0, 3, 2],
        [4, 5, 6, 4, 6, 7],
        [0, 1, 5, 0, 5, 4],
        [2, 3, 7, 2, 7, 6],
        [0, 4, 7, 0, 7, 3],
        [1, 2, 6, 1, 6, 5],
    ];
    for f in FACES {
        for &idx in &f {
            mesh.indices.push(base + idx);
        }
    }
}

/// Minimum interval between volatile 3D Gizmo / two-hand `…/scrub` puts (S14).
///
/// `33` ms ≈ 30 Hz (`1000/30` truncated). No `std::time::Instant` in client-core.
pub const GIZMO_SCRUB_PUT_MIN_MS: u64 = 33;

/// Pure command emitted by [`GizmoRuntime`] for the transport layer to dispatch (S14).
#[derive(Clone, Debug, PartialEq)]
pub enum GizmoCommand {
    /// Throttled volatile Transform preview on `…/scrub` while dragging / two-hand holding.
    VolatileScrub {
        entity_id: u32,
        pos: [f64; 3],
        rot: [f64; 4],
        scale: [f64; 3],
        dirty_mask: u32,
    },
    /// Final atomic transform commit on release via `…/edit`.
    Commit(Vec<GizmoCommitEntry>),
}

/// Key identifying whether the cached 3D Gizmo mesh needs rebuilding.
#[derive(Clone, Debug, PartialEq)]
struct GizmoMeshCacheKey {
    origin: [u32; 3],
    orient: [u32; 4],
    mode: GizmoMode,
    scale_bits: u32,
    highlighted: Option<GizmoAxis>,
    secondary_hash: u64,
}

/// Device-agnostic 3D Gizmo & OpenXR two-hand runtime state machine (S14).
#[derive(Debug, Default)]
pub struct GizmoRuntime {
    pub hovered_axis: Option<GizmoAxis>,
    pub drag: Option<GizmoDrag>,
    pub two_hand: Option<TwoHandManipState>,
    primary_was_down: bool,
    two_hand_was_down: bool,
    last_scrub_put_ms: Option<u64>,
    mesh_scratch: std::sync::Arc<GizmoMeshData>,
    secondary_scratch: Vec<Vec3>,
    last_mesh_key: Option<GizmoMeshCacheKey>,
    mesh_gen: u64,
}

impl GizmoRuntime {
    /// True while either a single-pointer Gizmo drag or VR two-hand manipulation is active.
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.two_hand.is_some()
    }

    /// True if hovering a Gizmo handle or actively dragging / two-hand manipulating (suppresses world Grab).
    #[inline]
    pub fn captures_pointer(&self) -> bool {
        self.drag.is_some() || self.two_hand.is_some() || self.hovered_axis.is_some()
    }

    /// Cancel any active drag / two-hand manipulation without emitting a Commit.
    pub fn cancel(&mut self) {
        self.drag = None;
        self.two_hand = None;
        self.hovered_axis = None;
    }

    /// Tick single-pointer 3D Gizmo hover / drag / release (Desktop mouse ray or OpenXR laser).
    ///
    /// - `hard_blocked`: Dash / Context Radial / HeldGrab — immediately ends any active drag.
    /// - `hover_blocked`: Lens UI panel hit — blocks starting a new hover/drag without aborting
    ///   an already-active drag if the ray grazes the panel edge.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_pointer(
        &mut self,
        targets: &[GizmoTargetPose],
        mode: GizmoMode,
        space: GizmoSpace,
        snap: SnapConfig,
        camera_world_pos: Vec3,
        world_ray: Option<(Vec3, Vec3)>,
        primary_down: bool,
        hard_blocked: bool,
        hover_blocked: bool,
        now_ms: u64,
    ) -> Vec<GizmoCommand> {
        let primary_rising = primary_down && !self.primary_was_down;
        self.primary_was_down = primary_down;

        if self.two_hand.is_some() {
            self.hovered_axis = None;
            return Vec::new();
        }

        if let Some(drag) = self.drag.as_mut() {
            if !primary_down || hard_blocked {
                let finished = self.drag.take().expect("drag present");
                let entries = finished.finish();
                self.last_scrub_put_ms = None;
                return if entries.is_empty() {
                    Vec::new()
                } else {
                    vec![GizmoCommand::Commit(entries)]
                };
            }
            if let Some((ro, rd)) = world_ray {
                if drag.update(ro, rd, snap) && should_emit_scrub(self.last_scrub_put_ms, now_ms) {
                    self.last_scrub_put_ms = Some(now_ms);
                    let multi = drag.current_targets.len() > 1;
                    return emit_scrub_commands(
                        &drag.current_targets,
                        dirty_mask_for_drag(drag.mode, multi),
                    );
                }
            }
            return Vec::new();
        }

        if hard_blocked || hover_blocked || targets.is_empty() {
            self.hovered_axis = None;
            return Vec::new();
        }
        let Some((ro, rd)) = world_ray else {
            self.hovered_axis = None;
            return Vec::new();
        };
        let Some((pivot, orient)) = gizmo_frame(targets, space) else {
            self.hovered_axis = None;
            return Vec::new();
        };
        let scale = gizmo_scale_for_distance(camera_world_pos, pivot);
        let hit = hit_test_gizmo(ro, rd, pivot, orient, mode, scale);
        self.hovered_axis = hit;
        if primary_rising {
            if let Some(axis) = hit {
                self.drag = GizmoDrag::begin(mode, space, axis, targets.to_vec(), ro, rd, scale);
                self.last_scrub_put_ms = None;
            }
        }
        Vec::new()
    }

    /// Tick OpenXR two-hand direct manipulation (both grips held simultaneously).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_two_hand(
        &mut self,
        targets: &[GizmoTargetPose],
        snap: SnapConfig,
        left_world_pos: Option<Vec3>,
        right_world_pos: Option<Vec3>,
        both_grab_down: bool,
        blocked_by_ui: bool,
        now_ms: u64,
    ) -> Vec<GizmoCommand> {
        let rising = both_grab_down && !self.two_hand_was_down;
        self.two_hand_was_down = both_grab_down;

        if let Some(manip) = self.two_hand.as_mut() {
            if !both_grab_down || blocked_by_ui {
                let finished = self.two_hand.take().expect("two_hand present");
                let entries = finished.finish();
                self.last_scrub_put_ms = None;
                return if entries.is_empty() {
                    Vec::new()
                } else {
                    vec![GizmoCommand::Commit(entries)]
                };
            }
            if let (Some(lp), Some(rp)) = (left_world_pos, right_world_pos) {
                if manip.update(lp, rp, snap) && should_emit_scrub(self.last_scrub_put_ms, now_ms) {
                    self.last_scrub_put_ms = Some(now_ms);
                    return emit_scrub_commands(&manip.current_targets, scrub_dirty::ANY);
                }
            }
            return Vec::new();
        }

        if rising && !blocked_by_ui && !targets.is_empty() {
            if let (Some(lp), Some(rp)) = (left_world_pos, right_world_pos) {
                if let Some(manip) = TwoHandManipState::begin(lp, rp, targets.to_vec()) {
                    // Two-hand manipulation supersedes any single-pointer Gizmo drag.
                    self.drag = None;
                    self.hovered_axis = None;
                    self.two_hand = Some(manip);
                    self.last_scrub_put_ms = None;
                }
            }
        }
        Vec::new()
    }

    /// Build or reuse the cached 3D Gizmo overlay mesh for the current frame (zero-alloc steady path).
    pub fn build_mesh(
        &mut self,
        targets: &[GizmoTargetPose],
        mode: GizmoMode,
        space: GizmoSpace,
        camera_world_pos: Vec3,
    ) -> Option<&GizmoMeshData> {
        let active_targets: &[GizmoTargetPose] = if let Some(d) = self.drag.as_ref() {
            &d.current_targets
        } else if let Some(m) = self.two_hand.as_ref() {
            &m.current_targets
        } else {
            targets
        };
        let (pivot, orient) = gizmo_frame(active_targets, space)?;
        let scale = gizmo_scale_for_distance(camera_world_pos, pivot);
        let highlighted = self.drag.as_ref().map(|d| d.axis).or(self.hovered_axis);

        self.secondary_scratch.clear();
        let mut sec_hash: u64 = 0xcbf2_9ce4_8422_2325;
        if active_targets.len() > 1 {
            for t in active_targets {
                let p = t.pos_vec3();
                self.secondary_scratch.push(p);
                for c in p.to_array() {
                    sec_hash ^= u64::from(c.to_bits());
                    sec_hash = sec_hash.wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        let key = GizmoMeshCacheKey {
            origin: [pivot.x.to_bits(), pivot.y.to_bits(), pivot.z.to_bits()],
            orient: [
                orient.x.to_bits(),
                orient.y.to_bits(),
                orient.z.to_bits(),
                orient.w.to_bits(),
            ],
            mode,
            scale_bits: scale.to_bits(),
            highlighted,
            secondary_hash: sec_hash,
        };
        if self.last_mesh_key.as_ref() != Some(&key) {
            let mesh_mut = std::sync::Arc::make_mut(&mut self.mesh_scratch);
            build_gizmo_mesh_into(
                mesh_mut,
                pivot,
                orient,
                mode,
                scale,
                highlighted,
                &self.secondary_scratch,
            );
            self.mesh_gen = self.mesh_gen.wrapping_add(1).max(1);
            mesh_mut.generation = self.mesh_gen;
            self.last_mesh_key = Some(key);
        }
        (!self.mesh_scratch.is_empty()).then_some(self.mesh_scratch.as_ref())
    }

    /// Borrow the most recently built Gizmo mesh without copying (Desktop zero-copy · S14).
    #[inline]
    pub fn cached_mesh(&self) -> Option<&GizmoMeshData> {
        (!self.mesh_scratch.is_empty()).then_some(self.mesh_scratch.as_ref())
    }

    /// Share the most recently built Gizmo mesh via cheap `Arc::clone` (OpenXR zero-copy · S14).
    #[inline]
    pub fn cached_mesh_arc(&self) -> Option<std::sync::Arc<GizmoMeshData>> {
        (!self.mesh_scratch.is_empty()).then(|| std::sync::Arc::clone(&self.mesh_scratch))
    }
}

fn should_emit_scrub(last_scrub_put_ms: Option<u64>, now_ms: u64) -> bool {
    last_scrub_put_ms.is_none_or(|prev| now_ms.saturating_sub(prev) >= GIZMO_SCRUB_PUT_MIN_MS)
}

fn dirty_mask_for_drag(mode: GizmoMode, multi: bool) -> u32 {
    const POS_ALL: u32 = scrub_dirty::X | scrub_dirty::Y | scrub_dirty::Z;
    const SCALE_ALL: u32 = scrub_dirty::SCALE_X | scrub_dirty::SCALE_Y | scrub_dirty::SCALE_Z;
    match mode {
        GizmoMode::Translate => POS_ALL,
        GizmoMode::Rotate => {
            if multi {
                POS_ALL | scrub_dirty::ROT
            } else {
                scrub_dirty::ROT
            }
        }
        GizmoMode::Scale => {
            if multi {
                POS_ALL | SCALE_ALL
            } else {
                SCALE_ALL
            }
        }
    }
}

fn emit_scrub_commands(targets: &[GizmoTargetPose], dirty_mask: u32) -> Vec<GizmoCommand> {
    targets
        .iter()
        .filter(|t| t.entity_id != 0)
        .map(|t| GizmoCommand::VolatileScrub {
            entity_id: t.entity_id,
            pos: t.pos,
            rot: [
                t.rot[0] as f64,
                t.rot[1] as f64,
                t.rot[2] as f64,
                t.rot[3] as f64,
            ],
            scale: [t.scale[0] as f64, t.scale[1] as f64, t.scale[2] as f64],
            dirty_mask,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(id: u32, x: f64, y: f64, z: f64) -> GizmoTargetPose {
        GizmoTargetPose {
            entity_id: id,
            pos: [x, y, z],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        }
    }

    #[test]
    fn hit_test_translate_and_scale_pick_correct_axis() {
        let origin = Vec3::new(0.0, 1.0, 0.0);
        let scale = 1.0;
        // Ray aiming directly at +X arrow midpoint (0.6, 1.0, 0.0) from camera at (0.6, 1.0, 4.0)
        let hit_x = hit_test_gizmo(
            Vec3::new(0.6, 1.0, 4.0),
            Vec3::NEG_Z,
            origin,
            Quat::IDENTITY,
            GizmoMode::Translate,
            scale,
        );
        assert_eq!(hit_x, Some(GizmoAxis::X));

        // Ray aiming at +Y cube midpoint (0.0, 1.6, 0.0)
        let hit_y = hit_test_gizmo(
            Vec3::new(0.0, 1.6, 4.0),
            Vec3::NEG_Z,
            origin,
            Quat::IDENTITY,
            GizmoMode::Scale,
            scale,
        );
        assert_eq!(hit_y, Some(GizmoAxis::Y));

        // Ray aiming at +Z arrow midpoint (0.0, 1.0, 0.6) from side camera (4.0, 1.0, 0.6)
        let hit_z = hit_test_gizmo(
            Vec3::new(4.0, 1.0, 0.6),
            Vec3::NEG_X,
            origin,
            Quat::IDENTITY,
            GizmoMode::Translate,
            scale,
        );
        assert_eq!(hit_z, Some(GizmoAxis::Z));
    }

    #[test]
    fn hit_test_rotate_ring_picks_ring_plane() {
        let origin = Vec3::ZERO;
        let scale = 1.0;
        // Point on Z ring (in XY plane): (0.85, 0.0, 0.0), viewed along -Z from (0.85, 0.0, 3.0)
        let hit_z = hit_test_gizmo(
            Vec3::new(0.85, 0.0, 3.0),
            Vec3::NEG_Z,
            origin,
            Quat::IDENTITY,
            GizmoMode::Rotate,
            scale,
        );
        assert_eq!(hit_z, Some(GizmoAxis::Z));
    }

    #[test]
    fn translate_drag_supports_grid_snap_world_and_local_and_multi_select() {
        let targets = vec![pose(10, 0.0, 1.0, 0.0), pose(11, 2.0, 1.0, 0.0)];
        let snap = SnapConfig {
            grid_step_m: 0.5,
            ..Default::default()
        };
        // Pivot is (1.0, 1.0, 0.0). Start ray hits X at x=1.5 -> move to x=2.37 -> delta=0.87 -> snaps to 1.0m.
        let mut drag = GizmoDrag::begin(
            GizmoMode::Translate,
            GizmoSpace::World,
            GizmoAxis::X,
            targets,
            Vec3::new(1.5, 1.0, 4.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin drag");
        assert!(drag.update(Vec3::new(2.37, 1.0, 4.0), Vec3::NEG_Z, snap));
        let commits = drag.finish();
        assert_eq!(commits.len(), 2);
        assert!((commits[0].after.pos[0] - 1.0).abs() < 1e-4);
        assert!((commits[1].after.pos[0] - 3.0).abs() < 1e-4);
        assert!(commits[0].pos_dirty && !commits[0].rot_dirty && !commits[0].scale_dirty);

        // Local space rotated 90° around Y: local +X is world -Z.
        let mut rotated = pose(20, 0.0, 0.0, 0.0);
        let q = Quat::from_rotation_y(PI * 0.5);
        rotated.rot = [q.x, q.y, q.z, q.w];
        let mut local_drag = GizmoDrag::begin(
            GizmoMode::Translate,
            GizmoSpace::Local,
            GizmoAxis::X,
            vec![rotated],
            Vec3::new(4.0, 0.0, -0.5),
            Vec3::NEG_X,
            1.0,
        )
        .expect("begin local drag");
        assert!(local_drag.update(
            Vec3::new(4.0, 0.0, -1.5),
            Vec3::NEG_X,
            SnapConfig::default()
        ));
        let c = local_drag.finish();
        assert_eq!(c.len(), 1);
        assert!(c[0].after.pos[0].abs() < 1e-4);
        assert!((c[0].after.pos[2] - (-1.0)).abs() < 1e-4);
    }

    #[test]
    fn rotate_drag_snaps_angle_and_scale_drag_snaps_scale() {
        let mut drag = GizmoDrag::begin(
            GizmoMode::Rotate,
            GizmoSpace::World,
            GizmoAxis::Z,
            vec![pose(10, 0.0, 0.0, 0.0)],
            Vec3::new(1.0, 0.0, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin rotate");
        let snap = SnapConfig {
            angle_step_deg: 45.0,
            ..Default::default()
        };
        // Rotate by ~40 deg around Z -> snaps to 45 deg.
        let ang = 40.0f32.to_radians();
        assert!(drag.update(Vec3::new(ang.cos(), ang.sin(), 3.0), Vec3::NEG_Z, snap));
        let commits = drag.finish();
        assert_eq!(commits.len(), 1);
        assert!(commits[0].rot_dirty);
        let expected = Quat::from_rotation_z(45.0f32.to_radians());
        assert!(commits[0].after.quat().dot(expected).abs() > 0.999);

        // Scale drag along Y with 0.25 step.
        let mut sdrag = GizmoDrag::begin(
            GizmoMode::Scale,
            GizmoSpace::Local,
            GizmoAxis::Y,
            vec![pose(10, 0.0, 0.0, 0.0)],
            Vec3::new(0.0, 0.5, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin scale");
        let ssnap = SnapConfig {
            scale_step: 0.25,
            ..Default::default()
        };
        // Delta +0.62 -> raw factor 1.62 -> snaps to 1.5.
        assert!(sdrag.update(Vec3::new(0.0, 1.12, 3.0), Vec3::NEG_Z, ssnap));
        let sc = sdrag.finish();
        assert_eq!(sc.len(), 1);
        assert!(sc[0].scale_dirty);
        assert!((sc[0].after.scale[1] - 1.5).abs() < 1e-4);
    }

    #[test]
    fn two_hand_manipulation_scales_rotates_and_translates() {
        let mut manip = TwoHandManipState::begin(
            Vec3::new(-0.25, 1.0, 0.0),
            Vec3::new(0.25, 1.0, 0.0),
            vec![pose(42, 0.0, 1.0, 0.0)],
        )
        .expect("begin two-hand");

        // Double the hand distance (0.5 -> 1.0), rotate 90 deg around Y, shift midpoint +0.5 on Y.
        let left2 = Vec3::new(0.0, 1.5, 0.5);
        let right2 = Vec3::new(0.0, 1.5, -0.5);
        assert!(manip.update(left2, right2, SnapConfig::default()));
        let commits = manip.finish();
        assert_eq!(commits.len(), 1);
        let c = &commits[0];
        assert!(c.pos_dirty && c.rot_dirty && c.scale_dirty);
        assert!((c.after.pos[1] - 1.5).abs() < 1e-4);
        assert!((c.after.scale[0] - 2.0).abs() < 1e-4);
        assert!((c.after.scale[1] - 2.0).abs() < 1e-4);
        assert!((c.after.scale[2] - 2.0).abs() < 1e-4);
        let expected_q = Quat::from_rotation_y(PI * 0.5);
        assert!(c.after.quat().dot(expected_q).abs() > 0.999);
    }

    #[test]
    fn build_gizmo_mesh_produces_valid_triangles_for_all_modes() {
        for mode in [GizmoMode::Translate, GizmoMode::Rotate, GizmoMode::Scale] {
            let mesh = build_gizmo_mesh(
                Vec3::ZERO,
                Quat::IDENTITY,
                mode,
                0.5,
                Some(GizmoAxis::X),
                &[Vec3::new(1.0, 0.0, 0.0)],
            );
            assert!(!mesh.is_empty());
            assert_eq!(mesh.indices.len() % 3, 0);
            let n = mesh.vertices.len() as u32;
            assert!(mesh.indices.iter().all(|&i| i < n));
        }
    }

    #[test]
    fn world_space_scale_and_multi_pivot_position_scale_converge() {
        // Target rotated +90 deg around Y: world +X maps onto local -Z (|local Z| = 1).
        let q90 = Quat::from_rotation_y(PI * 0.5);
        let mut rotated = pose(1, 2.0, 0.0, 0.0);
        rotated.rot = q90.to_array();
        let mut sdrag = GizmoDrag::begin(
            GizmoMode::Scale,
            GizmoSpace::World,
            GizmoAxis::X,
            vec![rotated],
            Vec3::new(2.5, 0.0, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin world scale");
        assert!(sdrag.update(Vec3::new(3.5, 0.0, 3.0), Vec3::NEG_Z, SnapConfig::default()));
        let commits = sdrag.finish();
        assert_eq!(commits.len(), 1);
        assert!(commits[0].scale_dirty);
        assert!((commits[0].after.scale[0] - 1.0).abs() < 1e-4);
        assert!((commits[0].after.scale[2] - 2.0).abs() < 1e-4);

        // Multi-select scale around pivot scales member offsets relative to pivot.
        let p1 = pose(1, -1.0, 0.0, 0.0);
        let p2 = pose(2, 1.0, 0.0, 0.0);
        let mut mdrag = GizmoDrag::begin(
            GizmoMode::Scale,
            GizmoSpace::World,
            GizmoAxis::X,
            vec![p1, p2],
            Vec3::new(0.5, 0.0, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin multi scale");
        assert!(mdrag.update(Vec3::new(1.5, 0.0, 3.0), Vec3::NEG_Z, SnapConfig::default()));
        let mc = mdrag.finish();
        assert_eq!(mc.len(), 2);
        assert!(mc[0].pos_dirty && mc[1].pos_dirty);
        assert!((mc[0].after.pos[0] - (-2.0)).abs() < 1e-4);
        assert!((mc[1].after.pos[0] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn two_hand_continuous_rotation_crosses_180_without_flip() {
        let mut manip = TwoHandManipState::begin(
            Vec3::new(-0.5, 1.0, 0.0),
            Vec3::new(0.5, 1.0, 0.0),
            vec![pose(7, 0.0, 1.0, 0.0)],
        )
        .expect("begin two-hand");
        // Rotate 210 deg in 30 deg steps around Y (crosses 180 deg anti-parallel chord).
        for step in 1..=7 {
            let theta = (step as f32) * (PI / 6.0);
            let q = Quat::from_rotation_y(theta);
            let half = q * Vec3::new(0.5, 0.0, 0.0);
            assert!(manip.update(
                Vec3::new(0.0, 1.0, 0.0) - half,
                Vec3::new(0.0, 1.0, 0.0) + half,
                SnapConfig::default()
            ));
        }
        let commits = manip.finish();
        let expected = Quat::from_rotation_y(7.0 * PI / 6.0);
        assert!(commits[0].after.quat().dot(expected).abs() > 0.999);
    }

    #[test]
    fn non_finite_targets_shallow_ray_clamp_and_hover_blocked_semantics() {
        // Non-finite target -> gizmo_frame returns None.
        let mut bad = pose(99, f64::NAN, 0.0, 0.0);
        bad.pos[0] = f64::NAN;
        assert!(gizmo_frame(&[bad], GizmoSpace::World).is_none());

        // Shallow ray (~1.1 deg off axis: raw projection ~150m) clamps within [-50, 50].
        let mut drag = GizmoDrag::begin(
            GizmoMode::Translate,
            GizmoSpace::World,
            GizmoAxis::X,
            vec![pose(1, 0.0, 0.0, 0.0)],
            Vec3::new(0.5, 0.0, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin drag");
        let shallow_dir = Vec3::new(1.0, 0.0, -0.02).normalize();
        assert!(drag.update(Vec3::new(0.0, 0.0, 3.0), shallow_dir, SnapConfig::default()));
        let commits = drag.finish();
        assert_eq!(commits.len(), 1);
        assert!(commits[0].after.pos[0].is_finite());
        assert!((commits[0].after.pos[0] - 50.0).abs() < 1e-4);

        // Ray pointing away from axis (closest point behind camera, t <= 0) must NOT warp.
        let mut behind_drag = GizmoDrag::begin(
            GizmoMode::Translate,
            GizmoSpace::World,
            GizmoAxis::X,
            vec![pose(1, 0.0, 0.0, 0.0)],
            Vec3::new(0.5, 0.0, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin drag");
        let away_dir = Vec3::new(0.5, 0.0, 1.0).normalize();
        assert!(!behind_drag.update(Vec3::new(0.0, 0.0, 3.0), away_dir, SnapConfig::default()));
        assert!(behind_drag.finish().is_empty());

        // Multi-select Scale with scale_step snaps both member scales AND pivot-relative positions.
        let p1 = pose(1, -1.0, 0.0, 0.0);
        let p2 = pose(2, 1.0, 0.0, 0.0);
        let mut snap_mdrag = GizmoDrag::begin(
            GizmoMode::Scale,
            GizmoSpace::World,
            GizmoAxis::X,
            vec![p1, p2],
            Vec3::new(0.5, 0.0, 3.0),
            Vec3::NEG_Z,
            1.0,
        )
        .expect("begin multi scale snap");
        let ssnap = SnapConfig {
            scale_step: 0.5,
            ..Default::default()
        };
        // Raw factor 1.62 -> snaps to 1.5 -> positions must move to ±1.5 (not ±1.62).
        assert!(snap_mdrag.update(Vec3::new(1.12, 0.0, 3.0), Vec3::NEG_Z, ssnap));
        let sc = snap_mdrag.finish();
        assert!((sc[0].after.pos[0] - (-1.5)).abs() < 1e-4);
        assert!((sc[1].after.pos[0] - 1.5).abs() < 1e-4);

        // hover_blocked = true (e.g. cursor drifts over panel) must NOT cancel an active drag.
        let mut rt = GizmoRuntime::default();
        let t0_ms: u64 = 0;
        let target = pose(10, 0.0, 1.0, 0.0);
        let cam = Vec3::new(0.0, 1.0, 5.0);
        let _ = rt.tick_pointer(
            &[target],
            GizmoMode::Rotate,
            GizmoSpace::World,
            SnapConfig::default(),
            cam,
            Some((Vec3::new(0.0, 1.75, 5.0), Vec3::NEG_Z)),
            true,
            false,
            false,
            t0_ms,
        );
        assert!(rt.is_dragging());
        let cmds = rt.tick_pointer(
            &[target],
            GizmoMode::Rotate,
            GizmoSpace::World,
            SnapConfig::default(),
            cam,
            Some((Vec3::new(0.0, 1.0, 5.75), Vec3::new(0.0, 0.0, -1.0))),
            true,
            false,
            true, // hover_blocked while dragging -> drag stays alive
            t0_ms + 50,
        );
        assert!(rt.is_dragging());
        // Single-target Rotate dirty_mask only sets ROT (no unnecessary POS overwrite).
        if let Some(GizmoCommand::VolatileScrub { dirty_mask, .. }) = cmds.first() {
            assert_eq!(*dirty_mask, scrub_dirty::ROT);
        }
    }
}
