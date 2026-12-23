//! Exact 3D ray-vs-crystal/pedestal hit-testing and drag plane projection confined to the
//! dedicated garden viewport region (s-982 / s-983).
//!
//! Guarantees:
//! - Uses the exact same `garden_view_proj`, `crystal_object_for_state`, and `pedestal_object`
//!   model matrices as GPU rendering so resize, DPI, and narrow/wide Welcome layout switches keep
//!   rendered geometry and hit-testing aligned.
//! - Rejects any coordinate outside `region.rect` or non-finite inputs (never turns the full
//!   screen into a transparent click target).
//!
//! Non-guarantees:
//! - Interaction state transitions or input priority gating (see `interaction.rs`).

#![forbid(unsafe_code)]

use glam::{Vec3, Vec4};

use super::scene::{
    crystal_object_for_state, garden_view_proj_for_camera, pedestal_object, CRYSTAL_DRAG_Y,
    PEDESTAL_POS,
};
use super::state::{GardenInteractiveRegion, GardenVisualState};

/// Local-space hit sphere radius around the unit octahedron crystal (`R = 0.5`).
/// Tight enough that empty space, islands, and the pedestal never false-hit, while giving a
/// comfortable 8% touch margin around the crystal tips.
const CRYSTAL_LOCAL_HIT_RADIUS: f32 = 0.54;

/// Local-space AABB half-extents for the unit cube pedestal (`[-0.5, 0.5]` + generous vertical
/// catch zone above the pedestal top so dropping/clicking near the rim feels natural).
const PEDESTAL_LOCAL_HALF_X: f32 = 0.62;
const PEDESTAL_LOCAL_MIN_Y: f32 = -0.55;
const PEDESTAL_LOCAL_MAX_Y: f32 = 1.65;
const PEDESTAL_LOCAL_HALF_Z: f32 = 0.62;

/// Maximum horizontal distance from the pedestal center at which a dragged crystal snaps onto it.
pub(super) const PEDESTAL_DROP_RADIUS: f32 = 0.72;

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
        garden_view_proj_for_camera(region.canvas_w / region.canvas_h, region.camera);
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

/// Reconstruct a world-space ray `(origin, dir_to_far)` for a logical screen coordinate strictly
/// inside `region.rect`. Returns `None` when outside `region.rect` or on degenerate/non-finite input.
fn screen_point_to_garden_ray(
    region: GardenInteractiveRegion,
    px: f32,
    py: f32,
) -> Option<(Vec3, Vec3)> {
    let [rx, ry, rw, rh] = region.rect;
    let valid_dims = [px, py, region.canvas_w, region.canvas_h, rx, ry, rw, rh]
        .iter()
        .all(|v| v.is_finite());
    if !valid_dims || region.canvas_w <= 1.0 || region.canvas_h <= 1.0 || rw <= 1.0 || rh <= 1.0 {
        return None;
    }
    // Strictly confine hits to the dedicated garden sub-rectangle.
    if px < rx || py < ry || px >= rx + rw || py >= ry + rh {
        return None;
    }

    let ndc_x = (px / region.canvas_w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (py / region.canvas_h) * 2.0;

    let (_view, _proj, vp) =
        garden_view_proj_for_camera(region.canvas_w / region.canvas_h, region.camera);
    let inv_vp = vp.inverse();
    if !inv_vp.is_finite() {
        return None;
    }

    // Reconstruct world-space ray from clip near (z = 0) to far (z = 1) in glam RH [0, 1] depth.
    let near_h = inv_vp * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
    let far_h = inv_vp * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
    if near_h.w.abs() <= 1e-6 || far_h.w.abs() <= 1e-6 {
        return None;
    }
    let ray_origin = near_h.truncate() / near_h.w;
    let ray_far = far_h.truncate() / far_h.w;
    let ray_dir = ray_far - ray_origin;
    if !ray_origin.is_finite() || !ray_dir.is_finite() || ray_dir.length_squared() <= 1e-10 {
        return None;
    }
    Some((ray_origin, ray_dir))
}

/// Maximum ray distance in garden space for XR 3D ray picking (meters).
pub(crate) const XR_GARDEN_MAX_RAY_DISTANCE: f32 = 20.0;

/// Exact 3D ray-vs-crystal intersection in garden space (`origin + dir * t`, `0 <= t <= max_t`).
///
/// Returns the nearest positive hit distance `t` if the ray hits the crystal bounding sphere.
pub(crate) fn ray_hit_crystal_garden_space(
    ray_origin: Vec3,
    ray_dir: Vec3,
    max_t: f32,
    visual: GardenVisualState,
) -> Option<f32> {
    if !ray_origin.is_finite() || !ray_dir.is_finite() || !max_t.is_finite() || max_t <= 0.0 {
        return None;
    }
    let crystal = crystal_object_for_state(visual);
    let inv_model = crystal.model_matrix().inverse();
    if !inv_model.is_finite() {
        return None;
    }

    // Transform ray into crystal local space and intersect against tight bounding sphere.
    let local_origin = inv_model.transform_point3(ray_origin);
    let local_dir = inv_model.transform_vector3(ray_dir);
    let a = local_dir.length_squared();
    if !a.is_finite() || a <= 1e-10 {
        return None;
    }
    let b = 2.0 * local_origin.dot(local_dir);
    let c = local_origin.length_squared() - CRYSTAL_LOCAL_HIT_RADIUS * CRYSTAL_LOCAL_HIT_RADIUS;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let t0 = (-b - sqrt_d) / (2.0 * a);
    let t1 = (-b + sqrt_d) / (2.0 * a);
    if t1 < 0.0 || t0 > max_t {
        return None;
    }
    Some(t0.max(0.0))
}

/// Exact 3D ray-vs-crystal hit-test confined to `region.rect`.
pub fn hit_test_crystal(
    region: GardenInteractiveRegion,
    visual: GardenVisualState,
    px: f32,
    py: f32,
) -> bool {
    let Some((ray_origin, ray_dir)) = screen_point_to_garden_ray(region, px, py) else {
        return false;
    };
    ray_hit_crystal_garden_space(ray_origin, ray_dir, 1.0, visual).is_some()
}

/// Exact 3D ray-vs-pedestal intersection in garden space (`origin + dir * t`, `0 <= t <= max_t`).
///
/// Returns the nearest positive hit distance `t` if the ray hits the pedestal catch volume.
pub(crate) fn ray_hit_pedestal_garden_space(
    ray_origin: Vec3,
    ray_dir: Vec3,
    max_t: f32,
) -> Option<f32> {
    if !ray_origin.is_finite() || !ray_dir.is_finite() || !max_t.is_finite() || max_t <= 0.0 {
        return None;
    }
    let pedestal = pedestal_object();
    let inv_model = pedestal.model_matrix().inverse();
    if !inv_model.is_finite() {
        return None;
    }

    let local_origin = inv_model.transform_point3(ray_origin);
    let local_dir = inv_model.transform_vector3(ray_dir);
    ray_hits_aabb_t(
        local_origin,
        local_dir,
        max_t,
        Vec3::new(
            -PEDESTAL_LOCAL_HALF_X,
            PEDESTAL_LOCAL_MIN_Y,
            -PEDESTAL_LOCAL_HALF_Z,
        ),
        Vec3::new(
            PEDESTAL_LOCAL_HALF_X,
            PEDESTAL_LOCAL_MAX_Y,
            PEDESTAL_LOCAL_HALF_Z,
        ),
    )
}

/// Exact 3D ray-vs-pedestal hit-test confined to `region.rect`.
pub fn hit_test_pedestal(region: GardenInteractiveRegion, px: f32, py: f32) -> bool {
    let Some((ray_origin, ray_dir)) = screen_point_to_garden_ray(region, px, py) else {
        return false;
    };
    ray_hit_pedestal_garden_space(ray_origin, ray_dir, 1.0).is_some()
}

/// Project a garden-space 3D ray onto the horizontal crystal drag plane (`y = CRYSTAL_DRAG_Y`),
/// clamped to the near-island neighborhood so dragged visuals always stay finite and framed.
pub(crate) fn project_ray_to_crystal_plane_garden_space(
    ray_origin: Vec3,
    ray_dir: Vec3,
    max_t: f32,
) -> Option<[f32; 3]> {
    if !ray_origin.is_finite()
        || !ray_dir.is_finite()
        || !max_t.is_finite()
        || max_t <= 0.0
        || ray_dir.y.abs() <= 1e-5
    {
        return None;
    }
    let t = (CRYSTAL_DRAG_Y - ray_origin.y) / ray_dir.y;
    if !t.is_finite() || !(0.0..=max_t).contains(&t) {
        return None;
    }
    let hit = ray_origin + ray_dir * t;
    if !hit.is_finite() {
        return None;
    }
    Some([
        hit.x.clamp(-1.55, 1.55),
        CRYSTAL_DRAG_Y,
        hit.z.clamp(-1.10, 1.35),
    ])
}

/// Project a pointer inside `region.rect` onto the horizontal crystal drag plane (`y = CRYSTAL_DRAG_Y`),
/// clamped to the near-island neighborhood so dragged visuals always stay finite and framed.
pub fn project_pointer_to_crystal_plane(
    region: GardenInteractiveRegion,
    px: f32,
    py: f32,
) -> Option<[f32; 3]> {
    let (ray_origin, ray_dir) = screen_point_to_garden_ray(region, px, py)?;
    project_ray_to_crystal_plane_garden_space(ray_origin, ray_dir, 1.0)
}

/// Return `true` when `world_pos` is horizontally within the pedestal drop radius.
#[inline]
pub(super) fn is_world_pos_over_pedestal(world_pos: [f32; 3]) -> bool {
    let dx = world_pos[0] - PEDESTAL_POS[0];
    let dz = world_pos[2] - PEDESTAL_POS[2];
    (dx * dx + dz * dz) <= PEDESTAL_DROP_RADIUS * PEDESTAL_DROP_RADIUS
}

fn ray_hits_aabb_t(origin: Vec3, dir: Vec3, max_t: f32, min: Vec3, max: Vec3) -> Option<f32> {
    let mut t_min = 0.0_f32;
    let mut t_max = max_t;
    for axis in 0..3 {
        let o = origin[axis];
        let d = dir[axis];
        let lo = min[axis];
        let hi = max[axis];
        if d.abs() <= 1e-8 {
            if o < lo || o > hi {
                return None;
            }
        } else {
            let inv_d = 1.0 / d;
            let mut t1 = (lo - o) * inv_d;
            let mut t2 = (hi - o) * inv_d;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            t_min = t_min.max(t1);
            t_max = t_max.min(t2);
            if t_min > t_max {
                return None;
            }
        }
    }
    Some(t_min)
}
