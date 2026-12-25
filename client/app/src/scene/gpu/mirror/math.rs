//! Pure CPU math, frustum/distance/backface culling, and nearest-1 selection for planar mirrors.
//!
//! Guarantees:
//! - Deterministic nearest-1 candidate selection (tie-broken by ascending `entity_id`).
//! - Fail-closed rejection of degenerate poses, non-finite inputs, back-facing cameras,
//!   out-of-range mirrors, and off-frustum quads.
//! - Exact Householder reflection matrix (`det = -1`, `R^2 = I`) and wgpu `[0, 1]` oblique
//!   near-plane projection with safe fallback when grazing.

use alchemy_shared_sim::{LilToonCullMode, PlanarMirrorView};
use glam::{Mat4, Vec3, Vec4};

use crate::scene::{scale_mul_draw_safe, EntityPose};

/// Minimum signed distance in front of the mirror plane for activation (meters).
pub(super) const MIRROR_MIN_FRONT_DIST_M: f32 = 0.02;

/// Minimum offscreen RTT dimension in pixels (clamped fail-closed).
pub(super) const MIRROR_MIN_RTT_DIM: u32 = 64;

/// Maximum offscreen RTT dimension in pixels (hard VRAM & fill-rate ceiling).
pub(super) const MIRROR_MAX_RTT_DIM: u32 = 1024;

/// Linear RGB components for the neutral dark-slate `AvatarsOnly` mirror backdrop.
const MIRROR_CLEAR_LINEAR_RGB: [f64; 3] = [0.06, 0.09, 0.13];

#[inline]
fn linear_to_srgb_f64(c: f64) -> f64 {
    let x = c.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Clear color for `planar-mirror-pass` matching `surface_format`'s transfer function.
///
/// sRGB render targets encode linear clear values in hardware; non-sRGB render targets store
/// raw sRGB values directly (matching `shader_mirror_surface.wgsl`'s `linear_to_srgb` border).
#[must_use]
pub(in crate::scene::gpu) fn mirror_clear_color(
    surface_format: wgpu::TextureFormat,
) -> wgpu::Color {
    let [r, g, b] = if surface_format.is_srgb() {
        MIRROR_CLEAR_LINEAR_RGB
    } else {
        MIRROR_CLEAR_LINEAR_RGB.map(linear_to_srgb_f64)
    };
    wgpu::Color { r, g, b, a: 1.0 }
}

/// Cached per-frame candidate populated in `refresh_draw_pose_cache`.
#[derive(Clone, Copy, Debug)]
pub(in crate::scene::gpu) struct MirrorCandidate {
    pub(in crate::scene::gpu) entity_id: u32,
    pub(in crate::scene::gpu) pose: EntityPose,
    pub(in crate::scene::gpu) width: f32,
    pub(in crate::scene::gpu) depth: f32,
    pub(in crate::scene::gpu) view: PlanarMirrorView,
}

/// Resolved reflection camera and RTT target for the single active mirror of the current pass.
#[derive(Clone, Copy, Debug)]
pub(in crate::scene::gpu) struct ActiveMirror {
    pub(in crate::scene::gpu) entity_id: u32,
    pub(in crate::scene::gpu) mirror_view: Mat4,
    pub(in crate::scene::gpu) mirror_proj: Mat4,
    pub(in crate::scene::gpu) mirror_camera_pos: Vec3,
    pub(in crate::scene::gpu) rtt_width: u32,
    pub(in crate::scene::gpu) rtt_height: u32,
}

/// Swap `Back` ↔ `Front` culling for reflection passes (`det(view) < 0` flips triangle winding).
#[inline]
#[must_use]
pub(in crate::scene::gpu) const fn invert_cull_mode(cull: LilToonCullMode) -> LilToonCullMode {
    match cull {
        LilToonCullMode::Off => LilToonCullMode::Off,
        LilToonCullMode::Front => LilToonCullMode::Back,
        LilToonCullMode::Back => LilToonCullMode::Front,
    }
}

/// Householder reflection matrix across plane `(origin, unit_normal)`.
///
/// Reflects any world point `x` to `x - 2 * (dot(n, x - origin)) * n`.
/// Returns `None` when `origin` or `normal` is non-finite or near-zero.
#[must_use]
pub(super) fn plane_reflection_matrix(origin: Vec3, normal: Vec3) -> Option<Mat4> {
    if !origin.is_finite() || !normal.is_finite() {
        return None;
    }
    let len_sq = normal.length_squared();
    if !len_sq.is_finite() || len_sq < 1e-12 {
        return None;
    }
    let n = normal / len_sq.sqrt();
    let d = -n.dot(origin);
    let nx = n.x;
    let ny = n.y;
    let nz = n.z;
    Some(Mat4::from_cols(
        Vec4::new(1.0 - 2.0 * nx * nx, -2.0 * ny * nx, -2.0 * nz * nx, 0.0),
        Vec4::new(-2.0 * nx * ny, 1.0 - 2.0 * ny * ny, -2.0 * nz * ny, 0.0),
        Vec4::new(-2.0 * nx * nz, -2.0 * ny * nz, 1.0 - 2.0 * nz * nz, 0.0),
        Vec4::new(-2.0 * nx * d, -2.0 * ny * d, -2.0 * nz * d, 1.0),
    ))
}

/// Replace the near clipping plane of a right-handed `[0, 1]` depth projection (`glam::perspective_rh`)
/// with the mirror plane so geometry behind the mirror is hardware-clipped out of the reflection.
///
/// Falls back to `proj` unmodified when the camera is nearly coplanar or matrices are singular.
#[must_use]
pub(super) fn oblique_near_plane_proj_wgpu(
    proj: Mat4,
    main_view: Mat4,
    plane_origin: Vec3,
    plane_normal: Vec3,
) -> Mat4 {
    let proj_det = proj.determinant();
    if !proj_det.is_finite() || proj_det.abs() < 1e-12 {
        return proj;
    }
    let origin_v = (main_view * plane_origin.extend(1.0)).truncate();
    let normal_v = main_view.transform_vector3(plane_normal);
    let n_len_sq = normal_v.length_squared();
    if !origin_v.is_finite() || !n_len_sq.is_finite() || n_len_sq < 1e-12 {
        return proj;
    }
    // Reflected front-side objects lie on the `-normal_v` side of the plane in main camera space.
    let clip_n = -(normal_v / n_len_sq.sqrt());
    let clip_w = -clip_n.dot(origin_v);
    let clip_plane = Vec4::new(clip_n.x, clip_n.y, clip_n.z, clip_w);

    let q_clip = Vec4::new(clip_plane.x.signum(), clip_plane.y.signum(), 1.0, 1.0);
    let q_view = proj.inverse() * q_clip;
    let denom = clip_plane.dot(q_view);
    if !denom.is_finite() || denom.abs() < 1e-5 {
        return proj;
    }
    let m3 = proj.row(3);
    let scale = m3.dot(q_view) / denom;
    if !scale.is_finite() || scale <= 0.0 {
        return proj;
    }
    let new_row2 = clip_plane * scale;
    if !new_row2.is_finite() {
        return proj;
    }

    let mut out = proj;
    out.x_axis.z = new_row2.x;
    out.y_axis.z = new_row2.y;
    out.z_axis.z = new_row2.z;
    out.w_axis.z = new_row2.w;
    out
}

/// Compute clamped offscreen RTT dimensions for `(viewport_w, viewport_h)` and `resolution_scale`.
#[must_use]
pub(super) fn compute_mirror_rtt_dims(
    viewport_w: u32,
    viewport_h: u32,
    resolution_scale: f32,
) -> (u32, u32) {
    let scale = if resolution_scale.is_finite() {
        resolution_scale.clamp(0.125, 1.0)
    } else {
        0.5
    };
    let base_w = viewport_w.max(MIRROR_MIN_RTT_DIM) as f32;
    let base_h = viewport_h.max(MIRROR_MIN_RTT_DIM) as f32;
    let mut w = (base_w * scale).round().max(MIRROR_MIN_RTT_DIM as f32);
    let mut h = (base_h * scale).round().max(MIRROR_MIN_RTT_DIM as f32);
    // Preserve aspect ratio when clamping to the hard ceiling.
    let max_dim = w.max(h);
    if max_dim > MIRROR_MAX_RTT_DIM as f32 {
        let down = (MIRROR_MAX_RTT_DIM as f32) / max_dim;
        w = (w * down).round();
        h = (h * down).round();
    }
    let final_w = (w as u32).clamp(MIRROR_MIN_RTT_DIM, MIRROR_MAX_RTT_DIM);
    let final_h = (h as u32).clamp(MIRROR_MIN_RTT_DIM, MIRROR_MAX_RTT_DIM);
    (final_w, final_h)
}

/// Squared shortest Euclidean distance from `camera_pos` to any point on the bounded XZ quad.
#[must_use]
pub(super) fn distance_sq_to_quad(
    camera_pos: Vec3,
    pose: EntityPose,
    width: f32,
    depth: f32,
) -> f32 {
    let inv_rot = pose.rotation().conjugate();
    let rel = inv_rot * (camera_pos - pose.position());
    let half_w = (0.5 * width * pose.scale().x.abs()).max(0.0);
    let half_d = (0.5 * depth * pose.scale().z.abs()).max(0.0);
    let dx = (rel.x.abs() - half_w).max(0.0);
    let dy = rel.y;
    let dz = (rel.z.abs() - half_d).max(0.0);
    dx * dx + dy * dy + dz * dz
}

/// Conservative clip-space frustum overlap test for the unit XZ quad transformed by `model`.
#[must_use]
pub(super) fn quad_in_view_frustum(view_proj: Mat4, model: Mat4) -> bool {
    const CORNERS: [Vec3; 4] = [
        Vec3::new(-0.5, 0.0, -0.5),
        Vec3::new(0.5, 0.0, -0.5),
        Vec3::new(0.5, 0.0, 0.5),
        Vec3::new(-0.5, 0.0, 0.5),
    ];
    let mvp = view_proj * model;
    let mut clips = [Vec4::ZERO; 4];
    for (i, corner) in CORNERS.iter().enumerate() {
        let clip = mvp * corner.extend(1.0);
        if !clip.is_finite() {
            return false;
        }
        clips[i] = clip;
    }
    let all_left = clips.iter().all(|c| c.x < -c.w);
    let all_right = clips.iter().all(|c| c.x > c.w);
    let all_bottom = clips.iter().all(|c| c.y < -c.w);
    let all_top = clips.iter().all(|c| c.y > c.w);
    let all_near = clips.iter().all(|c| c.z < 0.0 || c.w <= 0.0);
    let all_far = clips.iter().all(|c| c.z > c.w);
    !(all_left || all_right || all_bottom || all_top || all_near || all_far)
}

/// Select the single nearest visible front-facing mirror candidate within its `max_distance`.
#[must_use]
pub(in crate::scene::gpu) fn select_active_mirror(
    candidates: &[MirrorCandidate],
    main_view: Mat4,
    main_proj: Mat4,
    camera_pos: Vec3,
    viewport_dims: (u32, u32),
) -> Option<ActiveMirror> {
    if candidates.is_empty() || !camera_pos.is_finite() {
        return None;
    }
    let view_proj = main_proj * main_view;
    let mut best: Option<(f32, u32, ActiveMirror)> = None;

    for cand in candidates {
        let scale_mul = Vec3::new(cand.width, 1.0, cand.depth);
        let entity_scale = cand.pose.scale();
        let scale_area = entity_scale.x * entity_scale.z;
        // Match main-pass `scale_mul_draw_safe` and reject zero-area or single-axis negative
        // scales (which flip quad winding and would be back-face culled in the main pass).
        if !cand.pose.is_draw_safe()
            || !scale_mul_draw_safe(scale_mul)
            || !scale_area.is_finite()
            || scale_area <= 0.0
            || !cand.view.is_valid()
        {
            continue;
        }
        let plane_origin = cand.pose.position();
        let plane_normal = (cand.pose.rotation() * Vec3::Y).normalize_or_zero();
        if plane_normal.length_squared() < 0.5 {
            continue;
        }

        // Backface cull: camera must sit strictly on the front (+Y local) side of the mirror.
        let signed_dist = plane_normal.dot(camera_pos - plane_origin);
        if !signed_dist.is_finite() || signed_dist <= MIRROR_MIN_FRONT_DIST_M {
            continue;
        }

        // Distance budget cull against the closest point on the quad.
        let dist_sq = distance_sq_to_quad(camera_pos, cand.pose, cand.width, cand.depth);
        let max_dist_sq = cand.view.max_distance * cand.view.max_distance;
        if !dist_sq.is_finite() || dist_sq > max_dist_sq {
            continue;
        }

        // Frustum cull.
        let model = Mat4::from_scale_rotation_translation(
            cand.pose.scale() * Vec3::new(cand.width, 1.0, cand.depth),
            cand.pose.rotation(),
            plane_origin,
        );
        if !quad_in_view_frustum(view_proj, model) {
            continue;
        }

        let Some(reflection) = plane_reflection_matrix(plane_origin, plane_normal) else {
            continue;
        };
        let mirror_view = main_view * reflection;
        let mirror_proj =
            oblique_near_plane_proj_wgpu(main_proj, main_view, plane_origin, plane_normal);
        let mirror_camera_pos = (reflection * camera_pos.extend(1.0)).truncate();
        if !mirror_camera_pos.is_finite() {
            continue;
        }
        let (rtt_width, rtt_height) =
            compute_mirror_rtt_dims(viewport_dims.0, viewport_dims.1, cand.view.resolution_scale);

        let active = ActiveMirror {
            entity_id: cand.entity_id,
            mirror_view,
            mirror_proj,
            mirror_camera_pos,
            rtt_width,
            rtt_height,
        };

        let is_better = match best {
            None => true,
            Some((best_dist_sq, best_id, _)) => {
                dist_sq < best_dist_sq || (dist_sq == best_dist_sq && cand.entity_id < best_id)
            }
        };
        if is_better {
            best = Some((dist_sq, cand.entity_id, active));
        }
    }

    best.map(|(_, _, active)| active)
}
