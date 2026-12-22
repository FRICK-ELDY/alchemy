//! XR Dash and Context board world-matrix pose helpers.
//!
//! Desktop Dash uses the single variable-dimension viewport contract in [`super::viewport`]
//! (legacy fixed-canvas screen-fit helpers were retired in s-980).

use glam::{Mat4, Quat, Vec3};

/// Head-locked dash board size / distance (meters) — **XR** default.
/// Shared with XR ray hit (`surface/xr/input`).
pub const QUAD_WIDTH: f32 = 1.2;
pub const QUAD_HEIGHT: f32 = 0.675; // 16:9
pub const QUAD_DISTANCE: f32 = 1.4;

/// Legacy Desktop spatial-board meters (pre-F3). Kept for tests only;
/// Desktop Dash draw+hit no longer use these (screen-space · x00fa).
#[cfg(test)]
pub const DESKTOP_QUAD_WIDTH: f32 = 2.4;
#[cfg(test)]
pub const DESKTOP_QUAD_HEIGHT: f32 = 1.35;
#[cfg(test)]
pub const DESKTOP_QUAD_DISTANCE: f32 = 1.2;

/// Unscaled board pose (center + orientation). Scale lives in `GpuPanelHeader.dimensions`.
#[inline]
pub fn dash_board_world_matrix_at(head_pos: Vec3, head_orient: Quat, distance_m: f32) -> Mat4 {
    let forward = head_orient * Vec3::NEG_Z;
    let center = head_pos + forward * distance_m;
    Mat4::from_rotation_translation(head_orient, center)
}

/// Context radial board pose (unscaled; meters in header.dimensions).
#[inline]
pub fn context_board_world_matrix(center: Vec3, face_orient: Quat) -> Mat4 {
    Mat4::from_rotation_translation(face_orient, center)
}
