//! Exact 3D ray-vs-crystal hit-testing confined to the dedicated garden viewport region (s-982).
//!
//! Guarantees:
//! - Uses the exact same `garden_view_proj` and `crystal_object_for_state` model matrix as GPU
//!   rendering so resize, DPI, and narrow/wide Welcome layout switches keep rendered geometry
//!   and hit-testing aligned.
//! - Rejects any coordinate outside `region.rect` or non-finite inputs (never turns the full
//!   screen into a transparent click target).
//!
//! Non-guarantees:
//! - Interaction state transitions or input priority gating (see `interaction.rs`).

#![forbid(unsafe_code)]

#[cfg(test)]
use glam::Vec3;
use glam::Vec4;

use super::interaction::{GardenInteractiveRegion, GardenVisualState};
use super::scene::{crystal_object_for_state, garden_view_proj};

/// Local-space hit sphere radius around the unit octahedron crystal (`R = 0.5`).
/// Tight enough that empty space, islands, and the pedestal never false-hit, while giving a
/// comfortable 8% touch margin around the crystal tips.
const CRYSTAL_LOCAL_HIT_RADIUS: f32 = 0.54;

/// Project a world-space point into logical screen dp using the exact garden camera projection.
///
/// Returns `None` if behind the camera or if inputs are non-finite.
#[cfg(test)]
pub fn project_garden_world_to_screen(
    region: GardenInteractiveRegion,
    world_pos: Vec3,
) -> Option<[f32; 2]> {
    if !region.canvas_w.is_finite()
        || !region.canvas_h.is_finite()
        || region.canvas_w <= 1.0
        || region.canvas_h <= 1.0
        || !world_pos.is_finite()
    {
        return None;
    }
    let (_view, _proj, vp) =
        garden_view_proj(region.canvas_w / region.canvas_h, region.focus_ndc_offset);
    let clip = vp * Vec4::new(world_pos.x, world_pos.y, world_pos.z, 1.0);
    if !clip.is_finite() || clip.w <= 1e-5 {
        return None;
    }
    let ndc_x = clip.x / clip.w;
    let ndc_y = clip.y / clip.w;
    let sx = (ndc_x * 0.5 + 0.5) * region.canvas_w;
    let sy = (0.5 - ndc_y * 0.5) * region.canvas_h;
    if sx.is_finite() && sy.is_finite() {
        Some([sx, sy])
    } else {
        None
    }
}

/// Exact 3D ray-vs-crystal hit-test confined to `region.rect`.
pub fn hit_test_crystal(
    region: GardenInteractiveRegion,
    visual: GardenVisualState,
    px: f32,
    py: f32,
) -> bool {
    let [rx, ry, rw, rh] = region.rect;
    let valid_dims = [px, py, region.canvas_w, region.canvas_h, rx, ry, rw, rh]
        .iter()
        .all(|v| v.is_finite());
    if !valid_dims || region.canvas_w <= 1.0 || region.canvas_h <= 1.0 || rw <= 1.0 || rh <= 1.0 {
        return false;
    }
    // Strictly confine hits to the dedicated garden sub-rectangle.
    if px < rx || py < ry || px >= rx + rw || py >= ry + rh {
        return false;
    }

    let ndc_x = (px / region.canvas_w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (py / region.canvas_h) * 2.0;

    let (_view, _proj, vp) =
        garden_view_proj(region.canvas_w / region.canvas_h, region.focus_ndc_offset);
    let inv_vp = vp.inverse();
    if !inv_vp.is_finite() {
        return false;
    }

    // Reconstruct world-space ray from clip near (z = 0) to far (z = 1) in glam RH [0, 1] depth.
    let near_h = inv_vp * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
    let far_h = inv_vp * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
    if near_h.w.abs() <= 1e-6 || far_h.w.abs() <= 1e-6 {
        return false;
    }
    let ray_origin = near_h.truncate() / near_h.w;
    let ray_far = far_h.truncate() / far_h.w;
    let ray_dir = ray_far - ray_origin;
    if !ray_origin.is_finite() || !ray_dir.is_finite() || ray_dir.length_squared() <= 1e-10 {
        return false;
    }

    let crystal = crystal_object_for_state(visual);
    let inv_model = crystal.model_matrix().inverse();
    if !inv_model.is_finite() {
        return false;
    }

    // Transform ray into crystal local space and intersect against tight bounding sphere.
    let local_origin = inv_model.transform_point3(ray_origin);
    let local_dir = inv_model.transform_vector3(ray_dir);
    let a = local_dir.length_squared();
    if !a.is_finite() || a <= 1e-10 {
        return false;
    }
    let b = 2.0 * local_origin.dot(local_dir);
    let c = local_origin.length_squared() - CRYSTAL_LOCAL_HIT_RADIUS * CRYSTAL_LOCAL_HIT_RADIUS;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return false;
    }
    let sqrt_d = disc.sqrt();
    let t0 = (-b - sqrt_d) / (2.0 * a);
    let t1 = (-b + sqrt_d) / (2.0 * a);
    // Intersection lies in front of the near plane and before the far plane.
    t1 >= 0.0 && t0 <= 1.0
}
