//! Stereo view / projection helpers for XR wgpu (x0051).
//!
//! Guarantees: FOV→matrix for **wgpu** NDC (Y-up, matches SceneGpu / `perspective_rh`);
//! glam helpers usable without OpenXR types (x0121 emulator); `openxr` wrappers stay here.
//! Non-guarantees: raw Vulkan Y-down FOV formula (removed with ash graphics, x0052); multiview.

use glam::{Mat4, Quat, Vec3, Vec4};
use openxr as xr;

use super::input::openxr_pose_to_isometry;

const DEFAULT_NEAR: f32 = 0.05;
// Standard-Z far plane matched to `MAX_GRAB_HIT_DISTANCE` (#562).
// Non-guarantee: Reversed-Z is not yet adopted; very distant overlapping geometry (>1 km)
// may exhibit depth quantization / Z-fighting.
const DEFAULT_FAR: f32 = 10_000.0;

/// View matrix from stage-space pose (world/stage → eye).
pub fn view_from_isometry(pos: Vec3, ori: Quat) -> Mat4 {
    Mat4::from_rotation_translation(ori, pos).inverse()
}

/// View matrix from an OpenXR pose (world/stage → eye).
pub fn view_from_pose(pose: xr::Posef) -> Mat4 {
    let (pos, ori) = openxr_pose_to_isometry(pose);
    view_from_isometry(pos, ori)
}

/// Projection from half-angles (radians: left, right, up, down) for wgpu clip space.
///
/// wgpu / SceneGpu NDC Y-up → `(tan_up − tan_down)` (Vulkan Y-down was the old ash path).
pub fn projection_from_fov_angles(
    angle_left: f32,
    angle_right: f32,
    angle_up: f32,
    angle_down: f32,
    near: f32,
    far: f32,
) -> Mat4 {
    let tan_left = angle_left.tan();
    let tan_right = angle_right.tan();
    let tan_up = angle_up.tan();
    let tan_down = angle_down.tan();
    let tan_width = tan_right - tan_left;
    // wgpu NDC Y grows upward (OpenXR view Y also up) → (up − down).
    let tan_height = tan_up - tan_down;
    Mat4::from_cols(
        Vec4::new(2.0 / tan_width, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / tan_height, 0.0, 0.0),
        Vec4::new(
            (tan_right + tan_left) / tan_width,
            (tan_up + tan_down) / tan_height,
            -far / (far - near),
            -1.0,
        ),
        Vec4::new(0.0, 0.0, -(far * near) / (far - near), 0.0),
    )
}

/// Projection from OpenXR FOV (near/far meters) for wgpu clip space.
pub fn projection_from_fov(fov: xr::Fovf, near: f32, far: f32) -> Mat4 {
    projection_from_fov_angles(
        fov.angle_left,
        fov.angle_right,
        fov.angle_up,
        fov.angle_down,
        near,
        far,
    )
}

/// Default near/far used by the XR wgpu session.
pub fn projection_from_fov_default(fov: xr::Fovf) -> Mat4 {
    projection_from_fov(fov, DEFAULT_NEAR, DEFAULT_FAR)
}

/// Default near/far from half-angles (emulator / glam path).
#[cfg_attr(not(feature = "xr-emulator"), allow(dead_code))]
pub fn projection_from_fov_angles_default(angles: [f32; 4]) -> Mat4 {
    projection_from_fov_angles(
        angles[0],
        angles[1],
        angles[2],
        angles[3],
        DEFAULT_NEAR,
        DEFAULT_FAR,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symmetric_fov() -> xr::Fovf {
        xr::Fovf {
            angle_left: -1.0,
            angle_right: 1.0,
            angle_up: 1.0,
            angle_down: -1.0,
        }
    }

    #[test]
    fn symmetric_fov_no_div_by_zero() {
        let p = projection_from_fov(symmetric_fov(), 0.05, 100.0);
        let cols = p.to_cols_array();
        assert!(cols.iter().all(|v| v.is_finite()));
        assert!(cols[0].abs() > 0.1);
        assert!(cols[5].abs() > 0.1);
    }

    #[test]
    fn symmetric_fov_y_scale_positive_for_wgpu() {
        // Column-major m[1][1] = cols[5]. ash Vulkan formula yields negative; wgpu needs +.
        let p = projection_from_fov(symmetric_fov(), 0.05, 100.0);
        let y_scale = p.to_cols_array()[5];
        assert!(
            y_scale > 0.0,
            "wgpu Y-up expects positive Y scale, got {y_scale}"
        );
    }

    #[test]
    fn view_from_identity_pose_is_identity() {
        let pose = xr::Posef::IDENTITY;
        let v = view_from_pose(pose);
        let id = Mat4::IDENTITY;
        for (a, b) in v.to_cols_array().iter().zip(id.to_cols_array().iter()) {
            assert!((a - b).abs() < 1e-5, "{a} vs {b}");
        }
    }

    #[test]
    fn view_from_translated_pose_inverts_translation() {
        let mut pose = xr::Posef::IDENTITY;
        pose.position = xr::Vector3f {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        };
        let v = view_from_pose(pose);
        let p = v.transform_point3(glam::Vec3::new(1.0, 2.0, 3.0));
        assert!(p.length() < 1e-4, "expected origin, got {p:?}");
    }

    #[test]
    fn glam_angles_match_openxr_wrapper() {
        let fov = symmetric_fov();
        let a = projection_from_fov(fov, 0.05, 100.0);
        let b = projection_from_fov_angles(
            fov.angle_left,
            fov.angle_right,
            fov.angle_up,
            fov.angle_down,
            0.05,
            100.0,
        );
        for (x, y) in a.to_cols_array().iter().zip(b.to_cols_array().iter()) {
            assert!((x - y).abs() < 1e-6);
        }
    }
}
