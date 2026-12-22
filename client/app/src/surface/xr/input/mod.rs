//! XR UI intent: menu toggle + controller ray vs head-locked dash quad / world boxes.
//!
//! system_ui stays device-agnostic; this module maps XR poses → canvas pixels.
//! Dash plane hits share [`crate::spatial_lens::hit`] OBB→UV (x00fa F3).
//! Laser beam length / ray math live here; Bezier curve draw is in `wgpu_overlays` (s-554).
//! World OBB hits live in [`crate::world_hit`] (shared with Desktop Grab; x002b).
//! Grab hold Intent (entity + world aim) is written in wgpu_session (x0011).

use glam::{Quat, Vec3};

use crate::spatial_lens::{ray_dash_canvas_uv, GpuPanelHeader};
#[cfg(test)]
use crate::system_ui::dash_panel::dash_board_world_matrix_at;
use crate::system_ui::dash_panel::XrDashViewport;
#[cfg(test)]
pub use crate::system_ui::dash_panel::{
    DESKTOP_QUAD_DISTANCE, DESKTOP_QUAD_HEIGHT, DESKTOP_QUAD_WIDTH, QUAD_DISTANCE, QUAD_HEIGHT,
    QUAD_WIDTH,
};
pub use crate::world_hit::Ray;
use crate::world_hit::MAX_HIT_DISTANCE;

/// Open-air beam length when the laser is not hitting any board or grabbable object (meters).
/// Separated from [`MAX_HIT_DISTANCE`] so world raycasts can reach distant objects (#562)
/// without drawing a 10 km open-air beam on miss.
pub const OPEN_AIR_LASER_LENGTH: f32 = 5.0;

/// Stop the beam this far short of the dash plane so the tip sits in front (same projection as UI).
pub const LASER_TIP_GAP: f32 = 0.02;

/// Half-width (radius) of the 4-sided Bezier laser tube cross-section in meters (s-554).
pub const LASER_RADIUS: f32 = 0.004;

/// Which head-locked / Dash board won the nearest-ray pick (x0102).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiBoardHitKind {
    Candidates,
    Keyboard,
    Dash,
}

/// Nearest UI board under a ray (candidate / KB / Dash).
#[derive(Clone, Copy, Debug)]
pub struct NearestUiBoardHit {
    pub kind: UiBoardHitKind,
    pub hit: DashQuadHit,
}

/// Pick nearest among optional candidate / keyboard / Dash hits.
pub fn nearest_ui_board_hit(
    cand: Option<DashQuadHit>,
    kb: Option<DashQuadHit>,
    dash: Option<DashQuadHit>,
) -> Option<NearestUiBoardHit> {
    let mut best: Option<NearestUiBoardHit> = None;
    for (kind, hit) in [
        (UiBoardHitKind::Candidates, cand),
        (UiBoardHitKind::Keyboard, kb),
        (UiBoardHitKind::Dash, dash),
    ] {
        let Some(hit) = hit else { continue };
        if best.map(|b| hit.t < b.hit.t).unwrap_or(true) {
            best = Some(NearestUiBoardHit { kind, hit });
        }
    }
    best
}

/// Ray-pick Dash / official KB / candidate strip using the shared [`XrDashViewport`]
/// (pointer + click + draw share the exact same board · x0102 / s-994).
pub fn pick_open_dash_ui_board(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    viewport: XrDashViewport,
    keyboard_visible: bool,
    candidates_visible: bool,
) -> Option<NearestUiBoardHit> {
    let kb = if keyboard_visible {
        ray_hit_keyboard_board(head_pos, head_orient, ray)
    } else {
        None
    };
    let cand = if candidates_visible {
        ray_hit_candidates_board(head_pos, head_orient, ray)
    } else {
        None
    };
    let dash = ray_hit_dash_quad_viewport(head_pos, head_orient, ray, viewport);
    nearest_ui_board_hit(cand, kb, dash)
}

/// Ray vs head-locked XR Dash board using [`XrDashViewport`] (hit ↔ draw contract · s-994).
pub fn ray_hit_dash_quad_viewport(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    viewport: XrDashViewport,
) -> Option<DashQuadHit> {
    let header = viewport.header(head_pos, head_orient);
    let (t, px, py) = ray_dash_canvas_uv(ray, &header)?;
    Some(DashQuadHit { t, px, py })
}

/// Plane hit of aim ray vs dash quad. `t` is ray distance; `(px,py)` are canvas pixels if in bounds.
#[derive(Clone, Copy, Debug)]
pub struct DashQuadHit {
    pub t: f32,
    pub px: f32,
    pub py: f32,
}

/// Intersect ray with the dash quad plane. Returns canvas pixel coords if hit (front face).
#[cfg(test)]
pub fn ray_hit_dash_quad(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
) -> Option<(f32, f32)> {
    ray_hit_dash_quad_full(head_pos, head_orient, ray, canvas_w, canvas_h).map(|h| (h.px, h.py))
}

/// Desktop-sized spatial-board hit (legacy meters; Desktop Dash is screen-space · x00fa).
#[cfg(test)]
pub fn ray_hit_desktop_dash_quad(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
) -> Option<(f32, f32)> {
    ray_hit_dash_quad_meters(
        head_pos,
        head_orient,
        ray,
        canvas_w,
        canvas_h,
        DESKTOP_QUAD_WIDTH,
        DESKTOP_QUAD_HEIGHT,
        DESKTOP_QUAD_DISTANCE,
    )
    .map(|h| (h.px, h.py))
}

/// Same as [`ray_hit_dash_quad`] but also returns ray distance `t` (XR meters).
#[cfg(test)]
pub fn ray_hit_dash_quad_full(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
) -> Option<DashQuadHit> {
    ray_hit_dash_quad_meters(
        head_pos,
        head_orient,
        ray,
        canvas_w,
        canvas_h,
        QUAD_WIDTH,
        QUAD_HEIGHT,
        QUAD_DISTANCE,
    )
}

/// Build the same head-locked header Dash pack uses (hit ↔ draw contract · x00fa).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn dash_hit_header(
    head_pos: Vec3,
    head_orient: Quat,
    canvas_w: f32,
    canvas_h: f32,
    width_m: f32,
    height_m: f32,
    distance_m: f32,
) -> GpuPanelHeader {
    GpuPanelHeader {
        world_matrix: dash_board_world_matrix_at(head_pos, head_orient, distance_m)
            .to_cols_array_2d(),
        dimensions: [canvas_w, canvas_h, width_m, height_m],
        prim_start_index: 0,
        prim_count: 0,
        lod_level: 0,
        _pad: 0,
    }
}

/// Ray vs head-locked dash plane with explicit board meters (via shared `hit.rs`).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn ray_hit_dash_quad_meters(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
    width_m: f32,
    height_m: f32,
    distance_m: f32,
) -> Option<DashQuadHit> {
    let header = dash_hit_header(
        head_pos,
        head_orient,
        canvas_w,
        canvas_h,
        width_m,
        height_m,
        distance_m,
    );
    let (t, px, py) = ray_dash_canvas_uv(ray, &header)?;
    Some(DashQuadHit { t, px, py })
}

/// Beam length for drawing: hit distance minus [`LASER_TIP_GAP`], or [`OPEN_AIR_LASER_LENGTH`] on miss.
/// Prefer [`laser_length_dash_and_keyboard`] when the official KB board may be visible.
#[cfg(test)]
pub fn laser_length(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
) -> f32 {
    laser_length_dash_and_keyboard(head_pos, head_orient, ray, canvas_w, canvas_h, false)
}

/// Dash ± optional official keyboard board (closer hit wins · x0101).
#[cfg(test)]
pub fn laser_length_dash_and_keyboard(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
    keyboard_visible: bool,
) -> f32 {
    laser_length_dash_keyboard_candidates(
        head_pos,
        head_orient,
        ray,
        canvas_w,
        canvas_h,
        keyboard_visible,
        false,
    )
}

/// Beam length vs Dash + official KB + IME candidate strip (x0101 / x0102).
#[cfg(test)]
pub fn laser_length_dash_keyboard_candidates(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
    keyboard_visible: bool,
    candidates_visible: bool,
) -> f32 {
    let dash_t =
        ray_hit_dash_quad_full(head_pos, head_orient, ray, canvas_w, canvas_h).map(|h| h.t);
    let kb_t = if keyboard_visible {
        ray_hit_keyboard_board(head_pos, head_orient, ray).map(|h| h.t)
    } else {
        None
    };
    let cand_t = if candidates_visible {
        ray_hit_candidates_board(head_pos, head_orient, ray).map(|h| h.t)
    } else {
        None
    };
    let nearest = [dash_t, kb_t, cand_t]
        .into_iter()
        .flatten()
        .reduce(f32::min);
    nearest
        .map(|t| (t - LASER_TIP_GAP).max(0.01))
        .unwrap_or(OPEN_AIR_LASER_LENGTH)
        .clamp(0.01, MAX_HIT_DISTANCE)
}

/// Ray vs official keyboard head-locked board (separate from Dash · x0101).
pub fn ray_hit_keyboard_board(head_pos: Vec3, head_orient: Quat, ray: Ray) -> Option<DashQuadHit> {
    use crate::virtual_keyboard::{
        keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
    };
    let (width_m, height_m) = keyboard_board_size();
    let header = GpuPanelHeader {
        world_matrix: keyboard_board_world_matrix(head_pos, head_orient).to_cols_array_2d(),
        dimensions: [KB_CANVAS_W, KB_CANVAS_H, width_m, height_m],
        prim_start_index: 0,
        prim_count: 0,
        lod_level: 0,
        _pad: 0,
    };
    let (t, px, py) = ray_dash_canvas_uv(ray, &header)?;
    Some(DashQuadHit { t, px, py })
}

/// Ray vs OS IME candidate strip (x0102).
pub fn ray_hit_candidates_board(
    head_pos: Vec3,
    head_orient: Quat,
    ray: Ray,
) -> Option<DashQuadHit> {
    use crate::ime_candidates::{
        candidates_board_size, candidates_board_world_matrix, CAND_CANVAS_H, CAND_CANVAS_W,
    };
    let (width_m, height_m) = candidates_board_size();
    let header = GpuPanelHeader {
        world_matrix: candidates_board_world_matrix(head_pos, head_orient).to_cols_array_2d(),
        dimensions: [CAND_CANVAS_W, CAND_CANVAS_H, width_m, height_m],
        prim_start_index: 0,
        prim_count: 0,
        lod_level: 0,
        _pad: 0,
    };
    let (t, px, py) = ray_dash_canvas_uv(ray, &header)?;
    Some(DashQuadHit { t, px, py })
}

/// Beam length from an already-computed world grabbable OBB hit (dash closed / world pointer).
pub fn laser_length_from_world_hit(hit: Option<crate::world_hit::BoxHit>) -> f32 {
    hit.map(|h| (h.t - LASER_TIP_GAP).clamp(0.01, MAX_HIT_DISTANCE))
        .unwrap_or(OPEN_AIR_LASER_LENGTH)
}

pub fn pose_to_ray(pos: Vec3, orient: Quat) -> Ray {
    Ray {
        origin: pos,
        dir: (orient * Vec3::NEG_Z).normalize_or_zero(),
    }
}

/// Align `raw_orient` so local -Z matches `smoothed_dir`, preserving twist (x00f5 L2).
///
/// Uses the shortest arc from the raw forward to the smoothed unit direction.
/// Degenerate / near-zero `smoothed_dir` returns `raw_orient` unchanged.
/// Near-opposite (`dot ≈ -1`) uses a stable perpendicular 180° flip (avoids
/// `from_rotation_arc` axis jitter).
pub fn aim_orient_from_smoothed_dir(raw_orient: Quat, smoothed_dir: Vec3) -> Quat {
    let target = smoothed_dir.normalize_or_zero();
    if target.length_squared() < 1e-12 {
        return raw_orient;
    }
    let raw_fwd = (raw_orient * Vec3::NEG_Z).normalize_or_zero();
    if raw_fwd.length_squared() < 1e-12 {
        return Quat::from_rotation_arc(Vec3::NEG_Z, target) * raw_orient;
    }
    let dot = raw_fwd.dot(target);
    if dot < -0.999_999 {
        let helper = if raw_fwd.x.abs() < 0.9 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let axis = raw_fwd.cross(helper).normalize_or_zero();
        if axis.length_squared() < 1e-12 {
            return Quat::from_rotation_arc(Vec3::NEG_Z, target) * raw_orient;
        }
        return Quat::from_axis_angle(axis, std::f32::consts::PI) * raw_orient;
    }
    Quat::from_rotation_arc(raw_fwd, target) * raw_orient
}

pub fn openxr_pose_to_isometry(pose: openxr::Posef) -> (Vec3, Quat) {
    let p = pose.position;
    let o = pose.orientation;
    (
        Vec3::new(p.x, p.y, p.z),
        Quat::from_xyzw(o.x, o.y, o.z, o.w),
    )
}

/// Freeze Context board in world at open/re-anchor (aim forward + face head).
///
/// Returns `(center, face_orient)`. Draw with unscaled
/// [`crate::system_ui::dash_panel::context_board_world_matrix`] + `dimensions` meters
/// (x00f8 S3). Hit uses the same center/orient via [`classify_context_board_ray`].
pub fn freeze_context_board(aim_pos: Vec3, aim_orient: Quat, head_orient: Quat) -> (Vec3, Quat) {
    let forward = aim_orient * Vec3::NEG_Z;
    let center = aim_pos + forward * crate::context_radial::CONTEXT_FORWARD_M;
    (center, head_orient)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContextBoardRayHit {
    /// Inside the board rect — use exact UV.
    Inside { px: f32, py: f32 },
    /// Outside hard rect but within leave pad — pointer clamped to board edge.
    Edge { px: f32, py: f32 },
    /// No plane hit or beyond leave pad.
    Miss,
}

/// Classify aim vs frozen board: Inside / Edge (keep open) / Miss (leave candidate).
pub fn classify_context_board_ray(
    board_center: Vec3,
    board_orient: Quat,
    ray: Ray,
    canvas_w: f32,
    canvas_h: f32,
) -> ContextBoardRayHit {
    let Some((_t, x, y)) = context_board_hit_local(board_center, board_orient, ray) else {
        return ContextBoardRayHit::Miss;
    };
    let (board_w, board_h) = crate::context_radial::context_board_size(canvas_w, canvas_h);
    let half_w = board_w * 0.5;
    let half_h = board_h * 0.5;
    let leave_w = half_w * crate::context_radial::MENU_LEAVE_PAD;
    let leave_h = half_h * crate::context_radial::MENU_LEAVE_PAD;
    if x.abs() > leave_w || y.abs() > leave_h {
        return ContextBoardRayHit::Miss;
    }
    let cx = x.clamp(-half_w, half_w);
    let cy = y.clamp(-half_h, half_h);
    let u = (cx / board_w) + 0.5;
    let v = 0.5 - (cy / board_h);
    let px = u * canvas_w;
    let py = v * canvas_h;
    if x.abs() <= half_w && y.abs() <= half_h {
        ContextBoardRayHit::Inside { px, py }
    } else {
        ContextBoardRayHit::Edge { px, py }
    }
}

/// Laser length to the frozen Context board plane (or open-air default if miss).
pub fn laser_length_context_board(board_center: Vec3, board_orient: Quat, ray: Ray) -> f32 {
    match context_board_hit_local(board_center, board_orient, ray) {
        Some((t, _, _)) if t > 0.0 => (t - LASER_TIP_GAP).max(0.01),
        _ => OPEN_AIR_LASER_LENGTH,
    }
}

fn context_board_hit_local(
    board_center: Vec3,
    board_orient: Quat,
    ray: Ray,
) -> Option<(f32, f32, f32)> {
    let forward = board_orient * Vec3::NEG_Z;
    let right = board_orient * Vec3::X;
    let up = board_orient * Vec3::Y;
    let normal = -forward;
    let denom = ray.dir.dot(normal);
    if denom.abs() < 1e-5 {
        return None;
    }
    let t = (board_center - ray.origin).dot(normal) / denom;
    if t < 0.0 {
        return None;
    }
    let hit = ray.origin + ray.dir * t;
    let local = hit - board_center;
    Some((t, local.dot(right), local.dot(up)))
}

#[cfg(test)]
mod tests;
