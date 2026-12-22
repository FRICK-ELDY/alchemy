//! Pure CPU scene layout, bundled shape list, dawn palette, and camera framing for `gateway_scene` (s-981).
//!
//! Guarantees:
//! - Uses only client-bundled simple shapes (`Cube`, `Octahedron`, `Cone`, `Sphere`) and static
//!   linear RGB colors — no external files, no network, no shared `SceneStore`.
//! - Produces finite camera matrices and clamps focus NDC offsets so narrow/wide viewports keep
//!   the crystal and pedestal framed without NaN/Inf.
//!
//! Non-guarantees:
//! - Interactive crystal hit-testing or scaffold animation (s-982 / s-983).

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3};

/// Linear RGB fallback clear color matching the lower dawn sky.
pub const DAWN_SKY_CLEAR: [f64; 4] = [0.05, 0.04, 0.11, 1.0];

/// Bundled primitive geometry kind used by the minimal local garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenShape {
    Cube,
    Octahedron,
    Cone,
    Sphere,
}

/// Semantic role of each static object in the minimal onboarding garden.
// 未結線 (s-982): 結晶タッチ等の役割識別で使用（s-981 ではテスト検証のみ）
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenRole {
    NearIsland,
    FarIsland,
    Pedestal,
    PedestalRing,
    Crystal,
    GuideDot,
    FarBeacon,
}

/// One static simple-shape draw item in the minimal onboarding garden.
#[derive(Clone, Copy, Debug)]
pub struct GardenObject {
    // 未結線 (s-982): 結晶タッチ等の役割識別で使用（s-981 ではテスト検証のみ）
    #[cfg_attr(not(test), allow(dead_code))]
    pub role: GardenRole,
    pub shape: GardenShape,
    pub position: [f32; 3],
    pub rotation_euler_y: f32,
    pub scale: [f32; 3],
    pub base_color: [f32; 3],
    pub emissive: [f32; 3],
}

impl GardenObject {
    /// Model matrix (`T * R_y * S`) for this garden object.
    #[inline]
    pub fn model_matrix(&self) -> Mat4 {
        let pos = Vec3::from_array(self.position);
        let rot = Quat::from_rotation_y(self.rotation_euler_y);
        let scale = Vec3::from_array(self.scale);
        Mat4::from_scale_rotation_translation(scale, rot, pos)
    }

    /// Rotation-only matrix for transforming vertex normals on non-uniformly scaled objects.
    /// Returns the inverse-transpose of the upper-left 3x3 stored in a `Mat4`.
    #[inline]
    pub fn normal_matrix(&self) -> Mat4 {
        let sx = if self.scale[0].abs() > 1e-5 {
            1.0 / self.scale[0]
        } else {
            1.0
        };
        let sy = if self.scale[1].abs() > 1e-5 {
            1.0 / self.scale[1]
        } else {
            1.0
        };
        let sz = if self.scale[2].abs() > 1e-5 {
            1.0 / self.scale[2]
        } else {
            1.0
        };
        let rot = Quat::from_rotation_y(self.rotation_euler_y);
        Mat4::from_quat(rot) * Mat4::from_scale(Vec3::new(sx, sy, sz))
    }
}

/// Fixed local camera for the onboarding garden (independent of shared-world `user_root`).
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

/// Build `(view, proj, view_proj)` for the local garden camera, applying an optional off-center
/// NDC shift so the crystal and pedestal frame inside the unobstructed Welcome garden region.
pub fn garden_view_proj(aspect: f32, focus_ndc_offset: [f32; 2]) -> (Mat4, Mat4, Mat4) {
    let cam = GardenCamera::default();
    let safe_aspect = if aspect.is_finite() && aspect > 0.05 {
        aspect.clamp(0.25, 8.0)
    } else {
        16.0 / 9.0
    };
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

/// Build the static minimal onboarding garden object list:
/// near island + far island + pedestal + glowing crystal + broken light guide toward the far island.
pub fn build_minimal_garden_objects() -> Vec<GardenObject> {
    vec![
        // Near island: dark navy-slate floating platform + tapered under-rock.
        GardenObject {
            role: GardenRole::NearIsland,
            shape: GardenShape::Cube,
            position: [0.0, -0.45, 0.15],
            rotation_euler_y: 0.18,
            scale: [3.2, 0.38, 2.7],
            base_color: [0.14, 0.17, 0.28],
            emissive: [0.01, 0.015, 0.03],
        },
        GardenObject {
            role: GardenRole::NearIsland,
            shape: GardenShape::Cone,
            position: [0.0, -1.25, 0.15],
            rotation_euler_y: 0.18,
            // Negative Y scale flips the unit cone upside-down for a floating-island spire.
            scale: [2.75, -1.25, 2.35],
            base_color: [0.09, 0.11, 0.20],
            emissive: [0.0, 0.0, 0.0],
        },
        // Pedestal sitting on the near island.
        GardenObject {
            role: GardenRole::Pedestal,
            shape: GardenShape::Cube,
            position: [0.0, -0.10, 0.25],
            rotation_euler_y: 0.18,
            scale: [1.05, 0.34, 1.05],
            base_color: [0.22, 0.25, 0.38],
            emissive: [0.02, 0.03, 0.06],
        },
        // Subtle glowing accent trim atop the pedestal.
        GardenObject {
            role: GardenRole::PedestalRing,
            shape: GardenShape::Cube,
            position: [0.0, 0.09, 0.25],
            rotation_euler_y: 0.18,
            scale: [0.82, 0.05, 0.82],
            base_color: [0.30, 0.56, 0.78],
            emissive: [0.10, 0.22, 0.36],
        },
        // Floating glowing violet crystal above the pedestal.
        GardenObject {
            role: GardenRole::Crystal,
            shape: GardenShape::Octahedron,
            position: [0.0, 0.72, 0.25],
            rotation_euler_y: 0.42,
            scale: [0.68, 1.08, 0.68],
            base_color: [0.68, 0.46, 0.98],
            emissive: [0.28, 0.16, 0.52],
        },
        // Broken light guide leading from the pedestal toward the unreachable far island.
        GardenObject {
            role: GardenRole::GuideDot,
            shape: GardenShape::Cube,
            position: [0.0, -0.02, -0.95],
            rotation_euler_y: 0.0,
            scale: [0.30, 0.04, 0.42],
            base_color: [0.40, 0.72, 0.95],
            emissive: [0.18, 0.34, 0.52],
        },
        GardenObject {
            role: GardenRole::GuideDot,
            shape: GardenShape::Cube,
            position: [0.0, 0.01, -1.70],
            rotation_euler_y: 0.0,
            scale: [0.26, 0.04, 0.36],
            base_color: [0.44, 0.64, 0.92],
            emissive: [0.14, 0.24, 0.42],
        },
        GardenObject {
            role: GardenRole::GuideDot,
            shape: GardenShape::Cube,
            position: [0.0, 0.04, -2.40],
            rotation_euler_y: 0.0,
            scale: [0.20, 0.035, 0.28],
            base_color: [0.48, 0.52, 0.86],
            emissive: [0.09, 0.14, 0.28],
        },
        // Far island across the gap.
        GardenObject {
            role: GardenRole::FarIsland,
            shape: GardenShape::Cube,
            position: [0.0, -0.25, -5.2],
            rotation_euler_y: -0.22,
            scale: [2.6, 0.34, 2.2],
            base_color: [0.13, 0.15, 0.26],
            emissive: [0.01, 0.01, 0.025],
        },
        GardenObject {
            role: GardenRole::FarIsland,
            shape: GardenShape::Cone,
            position: [0.0, -0.95, -5.2],
            rotation_euler_y: -0.22,
            scale: [2.15, -1.08, 1.85],
            base_color: [0.08, 0.10, 0.18],
            emissive: [0.0, 0.0, 0.0],
        },
        // Dormant beacon orb on the far island (lights up in s-983).
        GardenObject {
            role: GardenRole::FarBeacon,
            shape: GardenShape::Sphere,
            position: [0.0, 0.32, -5.2],
            rotation_euler_y: 0.0,
            scale: [0.42, 0.42, 0.42],
            base_color: [0.36, 0.38, 0.58],
            emissive: [0.06, 0.08, 0.16],
        },
    ]
}
