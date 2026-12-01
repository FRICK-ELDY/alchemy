//! Spatial UI distance LOD selection (x0104 / foundation F5.2).
//!
//! Guarantees: hysteresis bands around 3m / 10m; back-face forces LOD2.
//! Non-guarantees: Dash / head-lock panels (callers force LOD0); XR Lens wiring.

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

/// Leave LOD0 when distance reaches this (m).
pub const LOD0_EXIT_M: f32 = 3.5;
/// Re-enter LOD0 from LOD1 below this (m).
pub const LOD1_TO_0_M: f32 = 2.5;
/// Leave LOD1 toward LOD2 at/above this (m).
pub const LOD1_EXIT_M: f32 = 11.0;
/// Re-enter LOD1 from LOD2 below this (m).
pub const LOD2_TO_1_M: f32 = 9.0;

/// Select LOD with hysteresis. `facing_camera` false → always LOD2.
#[inline]
pub fn select_lod(distance_m: f32, prev: u32, facing_camera: bool) -> u32 {
    if !facing_camera {
        return 2;
    }
    let d = if distance_m.is_finite() {
        distance_m.max(0.0)
    } else {
        0.0
    };
    match prev {
        0 => {
            if d >= LOD0_EXIT_M {
                1
            } else {
                0
            }
        }
        1 => {
            if d < LOD1_TO_0_M {
                0
            } else if d >= LOD1_EXIT_M {
                2
            } else {
                1
            }
        }
        _ => {
            if d < LOD2_TO_1_M {
                1
            } else {
                2
            }
        }
    }
}

/// Distance (m) from eye to panel origin (world translation of `world_matrix`).
#[inline]
pub fn panel_distance_m(world_matrix: Mat4, eye: Vec3) -> f32 {
    let center = world_matrix.transform_point3(Vec3::ZERO);
    (center - eye).length()
}

/// True when panel local +Z faces toward the camera (dot with to_camera > 0).
#[inline]
pub fn panel_facing_camera(world_matrix: Mat4, eye: Vec3) -> bool {
    let center = world_matrix.transform_point3(Vec3::ZERO);
    let to_camera = (eye - center).normalize_or_zero();
    if to_camera.length_squared() < 1e-12 {
        return true;
    }
    let forward = world_matrix.transform_vector3(Vec3::Z).normalize_or_zero();
    forward.dot(to_camera) > 0.0
}

/// Distance + facing → next LOD, updating hysteresis state.
#[inline]
pub fn update_panel_lod(world_matrix: Mat4, eye: Vec3, prev_lod: u32) -> u32 {
    let d = panel_distance_m(world_matrix, eye);
    let facing = panel_facing_camera(world_matrix, eye);
    select_lod(d, prev_lod, facing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lod0_stays_until_exit() {
        assert_eq!(select_lod(3.4, 0, true), 0);
        assert_eq!(select_lod(3.5, 0, true), 1);
    }

    #[test]
    fn lod1_hysteresis_both_edges() {
        assert_eq!(select_lod(2.6, 1, true), 1);
        assert_eq!(select_lod(2.4, 1, true), 0);
        assert_eq!(select_lod(10.9, 1, true), 1);
        assert_eq!(select_lod(11.0, 1, true), 2);
    }

    #[test]
    fn lod2_returns_below_band() {
        assert_eq!(select_lod(8.9, 2, true), 1);
        assert_eq!(select_lod(9.0, 2, true), 2);
        assert_eq!(select_lod(9.1, 2, true), 2);
    }

    #[test]
    fn back_face_forces_lod2() {
        assert_eq!(select_lod(1.0, 0, false), 2);
        assert_eq!(select_lod(5.0, 1, false), 2);
        assert_eq!(select_lod(20.0, 2, false), 2);
    }

    #[test]
    fn facing_and_distance_from_matrix() {
        // Panel at z=-5, local +Z toward +Z (toward origin / eye at origin).
        let m = Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0));
        let eye = Vec3::ZERO;
        assert!((panel_distance_m(m, eye) - 5.0).abs() < 1e-4);
        assert!(panel_facing_camera(m, eye));
        assert_eq!(update_panel_lod(m, eye, 0), 1);

        // Flip: local +Z toward −Z (away from eye) → back face.
        let m_back = Mat4::from_rotation_translation(
            glam::Quat::from_rotation_y(std::f32::consts::PI),
            Vec3::new(0.0, 0.0, -5.0),
        );
        assert!(!panel_facing_camera(m_back, eye));
        assert_eq!(update_panel_lod(m_back, eye, 0), 2);
    }
}
