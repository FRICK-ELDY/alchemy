//! OpenXR two-hand direct manipulation state (both grips held simultaneously · S14).

use std::f32::consts::PI;

use glam::{Quat, Vec3};

use super::snap::{
    collect_commit_entries, orthonormal_basis, snap_scalar, GizmoCommitEntry, GizmoTargetPose,
    SnapConfig, GIZMO_SCALE_MAX, GIZMO_SCALE_MIN,
};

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
