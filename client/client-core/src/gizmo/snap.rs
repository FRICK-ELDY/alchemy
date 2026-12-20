//! Gizmo coordinate frames, snapping rules, target poses, and commit diff collection.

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

#[inline]
pub(super) fn orthonormal_basis(n: Vec3) -> (Vec3, Vec3) {
    let ref_v = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let u = n.cross(ref_v).normalize_or_zero();
    let v = n.cross(u).normalize_or_zero();
    (u, v)
}

pub(super) fn collect_commit_entries(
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
