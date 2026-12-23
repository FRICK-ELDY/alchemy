//! Camera framing, projection matrices, and cache key for `gateway_scene` (s-981 / s-1027).
//!
//! Guarantees:
//! - Provides a single source of truth ([`GardenCameraSpec`] + [`garden_view_proj_for_camera`])
//!   shared by GPU rendering (`gpu.rs`, `scenery/gpu.rs`) and 3D ray hit-testing (`hit_test.rs`).
//! - Produces finite camera matrices and clamps non-finite/degenerate viewport aspect ratios,
//!   off-center NDC focus offsets, and first-person angles fail-closed.
//! - Encodes camera mode and parameters into a deterministic `Eq` [`GardenCameraCacheKey`] so
//!   GPU uniform buffers refresh immediately on camera movement without per-frame allocation.
//!
//! Non-guarantees:
//! - First-person locomotion stepping or walkable bounds (see `locomotion.rs`).
//! - OpenXR stereo eye matrices (see `xr_interaction.rs` / `gpu_xr.rs`).

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

/// First-person vertical field of view in radians (matches shared-world Desktop `desktop_view_proj`).
pub const GARDEN_FIRST_PERSON_FOV_Y_RAD: f32 = 70.0_f32.to_radians();

/// Deterministic `Eq` key for camera-dependent GPU uniform cache invalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardenCameraCacheKey {
    mode: u8,
    values: [u32; 5],
}

impl GardenCameraCacheKey {
    /// True when this key represents a client-local [`GardenCameraSpec::FirstPerson`] camera.
    #[inline]
    pub const fn is_first_person(self) -> bool {
        self.mode == 1
    }
}

/// Active camera specification shared by rendering and 3D ray picking in `gateway_scene` (s-1027).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GardenCameraSpec {
    /// Fixed overview camera with optional off-center NDC focus shift (Welcome / Dash open).
    Overview { focus_ndc_offset: [f32; 2] },
    /// Client-local first-person exploration camera (Dash closed).
    FirstPerson { eye: [f32; 3], yaw: f32, pitch: f32 },
}

impl Default for GardenCameraSpec {
    fn default() -> Self {
        Self::Overview {
            focus_ndc_offset: [0.0, 0.0],
        }
    }
}

impl GardenCameraSpec {
    /// Build a deterministic `Eq` cache key covering camera mode and all finite coordinates/angles.
    #[inline]
    pub fn cache_key(self) -> GardenCameraCacheKey {
        match self {
            Self::Overview { focus_ndc_offset } => GardenCameraCacheKey {
                mode: 0,
                values: [
                    focus_ndc_offset[0].to_bits(),
                    focus_ndc_offset[1].to_bits(),
                    0,
                    0,
                    0,
                ],
            },
            Self::FirstPerson { eye, yaw, pitch } => GardenCameraCacheKey {
                mode: 1,
                values: [
                    eye[0].to_bits(),
                    eye[1].to_bits(),
                    eye[2].to_bits(),
                    yaw.to_bits(),
                    pitch.to_bits(),
                ],
            },
        }
    }
}

/// Fixed local overview camera for the onboarding garden (independent of shared-world `user_root`).
#[derive(Clone, Copy, Debug)]
pub struct GardenCamera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_rad: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for GardenCamera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 2.35, 5.4),
            target: Vec3::new(0.0, 0.35, -1.2),
            up: Vec3::Y,
            fov_y_rad: 42.0_f32.to_radians(),
            near: 0.1,
            far: 80.0,
        }
    }
}

/// Compute the NDC offset `[ox, oy]` that centers the garden camera's optical axis inside an
/// optional unobstructed viewport rectangle (`[x, y, w, h]` in logical dp, top-left origin).
///
/// Returns `[0.0, 0.0]` when no sub-rect is provided or inputs are degenerate/non-finite.
pub fn garden_focus_ndc_offset(
    canvas_w: f32,
    canvas_h: f32,
    garden_rect: Option<[f32; 4]>,
) -> [f32; 2] {
    let Some([rx, ry, rw, rh]) = garden_rect else {
        return [0.0, 0.0];
    };
    if !canvas_w.is_finite()
        || !canvas_h.is_finite()
        || canvas_w <= 1.0
        || canvas_h <= 1.0
        || !rx.is_finite()
        || !ry.is_finite()
        || !rw.is_finite()
        || !rh.is_finite()
        || rw <= 1.0
        || rh <= 1.0
    {
        return [0.0, 0.0];
    }
    let cx = (rx + rw * 0.5).clamp(0.0, canvas_w);
    let cy = (ry + rh * 0.5).clamp(0.0, canvas_h);
    // Screen top-left (0, 0) maps to NDC (-1, +1); bottom-right (W, H) maps to (+1, -1).
    let ndc_x = ((cx / canvas_w) * 2.0 - 1.0).clamp(-0.48, 0.48);
    let ndc_y = (1.0 - (cy / canvas_h) * 2.0).clamp(-0.48, 0.48);
    [ndc_x, ndc_y]
}

/// Build `(view, proj, view_proj)` for the fixed Welcome overview camera with an optional
/// off-center NDC shift.
#[cfg(test)]
pub fn garden_view_proj(aspect: f32, focus_ndc_offset: [f32; 2]) -> (Mat4, Mat4, Mat4) {
    garden_view_proj_for_camera(aspect, GardenCameraSpec::Overview { focus_ndc_offset })
}

/// Compute a normalized forward unit vector for first-person `yaw` / `pitch` angles.
///
/// Shared by [`garden_view_proj_for_camera`] and [`super::locomotion::GardenLocomotionState::look_ray`]
/// so GPU rendering and 3D laser ray picking always use the exact same look direction.
#[inline]
pub(super) fn first_person_forward(yaw: f32, pitch: f32) -> Vec3 {
    let safe_yaw = if yaw.is_finite() { yaw } else { 0.0 };
    let safe_pitch = if pitch.is_finite() {
        pitch.clamp(-1.54, 1.54)
    } else {
        0.0
    };
    Vec3::new(
        safe_yaw.sin() * safe_pitch.cos(),
        safe_pitch.sin(),
        -safe_yaw.cos() * safe_pitch.cos(),
    )
    .normalize_or_zero()
}

/// Build `(view, proj, view_proj)` for either the fixed Welcome overview camera or the
/// client-local first-person exploration camera (`s-1027`).
pub fn garden_view_proj_for_camera(aspect: f32, camera: GardenCameraSpec) -> (Mat4, Mat4, Mat4) {
    let safe_aspect = if aspect.is_finite() && aspect > 0.05 {
        aspect.clamp(0.25, 8.0)
    } else {
        16.0 / 9.0
    };
    match camera {
        GardenCameraSpec::Overview { focus_ndc_offset } => {
            let cam = GardenCamera::default();
            let ox = if focus_ndc_offset[0].is_finite() {
                focus_ndc_offset[0].clamp(-0.48, 0.48)
            } else {
                0.0
            };
            let oy = if focus_ndc_offset[1].is_finite() {
                focus_ndc_offset[1].clamp(-0.48, 0.48)
            } else {
                0.0
            };
            let view = Mat4::look_at_rh(cam.eye, cam.target, cam.up);
            let mut proj = Mat4::perspective_rh(cam.fov_y_rad, safe_aspect, cam.near, cam.far);
            // Off-center projection shift: adds (ox * w, oy * w) to clip (x, y) without distorting depth.
            proj.z_axis.x -= ox;
            proj.z_axis.y -= oy;
            let view_proj = proj * view;
            (view, proj, view_proj)
        }
        GardenCameraSpec::FirstPerson { eye, yaw, pitch } => {
            let safe_eye = if eye.iter().all(|v| v.is_finite()) {
                Vec3::from_array(eye)
            } else {
                GardenCamera::default().eye
            };
            let forward = first_person_forward(yaw, pitch);
            let view = Mat4::look_at_rh(safe_eye, safe_eye + forward, Vec3::Y);
            let proj = Mat4::perspective_rh(GARDEN_FIRST_PERSON_FOV_Y_RAD, safe_aspect, 0.05, 80.0);
            let view_proj = proj * view;
            (view, proj, view_proj)
        }
    }
}
