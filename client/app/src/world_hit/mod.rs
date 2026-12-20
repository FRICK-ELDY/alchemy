//! World-space ray hits against grabbable box OBBs (Desktop + XR, x002b / s-883).
//!
//! Guarantees: nearest OBB among caller-supplied grabbable poses within [`MAX_HIT_DISTANCE`].
//! Local half-extents + local offset from [`crate::scene::BoxDefs::grab_hit_obb`]
//! (`BoxCollider` `Size` / `Offset`, falling back to uniform `grab_half_extent` + zero offset)
//! scaled by pose `scale` (per-axis) and oriented by `pose.rotation()`.
//! Callers must pass **display TRS** (same α / ABA as SceneGpu
//! `epoch_out` — [`crate::scene::SharedState::display_pose_for`] / `grabbable_display_poses`)
//! so hit matches draw (x0091). Wire Curr-only poses are **abolished** for this path
//! (break alignment while α∈(0,1); see x0091「レガシー撤廃」).
//! Non-guarantees: mesh triangles, Slot hierarchy, XR dash quad (stays in surface/xr);
//! host solver uses `ColliderShape` `extents` + `offset` without Frame `scale` (client OBB may disagree when Frame scale ≠ 1 — x002c);
//! eye origin (callers supply display eye via x0092 `user_root_pose`).

use glam::{Mat4, Quat, Vec3};

use crate::scene::EntityPose;
#[cfg(test)]
use crate::scene::BOX_HALF_EXTENT;

/// Max ray length for world pointer / Grab pick (meters).
/// XR open-air beam length stays separate (`OPEN_AIR_LASER_LENGTH`).
/// SSoT: `alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE` (x0030 / #562).
pub use alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE as MAX_HIT_DISTANCE;

#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

/// Closest box hit among grabbable poses.
#[derive(Clone, Copy, Debug)]
pub struct BoxHit {
    pub entity_id: u32,
    pub t: f32,
}

/// Ray vs axis-aligned box (center + uniform half-extent). Returns entry `t` or None.
#[cfg(test)]
fn ray_hit_aabb(ray: Ray, center: Vec3, half: f32) -> Option<f32> {
    ray_hit_aabb_extents(ray, center, Vec3::splat(half))
}

/// Ray vs AABB with per-axis half-extents (local or world axis-aligned).
fn ray_hit_aabb_extents(ray: Ray, center: Vec3, half: Vec3) -> Option<f32> {
    let dir = ray.dir;
    if dir.length_squared() < 1e-12 {
        return None;
    }
    let inv = Vec3::new(
        if dir.x.abs() > 1e-8 {
            1.0 / dir.x
        } else {
            f32::INFINITY.copysign(dir.x)
        },
        if dir.y.abs() > 1e-8 {
            1.0 / dir.y
        } else {
            f32::INFINITY.copysign(dir.y)
        },
        if dir.z.abs() > 1e-8 {
            1.0 / dir.z
        } else {
            f32::INFINITY.copysign(dir.z)
        },
    );
    let min = center - half;
    let max = center + half;
    let t0 = (min - ray.origin) * inv;
    let t1 = (max - ray.origin) * inv;
    let tmin = t0.min(t1);
    let tmax = t0.max(t1);
    let t_enter = tmin.x.max(tmin.y).max(tmin.z);
    let t_exit = tmax.x.min(tmax.y).min(tmax.z);
    if t_exit < 0.0 || t_enter > t_exit {
        return None;
    }
    let t = if t_enter >= 0.0 { t_enter } else { t_exit };
    if t < 0.0 {
        None
    } else {
        Some(t)
    }
}

/// Ray vs oriented box: transform ray into box local space, then AABB slab (x002b).
pub fn ray_hit_obb(ray: Ray, center: Vec3, rotation: Quat, half_extents: Vec3) -> Option<f32> {
    // Mirror scales (negative components) keep the same solid extent as draw.
    let half_extents = half_extents.abs();
    let inv = rotation.inverse();
    let local = Ray {
        origin: inv * (ray.origin - center),
        dir: inv * ray.dir,
    };
    ray_hit_aabb_extents(local, Vec3::ZERO, half_extents)
}

/// Ray vs oriented box with local center offset and per-axis scale (s-883).
///
/// Transforms `local_offset` by `scale` then `rotation` to obtain the world OBB center,
/// and scales `local_half_extents` per axis (`abs()` preserves solid volume under mirror scale).
/// Fails closed (`None`) on any non-finite input or negative `local_half_extents`.
pub fn ray_hit_obb_with_offset(
    ray: Ray,
    center: Vec3,
    rotation: Quat,
    scale: Vec3,
    local_half_extents: Vec3,
    local_offset: Vec3,
) -> Option<f32> {
    if !ray.origin.is_finite()
        || !ray.dir.is_finite()
        || !center.is_finite()
        || !rotation.is_finite()
        || !scale.is_finite()
        || !local_half_extents.is_finite()
        || !local_offset.is_finite()
        || local_half_extents.x < 0.0
        || local_half_extents.y < 0.0
        || local_half_extents.z < 0.0
    {
        return None;
    }
    let world_center = center + rotation * (local_offset * scale);
    let scaled_half = local_half_extents * scale.abs();
    ray_hit_obb(ray, world_center, rotation, scaled_half)
}

/// Local half-extents: `(Manifest half [+ Desktop pad]) * Frame scale` (per-axis).
/// Pad is applied to the Manifest scalar **before** scale, matching `half_for` callers.
#[cfg(test)]
fn local_half_extents(half: f32, pose: EntityPose) -> Vec3 {
    Vec3::splat(half.max(0.0)) * pose.scale().abs()
}

/// Nearest grabbable box along `ray` (caller pre-filters the set; uniform Manifest half).
#[cfg(test)]
pub fn ray_hit_grabbable_boxes(
    ray: Ray,
    boxes: &[(u32, EntityPose)],
    half_extent: f32,
) -> Option<BoxHit> {
    ray_hit_grabbable_boxes_with_extents(ray, boxes, |_| half_extent)
}

/// Nearest box using per-entity uniform half-extents (`BOX_HALF_EXTENT` fallback) + Frame TRS.
#[cfg(test)]
pub fn ray_hit_grabbable_boxes_with_extents(
    ray: Ray,
    boxes: &[(u32, EntityPose)],
    half_for: impl Fn(u32) -> f32,
) -> Option<BoxHit> {
    ray_hit_grabbable_boxes_with_obbs(ray, boxes, |id| {
        (Vec3::splat(half_for(id).max(0.0)), Vec3::ZERO)
    })
}

/// Nearest box using per-entity local OBB `(half_extents, offset)` + Frame TRS (s-883).
pub fn ray_hit_grabbable_boxes_with_obbs(
    ray: Ray,
    boxes: &[(u32, EntityPose)],
    obb_for: impl Fn(u32) -> (Vec3, Vec3),
) -> Option<BoxHit> {
    let mut best: Option<BoxHit> = None;
    for &(id, pose) in boxes {
        let (local_he, local_off) = obb_for(id);
        let Some(t) = ray_hit_obb_with_offset(
            ray,
            pose.position(),
            pose.rotation(),
            pose.scale(),
            local_he,
            local_off,
        ) else {
            continue;
        };
        if !t.is_finite() || t > MAX_HIT_DISTANCE {
            continue;
        }
        if best.map(|b| t < b.t).unwrap_or(true) {
            best = Some(BoxHit { entity_id: id, t });
        }
    }
    best
}

/// Look-forward ray from Desktop eye + [`crate::scene::CameraLook`].
pub fn desktop_look_ray(eye: EntityPose, look: crate::scene::CameraLook) -> Ray {
    Ray {
        origin: eye.position(),
        dir: desktop_look_forward(look),
    }
}

/// Unit look forward matching [`SceneGpu::desktop_view_proj`] / [`desktop_look_ray`].
#[inline]
pub fn desktop_look_forward(look: crate::scene::CameraLook) -> Vec3 {
    let pitch = look.pitch.clamp(-1.54, 1.54);
    Vec3::new(
        look.yaw.sin() * pitch.cos(),
        pitch.sin(),
        -look.yaw.cos() * pitch.cos(),
    )
    .normalize_or_zero()
}

/// Horizon-locked board / head orientation: local −Z = `forward`, local +Y without world roll.
///
/// Prefer this over [`Quat::from_rotation_arc`] for **Desktop** Dash / Lens plates —
/// shortest-arc facing invents roll when pitch ≠ 0 (panels look "tilted" as the camera moves).
/// `yaw` seeds a stable right vector near zenith / nadir.
///
/// **XR asymmetry (accepted):** HMD head / aim quats keep real device roll; only the
/// Desktop mouse-look path uses this helper so the monitor plate stays horizon-locked.
#[inline]
pub fn horizon_locked_orient(forward: Vec3, yaw: f32) -> Quat {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    // Horizontal look on XZ from yaw (same convention as [`desktop_look_forward`]).
    let horizontal = Vec3::new(yaw.sin(), 0.0, -yaw.cos()).normalize_or_zero();
    let mut right = horizontal.cross(Vec3::Y).normalize_or_zero();
    if right.length_squared() < 1e-8 {
        right = Vec3::X;
    }
    // Local +Z faces the user (−forward); right × up = +Z.
    let back = -fwd;
    let mut up = back.cross(right).normalize_or_zero();
    if up.length_squared() < 1e-8 {
        up = Vec3::Y;
    }
    right = up.cross(back).normalize_or_zero();
    Quat::from_mat3(&glam::Mat3::from_cols(right, up, back))
}

/// Board-facing orientation so local −Z matches look forward (dash / context plate).
/// Horizon-locked (no roll) — see [`horizon_locked_orient`].
#[inline]
pub fn desktop_look_orient(look: crate::scene::CameraLook) -> Quat {
    horizon_locked_orient(desktop_look_forward(look), look.yaw)
}

/// Screen-pixel cursor → world ray through the Desktop perspective frustum.
pub fn screen_cursor_ray(mx: f32, my: f32, width: f32, height: f32, view: Mat4, proj: Mat4) -> Ray {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let ndc_x = (2.0 * mx / w) - 1.0;
    let ndc_y = 1.0 - (2.0 * my / h);
    let inv = (proj * view).inverse();
    let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
    let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
    Ray {
        origin: near,
        dir: (far - near).normalize_or_zero(),
    }
}

/// Convenience: hit using default [`BOX_HALF_EXTENT`].
#[cfg(test)]
pub fn pick_grabbable(ray: Ray, boxes: &[(u32, EntityPose)]) -> Option<BoxHit> {
    ray_hit_grabbable_boxes(ray, boxes, BOX_HALF_EXTENT)
}

/// Desktop pick pad added to Manifest half **before** Frame scale
/// (`(half + PAD) * scale`, not `half * scale + PAD`).
pub const DESKTOP_PICK_HALF_PAD: f32 = 0.12;

pub fn pick_grabbable_desktop(
    ray: Ray,
    boxes: &[(u32, EntityPose)],
    box_defs: &crate::scene::BoxDefs,
) -> Option<BoxHit> {
    ray_hit_grabbable_boxes_with_obbs(ray, boxes, |id| {
        let obb = box_defs.grab_hit_obb(id);
        (
            Vec3::from_array(obb.half_extents) + Vec3::splat(DESKTOP_PICK_HALF_PAD),
            Vec3::from_array(obb.offset),
        )
    })
}

#[cfg(test)]
mod tests;
