//! XR world Grab hold state, thumbstick manipulation, anchor projection, grip hysteresis,
//! and MoveIntent encoding (#560 / #562 / s-554).
//!
//! Guarantees: hysteresis grip transitions fail closed on non-finite input, GrabGate
//! suppresses false rising-edge grabs across UI/hotswitch edges, and ray anchors stay finite.
//! Non-guarantees: bimanual scale math (see [`super::bimanual`]) or OpenXR polling.

use alchemy_protocol::input_buttons;
use glam::{Mat4, Quat, Vec3};

use super::super::super::input::{pose_to_ray, Ray};
use super::super::super::loco::STICK_DEADZONE;
use super::super::laser::ray_to_world;
use super::super::{GRAB_PRESS_THRESHOLD, GRAB_RELEASE_THRESHOLD};
use crate::context_radial::HandSide;
use crate::scene::{EntityPose, MoveIntent};
use crate::world_hit::{BoxHit, MAX_HIT_DISTANCE};

/// Minimum clamp distance for laser-tip grab (meters) so objects never clip into the hand (#562).
pub(in crate::surface::xr::core) const MIN_GRAB_DISTANCE: f32 = 0.25;
/// `exp(1.2 * 1s) ≈ 3.32x` per second: smooth precision up close and fast pull from far away.
pub(in crate::surface::xr::core) const GRAB_STICK_DISTANCE_LOG_RATE: f32 = 1.2;
/// Yaw rotation speed (rad/sec) for XR thumbstick left/right while grabbing (#562).
pub(in crate::surface::xr::core) const GRAB_STICK_ROT_RAD_PER_SEC: f32 = 2.0;

/// Active XR world grab state: target entity, owning hand, laser distance, unscaled local anchor,
/// desired world rotation, and frozen world aim (s-554 / #562 / s-697).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldGrabState {
    pub entity_id: u32,
    pub hand: HandSide,
    pub distance: f32,
    /// Grab contact offset in the entity's unscaled local frame (multiplied by `pose.scale()`).
    pub local_anchor: Vec3,
    /// Desired world-space orientation updated by owning-hand stick X while grabbing (#562).
    pub world_rot: Quat,
    /// Last active world-space target aim; frozen while Context Radial is open so radial aiming
    /// never whips the held entity around.
    pub last_world_aim: Vec3,
    /// Entity display position at Grab begin (Scene Store release Commit baseline · #565).
    pub start_xyz: [f64; 3],
    /// World scale at Grab begin (Scale Commit baseline · s-697).
    pub start_scale: [f64; 3],
    /// Live uniform/axis scale while held (bimanual hand-distance · s-697).
    pub current_scale: [f32; 3],
    /// Hand-to-hand distance when bimanual Scale began; `None` when not scaling.
    pub bimanual_start_dist: Option<f32>,
    /// Scale snapshot at bimanual begin (ratio base · s-697).
    pub bimanual_base_scale: [f32; 3],
    /// Opposite grip latched onto the same entity (survives brief ray misses · s-697).
    pub bimanual_latched: bool,
}

pub(in crate::surface::xr::core) fn clamp_grab_distance(distance: f32) -> f32 {
    if distance.is_finite() {
        distance.clamp(MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE)
    } else {
        MIN_GRAB_DISTANCE
    }
}

/// Applies deadzone and rescales a 1D thumbstick axis into `[-1, 1]`.
pub(in crate::surface::xr::core) fn normalize_stick_axis(value: f32, deadzone: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let dz = deadzone.clamp(0.0, 0.99);
    let abs = value.abs();
    if abs <= dz {
        return 0.0;
    }
    value.signum() * ((abs - dz) / (1.0 - dz)).clamp(0.0, 1.0)
}

/// Adjusts held grab distance exponentially using stick Y (`< 0` pull closer, `> 0` push away; #562).
pub fn adjust_grab_distance_continuous(distance: f32, norm_stick_y: f32, dt: f32) -> f32 {
    let base = clamp_grab_distance(distance);
    if !norm_stick_y.is_finite() || !dt.is_finite() || dt <= 0.0 || norm_stick_y == 0.0 {
        return base;
    }
    let dt_clamped = dt.min(0.1);
    let factor = (norm_stick_y * GRAB_STICK_DISTANCE_LOG_RATE * dt_clamped).exp();
    clamp_grab_distance(base * factor)
}

/// Applies owning-hand thumbstick distance (Y) and yaw rotation (X) to an active grab (#562).
///
/// - Stick Y < 0 (pull toward user): bring object closer; Stick Y > 0 (push away): move farther.
/// - Stick X > 0 (right): rotate right (`+Y` yaw); Stick X < 0 (left): rotate left (`-Y` yaw).
pub(in crate::surface::xr::core) fn apply_stick_grab_manipulate(
    held: &mut HeldGrabState,
    stick: glam::Vec2,
    dt: f32,
) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    let dt_clamped = dt.min(0.1);
    let ny = normalize_stick_axis(stick.y, STICK_DEADZONE);
    if ny != 0.0 {
        held.distance = adjust_grab_distance_continuous(held.distance, ny, dt_clamped);
    }
    let nx = normalize_stick_axis(stick.x, STICK_DEADZONE);
    if nx != 0.0 {
        let delta = Quat::from_rotation_y(nx * GRAB_STICK_ROT_RAD_PER_SEC * dt_clamped);
        let next = (delta * held.world_rot).normalize();
        if next.is_finite() {
            held.world_rot = next;
        }
    }
}

/// Masks out the thumbstick of the hand currently holding a world grab so stick push/pull and
/// yaw rotation do not simultaneously drive player locomotion or comfort turn (#562).
pub(in crate::surface::xr::core) fn mask_locomotion_sticks(
    sticks: [glam::Vec2; 2],
    held_hand: Option<HandSide>,
    context_open: bool,
) -> [glam::Vec2; 2] {
    if context_open {
        return sticks;
    }
    let mut out = sticks;
    if let Some(hand) = held_hand {
        out[hand_index(hand)] = glam::Vec2::ZERO;
    }
    out
}

/// Builds [`HeldGrabState`] from a world-space ray hit and the Grab **move-target** pose.
///
/// `move_pose` must be the ObjectRoot / Phase1 owner display pose (not a drawn-descendant
/// hit pose). s-736 hit AABBs may use `view/render` while prediction attaches to ObjectRoot.
pub(in crate::surface::xr::core) fn build_held_grab_state(
    hit: BoxHit,
    hand: HandSide,
    world_ray: Ray,
    move_pose: Option<EntityPose>,
) -> HeldGrabState {
    let distance = clamp_grab_distance(hit.t);
    let hit_world = point_along_ray_clamped(world_ray, distance);
    let world_rot = move_pose
        .map(|pose| {
            let q = pose.rotation();
            if q.is_finite() && q.length_squared() > 1e-8 {
                q.normalize()
            } else {
                Quat::IDENTITY
            }
        })
        .unwrap_or(Quat::IDENTITY);
    let local_anchor = move_pose
        .map(|pose| {
            let center = Vec3::new(pose.x, pose.y, pose.z);
            let rotated = world_rot.inverse() * (hit_world - center);
            let scale = pose.scale();
            let unscaled = Vec3::new(
                if scale.x.abs() > 1e-6 {
                    rotated.x / scale.x
                } else {
                    0.0
                },
                if scale.y.abs() > 1e-6 {
                    rotated.y / scale.y
                } else {
                    0.0
                },
                if scale.z.abs() > 1e-6 {
                    rotated.z / scale.z
                } else {
                    0.0
                },
            );
            if unscaled.is_finite() {
                unscaled
            } else {
                Vec3::ZERO
            }
        })
        .unwrap_or(Vec3::ZERO);
    let start_xyz = move_pose
        .map(|pose| [pose.x as f64, pose.y as f64, pose.z as f64])
        .unwrap_or([hit_world.x as f64, hit_world.y as f64, hit_world.z as f64]);
    let scale_f32 = move_pose
        .map(|pose| {
            let s = pose.scale();
            [s.x, s.y, s.z]
        })
        .filter(|s| s.iter().all(|v| v.is_finite() && *v > 0.0))
        .unwrap_or([1.0, 1.0, 1.0]);
    let start_scale = [
        f64::from(scale_f32[0]),
        f64::from(scale_f32[1]),
        f64::from(scale_f32[2]),
    ];
    HeldGrabState {
        entity_id: hit.entity_id,
        hand,
        distance,
        local_anchor,
        world_rot,
        last_world_aim: hit_world,
        start_xyz,
        start_scale,
        current_scale: scale_f32,
        bimanual_start_dist: None,
        bimanual_base_scale: scale_f32,
        bimanual_latched: false,
    }
}

/// Evaluates `ray.origin + ray.dir * distance` with clamped distance and finite fallback (s-554).
///
/// Coordinate-space neutral: callers use it in world space for Grab aim and in stage space
/// for the held-anchor fallback ray.
pub(in crate::surface::xr::core) fn point_along_ray_clamped(ray: Ray, distance: f32) -> Vec3 {
    let dist = clamp_grab_distance(distance);
    let tip = ray.origin + ray.dir * dist;
    if tip.is_finite() {
        tip
    } else {
        ray.origin
    }
}

/// Resolves the stage-space locked laser tip on the held entity's **move-target** pose (s-554).
///
/// `move_pose` must be the ObjectRoot / Phase1 owner display (prediction-aware), not a
/// drawn-descendant hit pose from [`crate::scene::SharedState::grabbable_display_poses`].
pub(in crate::surface::xr::core) fn grab_anchor_stage_pos(
    held: HeldGrabState,
    move_pose: Option<EntityPose>,
    floor_model: Mat4,
    fallback_stage_ray: Ray,
) -> Vec3 {
    if let Some(pose) = move_pose {
        let center = Vec3::new(pose.x, pose.y, pose.z);
        let anchor_world = center + pose.rotation() * (held.local_anchor * pose.scale());
        let anchor_stage = floor_model.transform_point3(anchor_world);
        if anchor_stage.is_finite() {
            return anchor_stage;
        }
    }
    point_along_ray_clamped(fallback_stage_ray, held.distance)
}

/// Updates `held_grab` and computes the `(entity_id, world_aim, world_rot)` to emit in `InputEvent` (s-554 / #562).
///
/// - While `context_open` is true, `last_world_aim` and `world_rot` are frozen so radial selection
///   never swings the held entity or drops the hold during transient tracking glitches.
/// - Outside Context Radial, tracking loss on the owning hand clears `held_grab` immediately so
///   client and host stay in sync instead of sending `GRAB = 0` while retaining a stale local hold.
pub(in crate::surface::xr::core) fn resolve_held_grab_world_aim(
    held_grab: &mut Option<HeldGrabState>,
    context_open: bool,
    smooth_left: Option<(Vec3, Quat)>,
    smooth_right: Option<(Vec3, Quat)>,
    floor_model: Mat4,
) -> Option<(u32, Vec3, Quat)> {
    let mut held = (*held_grab)?;
    if context_open {
        return Some((held.entity_id, held.last_world_aim, held.world_rot));
    }
    let owning_pose = match held.hand {
        HandSide::Left => smooth_left,
        HandSide::Right => smooth_right,
    };
    let Some((aim_pos, aim_orient)) = owning_pose else {
        log::info!(
            "XR Grab hold release (owning hand {:?} tracking lost)",
            held.hand
        );
        *held_grab = None;
        return None;
    };
    let world_ray = ray_to_world(pose_to_ray(aim_pos, aim_orient), floor_model);
    let world_tip = point_along_ray_clamped(world_ray, held.distance);
    held.last_world_aim = world_tip;
    *held_grab = Some(held);
    Some((held.entity_id, world_tip, held.world_rot))
}

pub(in crate::surface::xr::core) fn hand_index(hand: HandSide) -> usize {
    match hand {
        HandSide::Left => 0,
        HandSide::Right => 1,
    }
}

/// Hysteresis update for a single hand's controller grip analog input (`input.grab[i]`).
/// Non-finite values fail closed (`false`).
pub fn update_grip_hysteresis(was_held: bool, analog: f32) -> bool {
    if !analog.is_finite() {
        return false;
    }
    if was_held {
        analog >= GRAB_RELEASE_THRESHOLD
    } else {
        analog >= GRAB_PRESS_THRESHOLD
    }
}

/// Gate controlling how `apply_grab_hold` interacts with `held_grab` while always
/// keeping per-hand `grip_held` synchronized with live controller input (#560).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrabGate {
    /// Normal world interaction: owning-hand release + rising-edge grab start.
    Active,
    /// Dash open / yield: release any held grab and disallow new grabs.
    Blocked,
    /// Context Radial open: keep existing `held_grab` frozen for Save, disallow new grabs.
    Frozen,
}

/// Selects the [`GrabGate`] for the current active frame.
///
/// On the first rendered frame after a hotswitch yield/resume (`resuming_from_yield`),
/// returns `Blocked` so `grip_held` synchronizes to the live controller state without
/// firing a false rising-edge grab if the user was already squeezing on resume (#560).
pub(in crate::surface::xr::core) fn select_grab_gate(
    dash_open: bool,
    context_open: bool,
    resuming_from_yield: bool,
) -> GrabGate {
    if dash_open || resuming_from_yield {
        GrabGate::Blocked
    } else if context_open {
        GrabGate::Frozen
    } else {
        GrabGate::Active
    }
}

/// Resolves the aim pose matching `laser_hand` (falling back to Right then Left) so
/// Dash laser rendering, UI hover, and UI click always agree on the active hand (#560).
pub(in crate::surface::xr::core) fn resolve_active_aim_pose(
    laser_hand: Option<HandSide>,
    smooth_left: Option<(Vec3, Quat)>,
    smooth_right: Option<(Vec3, Quat)>,
) -> Option<(Vec3, Quat)> {
    match laser_hand {
        Some(HandSide::Left) => smooth_left,
        Some(HandSide::Right) => smooth_right,
        None => smooth_right.or(smooth_left),
    }
}

/// Writes Grab hold state into `MoveIntent` (shared by `step` and regression tests).
pub(in crate::surface::xr::core) fn write_grab_intent(
    slot: &mut MoveIntent,
    held_intent: Option<(u32, Vec3, Quat)>,
) {
    if let Some((entity_id, world_tip, world_rot)) = held_intent {
        slot.buttons |= input_buttons::GRAB;
        slot.grab_entity_id = entity_id;
        slot.aim_x = world_tip.x;
        slot.aim_y = world_tip.y;
        slot.aim_z = world_tip.z;
        slot.grab_rot = world_rot.to_array();
    } else {
        slot.buttons &= !input_buttons::GRAB;
        slot.grab_entity_id = 0;
        slot.aim_x = 0.0;
        slot.aim_y = 0.0;
        slot.aim_z = 0.0;
        slot.grab_rot = [0.0; 4];
    }
}
