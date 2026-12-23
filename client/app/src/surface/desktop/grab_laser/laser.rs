//! Desktop 3D laser beam target resolution and curve construction.
//!
//! Guarantees: deterministic laser priority (Context > Held Grab > Spatial Lens > World Hit > Open Air)
//! and near-plane-safe beam origin offset.
//! Non-guarantees: wgpu laser pipeline submission.

use crate::gateway_scene::{GardenLaserFeedback, GARDEN_LASER_MAX_DISTANCE};
use crate::spatial_lens::{LaserCursorKind, QuadraticBezier3};
use crate::surface::xr::input::{laser_length_context_board, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH};
use crate::surface::xr::wgpu_overlays::LaserBeamDraw;
use crate::world_hit::{Ray, MAX_HIT_DISTANCE};

pub(in crate::surface::desktop) struct DesktopLaserInput {
    pub(in crate::surface::desktop) show_in_desktop: bool,
    pub(in crate::surface::desktop) owns_input: bool,
    pub(in crate::surface::desktop) dash_open: bool,
    pub(in crate::surface::desktop) look_captured: bool,
    pub(in crate::surface::desktop) spatial_lens_visible: bool,
    pub(in crate::surface::desktop) context_open: bool,
    pub(in crate::surface::desktop) context_hover: bool,
    pub(in crate::surface::desktop) context_board: Option<(glam::Vec3, glam::Quat)>,
    pub(in crate::surface::desktop) context_ray: Option<Ray>,
    pub(in crate::surface::desktop) held_aim: Option<glam::Vec3>,
    /// True while a Spatial Lens local reference grab token is held (s-905).
    pub(in crate::surface::desktop) holding_ref_grab: bool,
    /// `(smoothed_dir, hit_t, cursor_kind)` for Desktop Personal Lens.
    /// Desktop Lens uses `pick_panel`'s `t` directly (magnetic UV bending is XR-only).
    pub(in crate::surface::desktop) spatial_lens_hit: Option<(glam::Vec3, f32, LaserCursorKind)>,
    /// `(hit_t, cursor_kind)` when aiming at a world-space UIX `Canvas` widget (s-868).
    pub(in crate::surface::desktop) world_ui_hit: Option<(f32, LaserCursorKind)>,
    pub(in crate::surface::desktop) world_hit_t: Option<f32>,
    pub(in crate::surface::desktop) world_hit_peer_locked: bool,
    pub(in crate::surface::desktop) look_ray: Ray,
}

/// Pure resolver for Desktop `show_lasers_in_desktop_mode` gating, target priority, and cursor (#556).
///
/// Priority: Context Radial > Held Grab (matches XR tip lock) > Spatial Lens > World Hit > Open Air.
pub(in crate::surface::desktop) fn resolve_desktop_laser_draw(
    input: DesktopLaserInput,
) -> Option<LaserBeamDraw> {
    if !input.show_in_desktop || !input.owns_input || input.dash_open {
        return None;
    }
    if !input.look_captured && !input.spatial_lens_visible && !input.context_open {
        return None;
    }
    let (beam_ray, target, cursor) =
        if let (true, Some((c, o))) = (input.context_open, input.context_board) {
            let ctx_ray = input.context_ray.unwrap_or(input.look_ray);
            let len = laser_length_context_board(c, o, ctx_ray);
            let kind = if input.context_hover {
                LaserCursorKind::Interaction
            } else {
                LaserCursorKind::Default
            };
            (ctx_ray, ctx_ray.origin + ctx_ray.dir * len, kind)
        } else if let Some(aim) = input.held_aim {
            (input.look_ray, aim, LaserCursorKind::Grab)
        } else if let Some((dir, lens_t, kind)) = input.spatial_lens_hit {
            let tip = input.look_ray.origin + dir * (lens_t - LASER_TIP_GAP).max(0.01);
            (input.look_ray, tip, kind)
        } else if let Some((ui_t, kind)) = input.world_ui_hit {
            let len = (ui_t - LASER_TIP_GAP).clamp(0.01, MAX_HIT_DISTANCE);
            (
                input.look_ray,
                input.look_ray.origin + input.look_ray.dir * len,
                kind,
            )
        } else if let Some(t) = input.world_hit_t {
            let len = (t - LASER_TIP_GAP).clamp(0.01, MAX_HIT_DISTANCE);
            let kind = if input.holding_ref_grab {
                LaserCursorKind::RefGrab
            } else if input.world_hit_peer_locked {
                LaserCursorKind::PeerLocked
            } else {
                LaserCursorKind::Grab
            };
            (
                input.look_ray,
                input.look_ray.origin + input.look_ray.dir * len,
                kind,
            )
        } else {
            (
                input.look_ray,
                input.look_ray.origin + input.look_ray.dir * OPEN_AIR_LASER_LENGTH,
                if input.holding_ref_grab {
                    LaserCursorKind::RefGrab
                } else {
                    LaserCursorKind::Default
                },
            )
        };
    Some(build_desktop_laser_draw(beam_ray, target, cursor))
}

/// Builds a Desktop 3D laser beam starting from a slight lower-right hand offset so the
/// tube never clips the near plane at screen center (#556).
pub(in crate::surface::desktop) fn build_desktop_laser_draw(
    eye_ray: Ray,
    target: glam::Vec3,
    cursor: LaserCursorKind,
) -> LaserBeamDraw {
    let fwd = eye_ray.dir.normalize_or_zero();
    let ref_up = if fwd.y.abs() < 0.9 {
        glam::Vec3::Y
    } else {
        glam::Vec3::X
    };
    let right = fwd.cross(ref_up).normalize_or_zero();
    let up = right.cross(fwd).normalize_or_zero();
    let beam_origin = eye_ray.origin + right * 0.16 - up * 0.14 + fwd * 0.12;
    LaserBeamDraw {
        curve: QuadraticBezier3::from_raw_aim(
            beam_origin.to_array(),
            fwd.to_array(),
            target.to_array(),
        ),
        cursor,
    }
}

/// Inputs for resolving the Desktop 3D laser beam in local first-person garden exploration (s-1034).
pub(in crate::surface::desktop) struct GardenDesktopLaserInput {
    pub(in crate::surface::desktop) show_in_desktop: bool,
    pub(in crate::surface::desktop) laser_grab_allowed: bool,
    pub(in crate::surface::desktop) look_ray: Ray,
    pub(in crate::surface::desktop) feedback: GardenLaserFeedback,
}

/// Pure resolver for Desktop first-person garden 3D laser beam and tip cursor (s-1034).
pub(in crate::surface::desktop) fn resolve_garden_desktop_laser_draw(
    input: GardenDesktopLaserInput,
) -> Option<LaserBeamDraw> {
    if !input.show_in_desktop || !input.laser_grab_allowed {
        return None;
    }
    let dir = input.look_ray.dir.normalize_or_zero();
    if !input.look_ray.origin.is_finite() || !dir.is_finite() || dir.length_squared() <= 1e-8 {
        return None;
    }
    let ray = Ray {
        origin: input.look_ray.origin,
        dir,
    };
    let (target, cursor) = match input.feedback {
        GardenLaserFeedback::GrabbingCrystal { crystal_pos } => {
            if !crystal_pos.iter().all(|v| v.is_finite()) {
                return None;
            }
            (glam::Vec3::from_array(crystal_pos), LaserCursorKind::Grab)
        }
        GardenLaserFeedback::HoverCrystal { hit_t } => {
            if !hit_t.is_finite() {
                return None;
            }
            let len = (hit_t - LASER_TIP_GAP).clamp(0.01, GARDEN_LASER_MAX_DISTANCE);
            (ray.origin + ray.dir * len, LaserCursorKind::Grab)
        }
        GardenLaserFeedback::HoverPedestal { hit_t } => {
            if !hit_t.is_finite() {
                return None;
            }
            let len = (hit_t - LASER_TIP_GAP).clamp(0.01, GARDEN_LASER_MAX_DISTANCE);
            (ray.origin + ray.dir * len, LaserCursorKind::Interaction)
        }
        GardenLaserFeedback::OpenAir => (
            ray.origin + ray.dir * OPEN_AIR_LASER_LENGTH,
            LaserCursorKind::Default,
        ),
    };
    Some(build_desktop_laser_draw(ray, target, cursor))
}
