//! Client-local Desktop first-person 3D laser grab for `gateway_scene` (s-1034).
//!
//! Guarantees:
//! - Allows aiming at the crystal and pedestal with the first-person look ray while Dash is
//!   closed and look-capture is active (`GardenInputGate::allows_laser_grab`), carrying the
//!   crystal with RMB hold while walking/looking, adjusting hold distance with mouse wheel,
//!   snapping/placing onto the pedestal on release, and reversibly resetting a placed crystal.
//! - Uses the exact same 3D garden-space hit volumes (`ray_hit_crystal_garden_space` /
//!   `ray_hit_pedestal_garden_space`) as XR and 2D pointer interaction.
//! - Releases any held crystal fail-closed on look-capture release, Dash open, Esc, focus loss,
//!   resize/suspend, handoff, or gate block, without ever disturbing Welcome 2D pointer drags
//!   when no laser grab is active.
//! - Stays 100% client-local with zero connection to shared-world `held_grab`, `MoveIntent`,
//!   `SceneStore`, Zenoh, or `host-server`.
//!
//! Non-guarantees:
//! - Shared-world object scaling, rotation (`E`+mouse), peer leasing, or physics.

#![forbid(unsafe_code)]

use std::time::Instant;

use glam::Vec3;

use super::hit_test::{
    is_world_pos_over_pedestal, ray_hit_crystal_garden_space, ray_hit_pedestal_garden_space,
    XR_GARDEN_MAX_RAY_DISTANCE,
};
use super::interaction::GardenInteractionState;
use super::scene::{CRYSTAL_DRAG_Y, CRYSTAL_IDLE_POS, PEDESTAL_POS};
use super::state::GardenTouchPhase;

/// Maximum ray pick distance in garden space (meters; matches XR garden ray distance).
pub const GARDEN_LASER_MAX_DISTANCE: f32 = XR_GARDEN_MAX_RAY_DISTANCE;

/// Minimum laser-grab hold distance from the first-person eye (meters).
pub const GARDEN_LASER_MIN_GRAB_DISTANCE: f32 = 0.6;

/// Maximum laser-grab hold distance from the first-person eye (meters).
pub const GARDEN_LASER_MAX_GRAB_DISTANCE: f32 = 8.0;

/// Exponential distance multiplier per mouse wheel notch (matches Desktop world Grab `#562`).
const GARDEN_LASER_SCROLL_LOG_STEP: f32 = 0.15;

/// Minimum world-space movement (meters) before RMB hold-move counts as a drag carry.
const GARDEN_LASER_DRAG_MOVE_THRESHOLD_M: f32 = 0.08;

/// Walkable-space crystal carry bounds so carried crystals never clip below islands or drift to infinity.
const LASER_CARRY_MIN_X: f32 = -6.0;
const LASER_CARRY_MAX_X: f32 = 6.0;
const LASER_CARRY_MIN_Y: f32 = 0.15;
const LASER_CARRY_MAX_Y: f32 = 4.0;
const LASER_CARRY_MIN_Z: f32 = -8.0;
const LASER_CARRY_MAX_Z: f32 = 4.0;

/// Vertical catch range (meters) above the pedestal within which releasing a carried crystal snaps it onto the pedestal.
const PEDESTAL_DROP_MIN_Y: f32 = -0.35;
const PEDESTAL_DROP_MAX_Y: f32 = 2.20;

/// Pure target feedback describing what the Desktop first-person garden laser is currently pointing at or holding.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum GardenLaserFeedback {
    /// Look ray did not hit an interactive garden target (open air).
    #[default]
    OpenAir,
    /// Look ray is hovering the crystal at distance `hit_t` meters.
    HoverCrystal { hit_t: f32 },
    /// Look ray is hovering the pedestal drop target at distance `hit_t` meters.
    HoverPedestal { hit_t: f32 },
    /// Crystal is actively carried by laser grab at `crystal_pos` in garden space.
    GrabbingCrystal { crystal_pos: [f32; 3] },
}

/// Client-local controller for Desktop first-person 3D laser grab in `gateway_scene` (s-1034).
#[derive(Clone, Debug)]
pub struct GardenLaserGrabController {
    grabbing: bool,
    grab_distance: f32,
    drag_start_world: [f32; 3],
    drag_moved: bool,
    drag_origin_phase: GardenTouchPhase,
}

impl Default for GardenLaserGrabController {
    fn default() -> Self {
        Self::new()
    }
}

impl GardenLaserGrabController {
    /// Create a fresh idle laser-grab controller.
    pub const fn new() -> Self {
        Self {
            grabbing: false,
            grab_distance: 2.0,
            drag_start_world: CRYSTAL_IDLE_POS,
            drag_moved: false,
            drag_origin_phase: GardenTouchPhase::Idle,
        }
    }

    /// True while the user is actively carrying the garden crystal via first-person RMB laser grab.
    #[inline]
    pub const fn is_grabbing(&self) -> bool {
        self.grabbing
    }

    /// Current laser-grab hold distance in meters.
    #[cfg(test)]
    #[inline]
    pub const fn grab_distance(&self) -> f32 {
        self.grab_distance
    }

    /// Clear controller state without touching `GardenInteractionState` (used when `garden.reset_all()` already ran).
    pub fn clear_state_only(&mut self) {
        self.grabbing = false;
        self.grab_distance = 2.0;
        self.drag_start_world = CRYSTAL_IDLE_POS;
        self.drag_moved = false;
        self.drag_origin_phase = GardenTouchPhase::Idle;
    }

    /// Cancel an active first-person laser grab and restore pre-drag crystal phase.
    ///
    /// Idempotent no-op when not actively laser-grabbing so Welcome 2D drags are never disturbed.
    pub fn cancel(&mut self, garden: &mut GardenInteractionState, now: Instant) {
        if !self.grabbing {
            return;
        }
        let moved = self.drag_moved;
        let origin = self.drag_origin_phase;
        self.clear_state_only();
        garden.clear_drag_fields();
        garden.pressed = false;
        garden.hovered = false;
        garden.pedestal_hovered = false;
        if moved {
            garden.phase = origin;
        }
        garden.note_visual_change(now);
    }

    /// Adjust the laser-grab hold distance with a mouse wheel scroll delta while grabbing.
    ///
    /// Returns `true` when the distance was updated.
    pub fn adjust_distance(&mut self, scroll_steps: f32) -> bool {
        if !self.grabbing || !scroll_steps.is_finite() || scroll_steps == 0.0 {
            return false;
        }
        let factor = (scroll_steps * GARDEN_LASER_SCROLL_LOG_STEP).exp();
        if !factor.is_finite() {
            return false;
        }
        let next = (self.grab_distance * factor).clamp(
            GARDEN_LASER_MIN_GRAB_DISTANCE,
            GARDEN_LASER_MAX_GRAB_DISTANCE,
        );
        let changed = (next - self.grab_distance).abs() > 1e-6;
        self.grab_distance = next;
        changed
    }

    /// Handle Desktop RMB press/release while in first-person garden exploration mode.
    ///
    /// Returns `true` when the event interacted with the garden crystal, pedestal, or active grab.
    pub fn on_right_button(
        &mut self,
        allowed: bool,
        ray_origin: Vec3,
        ray_dir: Vec3,
        pressed: bool,
        garden: &mut GardenInteractionState,
        now: Instant,
    ) -> bool {
        if !allowed {
            self.cancel(garden, now);
            return false;
        }
        let Some((origin, dir)) = sanitize_ray(ray_origin, ray_dir) else {
            self.cancel(garden, now);
            return false;
        };

        if !pressed {
            return self.handle_release(origin, dir, garden, now);
        }

        if self.grabbing {
            self.cancel(garden, now);
        }

        // 1. Crystal hit: start laser grab (unplaced) or reversibly reset (already placed on pedestal).
        let base_visual = garden.hit_test_visual_state();
        if ray_hit_crystal_garden_space(origin, dir, GARDEN_LASER_MAX_DISTANCE, base_visual)
            .is_some()
        {
            match garden.phase() {
                GardenTouchPhase::Idle => {
                    self.begin_grab(origin, dir, GardenTouchPhase::Idle, garden, now);
                    garden.phase = GardenTouchPhase::FirstScaffoldSpawned;
                    garden.note_visual_change(now);
                }
                GardenTouchPhase::FirstScaffoldSpawned => {
                    self.begin_grab(
                        origin,
                        dir,
                        GardenTouchPhase::FirstScaffoldSpawned,
                        garden,
                        now,
                    );
                }
                GardenTouchPhase::BridgeBuilding { .. } | GardenTouchPhase::BridgeComplete => {
                    self.clear_state_only();
                    garden.pressed = false;
                    let _ = garden.reset_to_idle(now);
                }
            }
            return true;
        }

        // 2. Pedestal hit while crystal is already selected: place immediately.
        if garden.phase() == GardenTouchPhase::FirstScaffoldSpawned
            && ray_hit_pedestal_garden_space(origin, dir, GARDEN_LASER_MAX_DISTANCE).is_some()
        {
            garden.pressed = false;
            garden.place_crystal_on_pedestal(now);
            return true;
        }

        false
    }

    /// Update per-frame hover and active laser-grab carry position from the current first-person look ray.
    pub fn update_aim(
        &mut self,
        allowed: bool,
        ray_origin: Vec3,
        ray_dir: Vec3,
        garden: &mut GardenInteractionState,
        now: Instant,
    ) -> GardenLaserFeedback {
        if !allowed {
            self.cancel(garden, now);
            return GardenLaserFeedback::OpenAir;
        }
        let Some((origin, dir)) = sanitize_ray(ray_origin, ray_dir) else {
            self.cancel(garden, now);
            return GardenLaserFeedback::OpenAir;
        };

        if self.grabbing {
            let prev_pos = garden.drag_world_pos;
            let prev_ped = garden.pedestal_hovered;
            let ped_hit =
                ray_hit_pedestal_garden_space(origin, dir, GARDEN_LASER_MAX_DISTANCE).is_some();
            let raw_target = origin + dir * self.grab_distance;
            let clamped_target = clamp_laser_carry_pos(raw_target);
            let moved_sq = (Vec3::from_array(clamped_target)
                - Vec3::from_array(self.drag_start_world))
            .length_squared();
            if moved_sq >= GARDEN_LASER_DRAG_MOVE_THRESHOLD_M * GARDEN_LASER_DRAG_MOVE_THRESHOLD_M {
                self.drag_moved = true;
                garden.drag_moved = true;
            }

            let over_ped = is_laser_grab_pos_over_pedestal(clamped_target);
            if self.drag_moved && (ped_hit || over_ped) {
                garden.drag_world_pos = Some([PEDESTAL_POS[0], CRYSTAL_DRAG_Y, PEDESTAL_POS[2]]);
                garden.pedestal_hovered = true;
            } else if self.drag_moved {
                garden.drag_world_pos = Some(clamped_target);
                garden.pedestal_hovered = false;
            } else {
                garden.drag_world_pos = Some(CRYSTAL_IDLE_POS);
                garden.pedestal_hovered = false;
            }

            if garden.drag_world_pos != prev_pos || garden.pedestal_hovered != prev_ped {
                garden.note_visual_change(now);
            }
            let crystal_pos = garden.drag_world_pos.unwrap_or(CRYSTAL_IDLE_POS);
            return GardenLaserFeedback::GrabbingCrystal { crystal_pos };
        }

        let base_visual = garden.hit_test_visual_state();
        let crystal_t =
            ray_hit_crystal_garden_space(origin, dir, GARDEN_LASER_MAX_DISTANCE, base_visual);
        let ped_t =
            if crystal_t.is_none() && garden.phase() == GardenTouchPhase::FirstScaffoldSpawned {
                ray_hit_pedestal_garden_space(origin, dir, GARDEN_LASER_MAX_DISTANCE)
            } else {
                None
            };

        let prev_h = garden.hovered;
        let prev_p = garden.pedestal_hovered;
        let prev_pr = garden.pressed;
        garden.hovered = crystal_t.is_some();
        garden.pedestal_hovered = ped_t.is_some();
        if !garden.hovered {
            garden.pressed = false;
        }
        if garden.hovered != prev_h
            || garden.pedestal_hovered != prev_p
            || garden.pressed != prev_pr
        {
            garden.note_visual_change(now);
        }

        if let Some(hit_t) = crystal_t {
            GardenLaserFeedback::HoverCrystal { hit_t }
        } else if let Some(hit_t) = ped_t {
            GardenLaserFeedback::HoverPedestal { hit_t }
        } else {
            GardenLaserFeedback::OpenAir
        }
    }

    fn begin_grab(
        &mut self,
        origin: Vec3,
        dir: Vec3,
        origin_phase: GardenTouchPhase,
        garden: &mut GardenInteractionState,
        now: Instant,
    ) {
        let crystal_center = Vec3::from_array(CRYSTAL_IDLE_POS);
        let dist = (crystal_center - origin).length().clamp(
            GARDEN_LASER_MIN_GRAB_DISTANCE,
            GARDEN_LASER_MAX_GRAB_DISTANCE,
        );
        let start_world = clamp_laser_carry_pos(origin + dir * dist);
        self.grabbing = true;
        self.grab_distance = dist;
        self.drag_start_world = start_world;
        self.drag_moved = false;
        self.drag_origin_phase = origin_phase;

        garden.hovered = true;
        garden.pressed = true;
        garden.dragging = true;
        garden.drag_moved = false;
        garden.drag_origin_phase = origin_phase;
        garden.drag_world_pos = Some(CRYSTAL_IDLE_POS);
        garden.note_visual_change(now);
    }

    fn handle_release(
        &mut self,
        origin: Vec3,
        dir: Vec3,
        garden: &mut GardenInteractionState,
        now: Instant,
    ) -> bool {
        if !self.grabbing {
            return false;
        }
        let ped_hit =
            ray_hit_pedestal_garden_space(origin, dir, GARDEN_LASER_MAX_DISTANCE).is_some();
        let clamped_target = clamp_laser_carry_pos(origin + dir * self.grab_distance);
        let moved_sq = (Vec3::from_array(clamped_target) - Vec3::from_array(self.drag_start_world))
            .length_squared();
        let moved = self.drag_moved
            || moved_sq >= GARDEN_LASER_DRAG_MOVE_THRESHOLD_M * GARDEN_LASER_DRAG_MOVE_THRESHOLD_M;
        let over_ped = is_laser_grab_pos_over_pedestal(clamped_target);
        let origin_phase = self.drag_origin_phase;

        self.clear_state_only();
        garden.clear_drag_fields();
        garden.pressed = false;
        garden.pedestal_hovered = false;

        if moved {
            if ped_hit || over_ped {
                garden.place_crystal_on_pedestal(now);
            } else {
                garden.phase = origin_phase;
                garden.note_visual_change(now);
            }
        } else {
            // Short RMB click without moving toggles Idle <-> FirstScaffoldSpawned.
            if origin_phase == GardenTouchPhase::FirstScaffoldSpawned {
                garden.phase = GardenTouchPhase::Idle;
            }
            garden.note_visual_change(now);
        }
        true
    }
}

#[inline]
fn sanitize_ray(ray_origin: Vec3, ray_dir: Vec3) -> Option<(Vec3, Vec3)> {
    if !ray_origin.is_finite() || !ray_dir.is_finite() {
        return None;
    }
    let dir = ray_dir.normalize_or_zero();
    if !dir.is_finite() || dir.length_squared() <= 1e-8 {
        return None;
    }
    Some((ray_origin, dir))
}

#[inline]
fn clamp_laser_carry_pos(pos: Vec3) -> [f32; 3] {
    if !pos.is_finite() {
        return CRYSTAL_IDLE_POS;
    }
    [
        pos.x.clamp(LASER_CARRY_MIN_X, LASER_CARRY_MAX_X),
        pos.y.clamp(LASER_CARRY_MIN_Y, LASER_CARRY_MAX_Y),
        pos.z.clamp(LASER_CARRY_MIN_Z, LASER_CARRY_MAX_Z),
    ]
}

#[inline]
fn is_laser_grab_pos_over_pedestal(world_pos: [f32; 3]) -> bool {
    world_pos[1].is_finite()
        && (PEDESTAL_DROP_MIN_Y..=PEDESTAL_DROP_MAX_Y).contains(&world_pos[1])
        && is_world_pos_over_pedestal(world_pos)
}
