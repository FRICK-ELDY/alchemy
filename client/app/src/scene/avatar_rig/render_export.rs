//! Render export of driven avatar secondary-bone chains (zero steady-frame allocation; s-1111).

use glam::{Mat4, Quat, Vec3};

use super::pool::AvatarRigPool;

/// Camera distance (meters) within which local-avatar secondary bones are clipped
/// so first-person desktop view is not obstructed by hair strands.
pub const LOCAL_AVATAR_NEAR_CLIP_DIST_M: f32 = 0.28;

const MIN_SEGMENT_LEN_M: f32 = 1e-4;
const DEFAULT_BONE_THICKNESS_M: f32 = 0.028;
const LOCAL_BONE_COLOR: [f32; 4] = [0.42, 0.78, 0.96, 1.0];
const REMOTE_BONE_COLOR: [f32; 4] = [0.95, 0.64, 0.34, 1.0];

/// One world-space secondary-bone segment ready for instanced / batched draw packing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvatarBoneSegment {
    pub entity_id: u32,
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub thickness: f32,
    pub color: [f32; 4],
    pub is_local: bool,
}

/// Fill caller-owned `out` with world-space bone segments from all active rigs in `pool`.
///
/// Clears and reuses `out` capacity so steady-state frames perform zero heap allocations.
pub fn collect_bone_segments(pool: &AvatarRigPool, out: &mut Vec<AvatarBoneSegment>) {
    out.clear();
    for (entity_id, is_local, rig) in pool.iter_rigs() {
        let color = if is_local {
            LOCAL_BONE_COLOR
        } else {
            REMOTE_BONE_COLOR
        };
        let n = rig.bone_count();
        for i in 0..n {
            let Some((start, end)) = rig.bone_segment(i) else {
                continue;
            };
            if !(start.iter().all(|v| v.is_finite()) && end.iter().all(|v| v.is_finite())) {
                continue;
            }
            let dx = end[0] - start[0];
            let dy = end[1] - start[1];
            let dz = end[2] - start[2];
            if dx * dx + dy * dy + dz * dz < MIN_SEGMENT_LEN_M * MIN_SEGMENT_LEN_M {
                continue;
            }
            out.push(AvatarBoneSegment {
                entity_id,
                start,
                end,
                thickness: DEFAULT_BONE_THICKNESS_M,
                color,
                is_local,
            });
        }
    }
}

/// Build the unit-cube model matrix spanning `start -> end` with cross-section `thickness`.
///
/// Returns `None` if endpoints are non-finite, degenerate, or `thickness` is invalid.
#[must_use]
pub fn bone_segment_model_matrix(start: Vec3, end: Vec3, thickness: f32) -> Option<Mat4> {
    if !start.is_finite() || !end.is_finite() || !thickness.is_finite() || thickness <= 0.0 {
        return None;
    }
    let diff = end - start;
    let len = diff.length();
    if !len.is_finite() || len < MIN_SEGMENT_LEN_M {
        return None;
    }
    let dir = diff / len;
    let rot = Quat::from_rotation_arc(Vec3::Y, dir);
    let mid = (start + end) * 0.5;
    let scale = Vec3::new(thickness, len, thickness);
    Some(Mat4::from_scale_rotation_translation(scale, rot, mid))
}
