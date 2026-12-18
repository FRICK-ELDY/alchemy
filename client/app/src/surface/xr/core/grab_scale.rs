//! XR world Grab state, bimanual item/user scale math, stick grab manipulation, and
//! grip hysteresis helpers (#560 / s-697 / s-698).
//!
//! Guarantees: deterministic bimanual scale clamping, hysteresis grip transitions, and
//! fail-closed GrabGate selection.
//! Non-guarantees: OpenXR action polling or per-frame UI dispatch (see [`super::frame`]).

use alchemy_protocol::input_buttons;
use glam::{Mat4, Quat, Vec3};

use super::super::input::{pose_to_ray, Ray};
use super::super::loco::STICK_DEADZONE;
use crate::context_radial::HandSide;
use crate::scene::{EntityPose, MoveIntent};
use crate::spatial_lens::SpatialLensCommand;
use crate::world_hit::{BoxHit, MAX_HIT_DISTANCE};

use super::laser::ray_to_world;
use super::{GRAB_PRESS_THRESHOLD, GRAB_RELEASE_THRESHOLD};

/// Minimum clamp distance for laser-tip grab (meters) so objects never clip into the hand (#562).
pub(super) const MIN_GRAB_DISTANCE: f32 = 0.25;
/// `exp(1.2 * 1s) ≈ 3.32x` per second: smooth precision up close and fast pull from far away.
pub(super) const GRAB_STICK_DISTANCE_LOG_RATE: f32 = 1.2;
/// Yaw rotation speed (rad/sec) for XR thumbstick left/right while grabbing (#562).
pub(super) const GRAB_STICK_ROT_RAD_PER_SEC: f32 = 2.0;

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

/// Minimum hand separation to start XR world-grab bimanual Scale (same floor as Gizmo · s-697).
pub(super) const XR_BIMANUAL_MIN_HAND_DIST: f32 = 0.03;

pub(super) fn opposite_hand(hand: HandSide) -> HandSide {
    match hand {
        HandSide::Left => HandSide::Right,
        HandSide::Right => HandSide::Left,
    }
}

/// True when both grips are held and the opposite hand hits the same grabbable (s-697).
pub fn xr_bimanual_grab_scale_active(
    held_entity: u32,
    both_grips: bool,
    opposite_hit_entity: Option<u32>,
) -> bool {
    both_grips && opposite_hit_entity == Some(held_entity) && held_entity != 0
}

/// Update bimanual Scale latch: arm on same-entity opposite hit; hold while both grips
/// (tolerate brief ray misses); clear start distance when unlatched (s-697).
pub fn xr_bimanual_latch_update(
    latched: bool,
    both_grips: bool,
    held_entity: u32,
    opposite_hit: Option<u32>,
) -> (bool, bool) {
    let keep = both_grips && (latched || opposite_hit == Some(held_entity));
    if keep {
        let next = latched || opposite_hit == Some(held_entity);
        (next, false)
    } else {
        (false, true)
    }
}

/// Uniform Scale from hand-distance ratio while both hands grab the same entity (s-697).
///
/// `current_dist / start_dist` grows/shrinks `base_scale`, clamped to
/// [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]..[`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`] with shared mul
/// so axis ratios stay uniform.
pub fn xr_bimanual_uniform_scale_from_hand_dist(
    base_scale: [f32; 3],
    start_dist: f32,
    current_dist: f32,
) -> [f32; 3] {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !start_dist.is_finite()
        || !current_dist.is_finite()
        || start_dist < XR_BIMANUAL_MIN_HAND_DIST
        || current_dist <= 0.0
        || !base_scale.iter().all(|v| v.is_finite() && *v > 0.0)
    {
        return base_scale;
    }
    let mut mul = (current_dist / start_dist).clamp(0.05, 20.0);
    let max_mul = base_scale
        .iter()
        .map(|v| GIZMO_SCALE_MAX / v)
        .fold(f32::INFINITY, f32::min);
    let min_mul = base_scale
        .iter()
        .map(|v| GIZMO_SCALE_MIN / v)
        .fold(f32::NEG_INFINITY, f32::max);
    if min_mul > max_mul {
        return base_scale;
    }
    mul = mul.clamp(min_mul, max_mul);
    let out = [
        base_scale[0] * mul,
        base_scale[1] * mul,
        base_scale[2] * mul,
    ];
    if out.iter().all(|v| v.is_finite() && *v > 0.0) {
        out
    } else {
        base_scale
    }
}

/// True when Context Scale mode may drive empty-hand UserRoot self scale (s-698).
/// Object Grab (`held_grab`) wins: s-697 bimanual object Scale takes priority.
#[inline]
pub fn xr_user_scale_gate(scale_mode: bool, held_grab_active: bool, both_grips: bool) -> bool {
    scale_mode && !held_grab_active && both_grips
}

/// Client-local UserRoot uniform from hand-distance ratio (s-698 · Resonite-style).
///
/// Same distance floor / mul clamp family as [`xr_bimanual_uniform_scale_from_hand_dist`],
/// but a single scalar clamped to [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]..[`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`].
pub fn xr_user_scale_uniform_from_hand_dist(
    base_uniform: f32,
    start_dist: f32,
    current_dist: f32,
) -> f32 {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !base_uniform.is_finite()
        || base_uniform <= 0.0
        || !start_dist.is_finite()
        || !current_dist.is_finite()
        || start_dist < XR_BIMANUAL_MIN_HAND_DIST
        || current_dist <= 0.0
    {
        return base_uniform.clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX);
    }
    let mul = (current_dist / start_dist).clamp(0.05, 20.0);
    (base_uniform * mul).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX)
}

/// World→stage floor model with client-local user scale (s-698).
///
/// `user_scale > 1` (user larger) compresses world into stage so the environment
/// appears smaller; physical hand motion maps to larger world deltas via inverse.
pub fn xr_floor_model_from_user_root(user_root_xyz: Vec3, view_yaw: f32, user_scale: f32) -> Mat4 {
    let yaw_q = Quat::from_rotation_y(view_yaw);
    let s = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    };
    let inv_s = 1.0 / s;
    Mat4::from_scale_rotation_translation(
        Vec3::splat(inv_s),
        yaw_q,
        yaw_q * (-user_root_xyz) * inv_s,
    )
}

/// Build `SCALE_*` commit entries for XR Grab release (mirrors Desktop s-696).
pub(super) fn xr_grab_release_scale_commit_entries(
    start_scale: [f64; 3],
    current_scale: [f32; 3],
) -> Vec<(u32, f64, f64)> {
    use alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS;
    [
        alchemy_protocol::edit_field_id::SCALE_X,
        alchemy_protocol::edit_field_id::SCALE_Y,
        alchemy_protocol::edit_field_id::SCALE_Z,
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(axis, field_id)| {
        let before = start_scale[axis];
        let after = f64::from(current_scale[axis]);
        if !before.is_finite()
            || !after.is_finite()
            || before <= 0.0
            || after <= 0.0
            || (after - before).abs() <= f64::from(GIZMO_SCALE_COMMIT_EPS)
        {
            None
        } else {
            Some((field_id, before, after))
        }
    })
    .collect()
}

/// Scale-only [`SpatialLensCommand::CommitGizmoEntries`] for XR Grab release (s-697).
pub(super) fn xr_grab_release_scale_command(held: &HeldGrabState) -> Option<SpatialLensCommand> {
    let entries = xr_grab_release_scale_commit_entries(held.start_scale, held.current_scale);
    if entries.is_empty() {
        return None;
    }
    let before_scale = [
        held.start_scale[0] as f32,
        held.start_scale[1] as f32,
        held.start_scale[2] as f32,
    ];
    let rot = [
        held.world_rot.x,
        held.world_rot.y,
        held.world_rot.z,
        held.world_rot.w,
    ];
    let pos = [held.start_xyz[0], held.start_xyz[1], held.start_xyz[2]];
    Some(SpatialLensCommand::CommitGizmoEntries(vec![
        alchemy_client_core::gizmo::GizmoCommitEntry {
            entity_id: held.entity_id,
            before: alchemy_client_core::gizmo::GizmoTargetPose {
                entity_id: held.entity_id,
                pos,
                rot,
                scale: before_scale,
            },
            after: alchemy_client_core::gizmo::GizmoTargetPose {
                entity_id: held.entity_id,
                pos,
                rot,
                scale: held.current_scale,
            },
            pos_dirty: false,
            rot_dirty: false,
            scale_dirty: true,
        },
    ]))
}

pub(super) fn clamp_grab_distance(distance: f32) -> f32 {
    if distance.is_finite() {
        distance.clamp(MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE)
    } else {
        MIN_GRAB_DISTANCE
    }
}

/// Applies deadzone and rescales a 1D thumbstick axis into `[-1, 1]`.
pub(super) fn normalize_stick_axis(value: f32, deadzone: f32) -> f32 {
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
pub(super) fn apply_stick_grab_manipulate(held: &mut HeldGrabState, stick: glam::Vec2, dt: f32) {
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
pub(super) fn mask_locomotion_sticks(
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
pub(super) fn build_held_grab_state(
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
pub(super) fn point_along_ray_clamped(ray: Ray, distance: f32) -> Vec3 {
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
pub(super) fn grab_anchor_stage_pos(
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
pub(super) fn resolve_held_grab_world_aim(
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

pub(super) fn hand_index(hand: HandSide) -> usize {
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
pub(super) fn select_grab_gate(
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
pub(super) fn resolve_active_aim_pose(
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
pub(super) fn write_grab_intent(slot: &mut MoveIntent, held_intent: Option<(u32, Vec3, Quat)>) {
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
