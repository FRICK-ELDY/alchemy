//! Client-local first-person locomotion, camera spec, and walkable bounds for `gateway_scene` (s-1027).
//!
//! Guarantees:
//! - Maintains client-local horizontal position (`xz`), eye elevation, `yaw` / `pitch`, and
//!   `Z` half-speed toggle strictly inside `gateway_scene/` with zero connection to shared
//!   `user_root`, `SceneStore`, Zenoh, `MoveIntent`, or `host-server`.
//! - Constrains walking to the near island, currently visible bridge scaffolds, and the far
//!   island once all bridge scaffolds are in place (`visible_scaffolds >= BRIDGE_SCAFFOLD_COUNT`),
//!   sliding smoothly along edges and safely returning to the near-island spawn if a bridge reset
//!   leaves the camera off walkable ground.
//! - Uses the same mouse-look convention (`+dx -> +yaw`, `+dy -> -pitch`) and speed modifiers
//!   (`Shift` x2, `Z` x0.5) as shared-world Desktop locomotion.
//! - Sanitizes non-finite deltas and inputs fail-closed so camera matrices stay finite.
//!
//! Non-guarantees:
//! - Shared-world physics (`shared-sim`), vertical flight (`Space`/`C`), peer synchronization,
//!   persistence across sessions, XR garden locomotion, or F5 third-person avatar POV.

#![forbid(unsafe_code)]

use std::time::Instant;

use glam::Vec3;

use super::camera::first_person_forward;
pub use super::camera::{GardenCameraCacheKey, GardenCameraSpec};
use super::scene::BRIDGE_SCAFFOLD_Z;
use super::state::BRIDGE_SCAFFOLD_COUNT;

/// Default first-person spawn `[x, z]` on the near island facing the pedestal, bridge, and far island.
pub const GARDEN_SPAWN_XZ: [f32; 2] = [0.0, 1.15];

/// Default first-person yaw in radians (`0.0` faces `-Z` toward the pedestal and far island).
pub const GARDEN_SPAWN_YAW: f32 = 0.0;

/// Default first-person pitch in radians (slight downward tilt toward the island and bridge).
pub const GARDEN_SPAWN_PITCH: f32 = -0.15;

/// Eye height above the walkable island/bridge top surface in meters.
pub const GARDEN_EYE_HEIGHT: f32 = 1.25;

/// Base first-person walking speed in meters per second.
pub const GARDEN_WALK_SPEED: f32 = 2.6;

/// Sprint multiplier when `Shift` is held (matches Desktop `DESKTOP_MOVE_SPRINT_MUL`).
pub const GARDEN_SPRINT_MUL: f32 = 2.0;

/// Half-speed multiplier when `Z` toggle is active (matches Desktop `DESKTOP_MOVE_HALF_MUL`).
pub const GARDEN_HALF_SPEED_MUL: f32 = 0.5;

/// Maximum per-frame delta time applied to local garden movement (prevents large jumps on stall).
pub const GARDEN_MAX_STEP_DT_SECS: f32 = 0.1;

/// Near-island walkable deck geometry (matches `scene.rs` `NearIsland` cube minus foot margin).
const NEAR_ISLAND_CENTER: [f32; 2] = [0.0, 0.15];
const NEAR_ISLAND_ROT_Y: f32 = 0.18;
const NEAR_ISLAND_HALF_X: f32 = 1.45;
const NEAR_ISLAND_HALF_Z: f32 = 1.20;
const NEAR_ISLAND_TOP_Y: f32 = -0.26;

/// Bridge walkable corridor geometry (matches `scene.rs` `BRIDGE_SCAFFOLD_Z` cubes minus margin).
const BRIDGE_HALF_X: f32 = 0.62;
const BRIDGE_NEAR_CONNECT_Z: f32 = -0.55;
const BRIDGE_FAR_CONNECT_Z: f32 = -4.25;
const BRIDGE_SCAFFOLD_HALF_Z: f32 = 0.39;
const BRIDGE_TOP_Y: f32 = -0.09;

/// Far-island walkable deck geometry (matches `scene.rs` `FarIsland` cube minus foot margin).
const FAR_ISLAND_CENTER: [f32; 2] = [0.0, -5.2];
const FAR_ISLAND_ROT_Y: f32 = -0.22;
const FAR_ISLAND_HALF_X: f32 = 1.15;
const FAR_ISLAND_HALF_Z: f32 = 0.95;
const FAR_ISLAND_TOP_Y: f32 = -0.08;

/// Horizontal WASD key state routed into [`GardenLocomotionState::step`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GardenMoveKeys {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
}

/// Client-local first-person exploration state for the onboarding garden (s-1027).
#[derive(Clone, Debug)]
pub struct GardenLocomotionState {
    xz: [f32; 2],
    eye_y: f32,
    yaw: f32,
    pitch: f32,
    half_speed: bool,
    last_step_at: Option<Instant>,
}

impl Default for GardenLocomotionState {
    fn default() -> Self {
        Self::new()
    }
}

impl GardenLocomotionState {
    /// Create a fresh local exploration state standing at [`GARDEN_SPAWN_XZ`] on the near island.
    pub fn new() -> Self {
        Self {
            xz: GARDEN_SPAWN_XZ,
            eye_y: NEAR_ISLAND_TOP_Y + GARDEN_EYE_HEIGHT,
            yaw: GARDEN_SPAWN_YAW,
            pitch: GARDEN_SPAWN_PITCH,
            half_speed: false,
            last_step_at: None,
        }
    }

    /// Reset position, orientation, half-speed flag, and frame clock back to the near-island spawn.
    pub fn reset(&mut self) {
        self.xz = GARDEN_SPAWN_XZ;
        self.eye_y = NEAR_ISLAND_TOP_Y + GARDEN_EYE_HEIGHT;
        self.yaw = GARDEN_SPAWN_YAW;
        self.pitch = GARDEN_SPAWN_PITCH;
        self.half_speed = false;
        self.last_step_at = None;
    }

    /// Pause the per-frame step clock without losing the user's current position (e.g. Dash open).
    #[inline]
    pub fn pause_clock(&mut self) {
        self.last_step_at = None;
    }

    /// Toggle `Z` half-speed walking mode locally inside the garden and return the new state.
    #[inline]
    pub fn toggle_half_speed(&mut self) -> bool {
        self.half_speed = !self.half_speed;
        self.half_speed
    }

    /// True when garden-local `Z` half-speed walking is active.
    #[cfg(test)]
    #[inline]
    pub const fn half_speed(&self) -> bool {
        self.half_speed
    }

    /// Current client-local eye position `[x, y, z]` in garden coordinates.
    #[inline]
    pub const fn eye_position(&self) -> [f32; 3] {
        [self.xz[0], self.eye_y, self.xz[1]]
    }

    /// Current horizontal look yaw in radians.
    #[cfg(test)]
    #[inline]
    pub const fn yaw(&self) -> f32 {
        self.yaw
    }

    /// Current vertical look pitch in radians.
    #[cfg(test)]
    #[inline]
    pub const fn pitch(&self) -> f32 {
        self.pitch
    }

    /// Build the [`GardenCameraSpec::FirstPerson`] matching this locomotion state.
    #[inline]
    pub const fn camera_spec(&self) -> GardenCameraSpec {
        GardenCameraSpec::FirstPerson {
            eye: self.eye_position(),
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }

    /// Current first-person eye origin and normalized look direction in garden space (s-1034).
    ///
    /// Uses the exact same forward math as [`super::camera::garden_view_proj_for_camera`].
    #[inline]
    pub fn look_ray(&self) -> (Vec3, Vec3) {
        let origin = Vec3::from_array(self.eye_position());
        let dir = first_person_forward(self.yaw, self.pitch);
        (origin, dir)
    }

    /// Apply raw mouse look delta (`dx` right, `dy` down in pixels) using the shared-world
    /// Desktop look convention and pitch clamp. Non-finite inputs are ignored.
    pub fn apply_mouse_delta(&mut self, dx: f64, dy: f64, sensitivity: f32, pitch_limit: f32) {
        if !dx.is_finite()
            || !dy.is_finite()
            || !sensitivity.is_finite()
            || !pitch_limit.is_finite()
            || pitch_limit <= 0.0
        {
            return;
        }
        let next_yaw = self.yaw + (dx as f32) * sensitivity;
        let next_pitch = (self.pitch - (dy as f32) * sensitivity).clamp(-pitch_limit, pitch_limit);
        if next_yaw.is_finite() {
            self.yaw = next_yaw.rem_euclid(std::f32::consts::TAU);
        }
        if next_pitch.is_finite() {
            self.pitch = next_pitch;
        }
    }

    /// Advance local walking using monotonic wall clock time.
    ///
    /// Returns `true` when position or elevation changed.
    pub fn step(
        &mut self,
        now: Instant,
        keys: GardenMoveKeys,
        sprint: bool,
        visible_scaffolds: u8,
    ) -> bool {
        let dt = match self.last_step_at {
            Some(prev) => now
                .saturating_duration_since(prev)
                .as_secs_f32()
                .min(GARDEN_MAX_STEP_DT_SECS),
            None => 0.0,
        };
        self.last_step_at = Some(now);
        self.step_dt(dt, keys, sprint, visible_scaffolds)
    }

    /// Advance local walking by an explicit delta time in seconds.
    ///
    /// Returns `true` when position or elevation changed.
    pub fn step_dt(
        &mut self,
        dt_secs: f32,
        keys: GardenMoveKeys,
        sprint: bool,
        visible_scaffolds: u8,
    ) -> bool {
        let prev_xz = self.xz;
        let prev_y = self.eye_y;

        // If a bridge reset left the user off walkable ground (e.g. on the far island or a
        // vanished scaffold), return cleanly to the near-island spawn.
        if !is_walkable_in_garden(self.xz[0], self.xz[1], visible_scaffolds) {
            self.xz = GARDEN_SPAWN_XZ;
            self.eye_y =
                walkable_surface_y(self.xz[0], self.xz[1], visible_scaffolds) + GARDEN_EYE_HEIGHT;
            return self.xz != prev_xz || (self.eye_y - prev_y).abs() > 1e-6;
        }

        if dt_secs.is_finite() && dt_secs > 0.0 {
            let dt = dt_secs.min(GARDEN_MAX_STEP_DT_SECS);
            let fwd_x = self.yaw.sin();
            let fwd_z = -self.yaw.cos();
            let right_x = self.yaw.cos();
            let right_z = self.yaw.sin();

            let mut dir_x = 0.0_f32;
            let mut dir_z = 0.0_f32;
            if keys.forward {
                dir_x += fwd_x;
                dir_z += fwd_z;
            }
            if keys.back {
                dir_x -= fwd_x;
                dir_z -= fwd_z;
            }
            if keys.right {
                dir_x += right_x;
                dir_z += right_z;
            }
            if keys.left {
                dir_x -= right_x;
                dir_z -= right_z;
            }

            let len_sq = dir_x * dir_x + dir_z * dir_z;
            if len_sq > 1e-12 {
                let inv_len = len_sq.sqrt().recip();
                let mut speed = GARDEN_WALK_SPEED;
                if sprint {
                    speed *= GARDEN_SPRINT_MUL;
                }
                if self.half_speed {
                    speed *= GARDEN_HALF_SPEED_MUL;
                }
                let step = speed * dt;
                let cand_x = self.xz[0] + dir_x * inv_len * step;
                let cand_z = self.xz[1] + dir_z * inv_len * step;

                if is_walkable_in_garden(cand_x, cand_z, visible_scaffolds) {
                    self.xz = [cand_x, cand_z];
                } else if is_walkable_in_garden(cand_x, self.xz[1], visible_scaffolds) {
                    self.xz[0] = cand_x;
                } else if is_walkable_in_garden(self.xz[0], cand_z, visible_scaffolds) {
                    self.xz[1] = cand_z;
                }
            }
        }

        self.eye_y =
            walkable_surface_y(self.xz[0], self.xz[1], visible_scaffolds) + GARDEN_EYE_HEIGHT;
        self.xz != prev_xz || (self.eye_y - prev_y).abs() > 1e-6
    }
}

/// Return `true` iff `(x, z)` lies on walkable garden ground for `visible_scaffolds`.
///
/// Near island is always walkable; bridge corridor extends monotonically with `visible_scaffolds`;
/// far island becomes walkable only once all `BRIDGE_SCAFFOLD_COUNT` scaffolds are built.
pub fn is_walkable_in_garden(x: f32, z: f32, visible_scaffolds: u8) -> bool {
    if !x.is_finite() || !z.is_finite() {
        return false;
    }
    if point_in_rotated_rect(
        x,
        z,
        NEAR_ISLAND_CENTER,
        NEAR_ISLAND_ROT_Y,
        NEAR_ISLAND_HALF_X,
        NEAR_ISLAND_HALF_Z,
    ) {
        return true;
    }
    let scaffolds = visible_scaffolds.min(BRIDGE_SCAFFOLD_COUNT);
    if scaffolds > 0 && x.abs() <= BRIDGE_HALF_X {
        let min_z = if scaffolds >= BRIDGE_SCAFFOLD_COUNT {
            BRIDGE_FAR_CONNECT_Z
        } else {
            BRIDGE_SCAFFOLD_Z[usize::from(scaffolds - 1)] - BRIDGE_SCAFFOLD_HALF_Z
        };
        if z >= min_z && z <= BRIDGE_NEAR_CONNECT_Z {
            return true;
        }
    }
    scaffolds >= BRIDGE_SCAFFOLD_COUNT && is_on_far_island(x, z)
}

/// Smoothly compute the walkable ground surface elevation `y` for `(x, z)`.
fn walkable_surface_y(x: f32, z: f32, visible_scaffolds: u8) -> f32 {
    if visible_scaffolds >= BRIDGE_SCAFFOLD_COUNT
        && (z <= BRIDGE_FAR_CONNECT_Z || is_on_far_island(x, z))
    {
        return FAR_ISLAND_TOP_Y;
    }
    if visible_scaffolds == 0 || z >= BRIDGE_NEAR_CONNECT_Z || x.abs() > BRIDGE_HALF_X {
        return NEAR_ISLAND_TOP_Y;
    }
    // Smooth 35 cm ramp from near-island top (-0.26) onto bridge deck (-0.09).
    let ramp_end_z = BRIDGE_NEAR_CONNECT_Z - 0.35;
    if z > ramp_end_z {
        let t = ((BRIDGE_NEAR_CONNECT_Z - z) / 0.35).clamp(0.0, 1.0);
        return NEAR_ISLAND_TOP_Y + (BRIDGE_TOP_Y - NEAR_ISLAND_TOP_Y) * t;
    }
    BRIDGE_TOP_Y
}

#[inline]
fn is_on_far_island(x: f32, z: f32) -> bool {
    point_in_rotated_rect(
        x,
        z,
        FAR_ISLAND_CENTER,
        FAR_ISLAND_ROT_Y,
        FAR_ISLAND_HALF_X,
        FAR_ISLAND_HALF_Z,
    )
}

#[inline]
fn point_in_rotated_rect(
    x: f32,
    z: f32,
    center: [f32; 2],
    rot_y: f32,
    half_x: f32,
    half_z: f32,
) -> bool {
    let dx = x - center[0];
    let dz = z - center[1];
    // Inverse of `Quat::from_rotation_y(rot_y)` on XZ plane: rotate by `-rot_y`.
    let c = rot_y.cos();
    let s = rot_y.sin();
    let local_x = dx * c - dz * s;
    let local_z = dx * s + dz * c;
    local_x.abs() <= half_x && local_z.abs() <= half_z
}
