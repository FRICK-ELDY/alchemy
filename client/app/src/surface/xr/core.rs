//! Backend-agnostic XR frame logic (x0120).
//!
//! Guarantees: one-frame Dash / Context / laser smooth / Grab / Intent / turn
//! from [`XrInputSample`]; OpenXR types never appear here; empty path matches
//! current session (`!vr_active` yield clears Intent; `!should_render` only
//! advances laser empty streak + dash push).
//! Non-guarantees: GPU draw; OpenXR session lifecycle; emulator I/O (→ x0121).

use std::time::{Duration, Instant};

use alchemy_protocol::{input_buttons, DEFAULT_MOVE_SPEED};
use glam::{Mat4, Quat, Vec3};

use super::input::{
    aim_orient_from_smoothed_dir, classify_context_board_ray, dash_hit_header,
    freeze_context_board, laser_length_context_board, laser_length_from_world_hit,
    pick_open_dash_ui_board, pose_to_ray, ray_hit_keyboard_board, ContextBoardRayHit, Ray,
    UiBoardHitKind, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH, QUAD_DISTANCE,
};
use super::loco::{combine_turn_axes, intent_from_sticks, stage_move_to_world, STICK_DEADZONE};
use super::sample::XrInputSample;
use super::wgpu_overlays::{LaserBeamDraw, LASER_BEAM_SLOTS};
use crate::context_radial::{self, ContextEvent, ContextItemId, ContextRadialState, HandSide};
use crate::scene::{EntityPose, MoveIntent, SharedState};
use crate::spatial_lens::{
    canvas_uv_to_world_pos, FrameViewPair, GpuPanelHeader, HandLaserState, InteractionLaserConfig,
    LaserCursorKind, QuadraticBezier3, SpatialLensCommand, SpatialLensController,
    SpatialLensPointerInput,
};
use crate::system_ui::dash_panel::{
    context_board_world_matrix, DashPanelPack, QUAD_HEIGHT, QUAD_WIDTH,
};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::{InventoryPeerRequest, SystemUi, UiAction, WidgetId, WorldsPeerRequest};
use crate::turn::{update_turn_yaw, TURN_DEADZONE};
use crate::virtual_keyboard::{
    apply_keyboard_hover_colors, build_keyboard_view, KeyboardEvent, PaintDirty, PressResult,
    VirtualKeyboardState,
};
use crate::world_hit::{ray_hit_grabbable_boxes_with_extents, BoxHit, MAX_HIT_DISTANCE};

pub const UI_CANVAS_W: u32 = 960;
pub const UI_CANVAS_H: u32 = 540;
/// Context Save peer wait: Desktop stalled / unresponsive → fail-closed (x00ce).
const CONTEXT_SAVE_TIMEOUT: Duration = Duration::from_secs(15);
/// Primary trigger click threshold (Dash / Context Radial UI click).
pub const PRIMARY_TRIGGER_THRESHOLD: f32 = 0.7;
/// Controller grip press threshold for world Grab rising edge (#560).
pub const GRAB_PRESS_THRESHOLD: f32 = 0.5;
/// Controller grip release threshold (hysteresis below `GRAB_PRESS_THRESHOLD`; #560).
pub const GRAB_RELEASE_THRESHOLD: f32 = 0.3;
/// Consecutive `!should_render` empties before clearing laser had-tracking (x00f5).
const LASER_EMPTY_SNAP_FRAMES: u32 = 3;
const CONTEXT_AIM_PENDING_FRAMES: u32 = 12;

/// Which UI board currently owns a hand's sticky target (#556).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum UiStickySurface {
    #[default]
    None,
    Dash,
    Context,
}

#[derive(Clone, Copy, Debug)]
struct UiStickyResult {
    visual_uv: [f32; 2],
    hit_uv: [f32; 2],
    binding: u32,
}

#[derive(Clone, Copy, Debug)]
enum DashClickTarget {
    Candidates(f32, f32),
    Keyboard(f32, f32),
    Dash(f32, f32),
}

/// Per-session XR laser smooth + UI stickiness state (both hands · x00f5 / #556).
#[derive(Default)]
pub struct XrLaserHands {
    left: HandLaserState,
    right: HandLaserState,
    had_left: bool,
    had_right: bool,
    sticky_surface: [UiStickySurface; 2],
    empty_streak: u32,
}

impl XrLaserHands {
    pub fn clear_had(&mut self) {
        self.had_left = false;
        self.had_right = false;
    }

    fn hand_state_mut(&mut self, hand: HandSide) -> &mut HandLaserState {
        match hand {
            HandSide::Left => &mut self.left,
            HandSide::Right => &mut self.right,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_ui_stickiness(
        &mut self,
        hand: HandSide,
        surface: UiStickySurface,
        raw_uv: [f32; 2],
        hovered_binding: u32,
        hovered_rect: [f32; 4],
        trigger_analog: f32,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> UiStickyResult {
        let idx = hand_index(hand);
        let switched = self.sticky_surface[idx] != surface;
        self.sticky_surface[idx] = surface;
        let state = self.hand_state_mut(hand);
        if switched {
            state.clear_stickiness();
        }
        let (visual_uv, binding) = state.apply_stickiness_and_press_lock(
            raw_uv,
            hovered_binding,
            hovered_rect,
            trigger_analog,
            cfg,
            dt,
        );
        let hit_uv = if binding != 0 {
            state.clamp_uv_to_sticky_rect(visual_uv)
        } else {
            visual_uv
        };
        UiStickyResult {
            visual_uv,
            hit_uv,
            binding,
        }
    }

    fn clear_ui_stickiness(&mut self, hand: HandSide) {
        let idx = hand_index(hand);
        self.sticky_surface[idx] = UiStickySurface::None;
        self.hand_state_mut(hand).clear_stickiness();
    }

    fn clear_other_hand_ui_stickiness(&mut self, active: HandSide) {
        let other = match active {
            HandSide::Left => HandSide::Right,
            HandSide::Right => HandSide::Left,
        };
        self.clear_ui_stickiness(other);
    }

    fn sync_ui_trigger(&mut self, hand: HandSide, trigger_analog: f32) {
        self.hand_state_mut(hand).sync_trigger(trigger_analog);
    }

    fn is_ui_press_locked(&self, hand: HandSide) -> bool {
        match hand {
            HandSide::Left => self.left.is_press_locked(),
            HandSide::Right => self.right.is_press_locked(),
        }
    }

    fn clear_all_ui_stickiness(&mut self) {
        self.clear_ui_stickiness(HandSide::Left);
        self.clear_ui_stickiness(HandSide::Right);
    }

    pub fn note_empty_frame(&mut self) {
        self.empty_streak = self.empty_streak.saturating_add(1);
        if self.empty_streak >= LASER_EMPTY_SNAP_FRAMES {
            self.clear_had();
        }
    }

    pub fn note_rendered_frame(&mut self) {
        self.empty_streak = 0;
    }

    #[cfg(test)]
    pub fn empty_streak(&self) -> u32 {
        self.empty_streak
    }

    fn snap_hand(&mut self, hand: HandSide, raw: (Vec3, Quat)) -> (Vec3, Quat) {
        match hand {
            HandSide::Left => {
                let s = snap_hand_aim(raw, &mut self.left);
                self.had_left = true;
                s
            }
            HandSide::Right => {
                let s = snap_hand_aim(raw, &mut self.right);
                self.had_right = true;
                s
            }
        }
    }

    fn smooth_hand(
        &mut self,
        hand: HandSide,
        pose: Option<(Vec3, Quat)>,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> Option<(Vec3, Quat)> {
        let (state, had) = match hand {
            HandSide::Left => (&mut self.left, &mut self.had_left),
            HandSide::Right => (&mut self.right, &mut self.had_right),
        };
        match pose {
            Some(raw) => {
                if !*had {
                    *had = true;
                    Some(snap_hand_aim(raw, state))
                } else {
                    let (pos, orient) = raw;
                    let dir = pose_to_ray(pos, orient).dir;
                    let smoothed = state.update_smoothed_direction([dir.x, dir.y, dir.z], cfg, dt);
                    let sm_orient = aim_orient_from_smoothed_dir(
                        orient,
                        Vec3::new(smoothed[0], smoothed[1], smoothed[2]),
                    );
                    Some((pos, sm_orient))
                }
            }
            None => {
                *had = false;
                None
            }
        }
    }
}

/// Instantly align smoothed aim with raw controller forward (Context open / reacquire).
fn snap_hand_aim(raw: (Vec3, Quat), state: &mut HandLaserState) -> (Vec3, Quat) {
    let (pos, orient) = raw;
    let dir = pose_to_ray(pos, orient).dir;
    state.snap_direction([dir.x, dir.y, dir.z]);
    let sm = Vec3::new(
        state.smoothed_dir[0],
        state.smoothed_dir[1],
        state.smoothed_dir[2],
    );
    (pos, aim_orient_from_smoothed_dir(orient, sm))
}

fn snap_and_freeze_context(
    laser: &mut XrLaserHands,
    hand: HandSide,
    raw: (Vec3, Quat),
    head_orient: Quat,
) -> ((Vec3, Quat), (Vec3, Quat)) {
    let snapped = laser.snap_hand(hand, raw);
    let (c, o) = freeze_context_board(snapped.0, snapped.1, head_orient);
    ((c, o), snapped)
}

fn ray_to_world(stage_ray: Ray, floor_model: Mat4) -> Ray {
    let inv = floor_model.inverse();
    let origin = inv.transform_point3(stage_ray.origin);
    let dir = inv.transform_vector3(stage_ray.dir).normalize_or_zero();
    Ray { origin, dir }
}

/// Minimum clamp distance for laser-tip grab (meters) so objects never clip into the hand (#562).
const MIN_GRAB_DISTANCE: f32 = 0.25;
/// Exponential distance rate (1/sec) for XR thumbstick push/pull while grabbing (#562).
/// `exp(1.2 * 1s) ≈ 3.32x` per second: smooth precision up close and fast pull from far away.
const GRAB_STICK_DISTANCE_LOG_RATE: f32 = 1.2;
/// Yaw rotation speed (rad/sec) for XR thumbstick left/right while grabbing (#562).
const GRAB_STICK_ROT_RAD_PER_SEC: f32 = 2.0;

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
const XR_BIMANUAL_MIN_HAND_DIST: f32 = 0.03;

fn opposite_hand(hand: HandSide) -> HandSide {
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
/// [`crate::gizmo::GIZMO_SCALE_MIN`]..[`crate::gizmo::GIZMO_SCALE_MAX`] with shared mul
/// so axis ratios stay uniform.
pub fn xr_bimanual_uniform_scale_from_hand_dist(
    base_scale: [f32; 3],
    start_dist: f32,
    current_dist: f32,
) -> [f32; 3] {
    use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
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
/// but a single scalar clamped to [`crate::gizmo::GIZMO_SCALE_MIN`]..[`GIZMO_SCALE_MAX`].
pub fn xr_user_scale_uniform_from_hand_dist(
    base_uniform: f32,
    start_dist: f32,
    current_dist: f32,
) -> f32 {
    use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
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
fn xr_grab_release_scale_commit_entries(
    start_scale: [f64; 3],
    current_scale: [f32; 3],
) -> Vec<(u32, f64, f64)> {
    use crate::gizmo::GIZMO_SCALE_COMMIT_EPS;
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
fn xr_grab_release_scale_command(held: &HeldGrabState) -> Option<SpatialLensCommand> {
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
        crate::gizmo::GizmoCommitEntry {
            entity_id: held.entity_id,
            before: crate::gizmo::GizmoTargetPose {
                entity_id: held.entity_id,
                pos,
                rot,
                scale: before_scale,
            },
            after: crate::gizmo::GizmoTargetPose {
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

fn clamp_grab_distance(distance: f32) -> f32 {
    if distance.is_finite() {
        distance.clamp(MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE)
    } else {
        MIN_GRAB_DISTANCE
    }
}

/// Applies deadzone and rescales a 1D thumbstick axis into `[-1, 1]`.
fn normalize_stick_axis(value: f32, deadzone: f32) -> f32 {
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
fn apply_stick_grab_manipulate(held: &mut HeldGrabState, stick: glam::Vec2, dt: f32) {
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
fn mask_locomotion_sticks(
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
fn build_held_grab_state(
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
fn point_along_ray_clamped(ray: Ray, distance: f32) -> Vec3 {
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
fn grab_anchor_stage_pos(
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
fn resolve_held_grab_world_aim(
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

fn hand_index(hand: HandSide) -> usize {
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
fn select_grab_gate(dash_open: bool, context_open: bool, resuming_from_yield: bool) -> GrabGate {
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
fn resolve_active_aim_pose(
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
fn write_grab_intent(slot: &mut MoveIntent, held_intent: Option<(u32, Vec3, Quat)>) {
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

/// Selects the **primary** interaction hand (Dash / Lens / hover / highlight).
///
/// Drawing can include a second hand via [`xr_laser_draw_hands`] when that hand's
/// Primary trigger meets `laser_show_primary_min` (right still wins for primary).
fn select_laser_hand(
    context_open: bool,
    context_owner: Option<HandSide>,
    held_hand: Option<HandSide>,
    smooth_left: Option<(Vec3, Quat)>,
    smooth_right: Option<(Vec3, Quat)>,
    trigger: [f32; 2],
    trigger_min: f32,
) -> Option<HandSide> {
    if context_open {
        match context_owner {
            Some(HandSide::Left) if smooth_left.is_some() => return Some(HandSide::Left),
            Some(HandSide::Right) if smooth_right.is_some() => return Some(HandSide::Right),
            Some(_) => return None,
            None => {}
        }
    } else if let Some(hand) = held_hand {
        return match hand {
            HandSide::Left if smooth_left.is_some() => Some(HandSide::Left),
            HandSide::Right if smooth_right.is_some() => Some(HandSide::Right),
            _ => None,
        };
    }
    let trig_thresh = if trigger_min.is_finite() {
        trigger_min.max(0.05)
    } else {
        0.05
    };
    let trig_r = trigger[1].is_finite() && trigger[1] >= trig_thresh;
    let trig_l = trigger[0].is_finite() && trigger[0] >= trig_thresh;
    if trig_r && smooth_right.is_some() {
        return Some(HandSide::Right);
    }
    if trig_l && smooth_left.is_some() {
        return Some(HandSide::Left);
    }
    if smooth_right.is_some() {
        Some(HandSide::Right)
    } else if smooth_left.is_some() {
        Some(HandSide::Left)
    } else {
        None
    }
}

/// Inputs for [`xr_laser_draw_hands`] (keeps the helper under clippy arity limits).
#[derive(Clone, Copy, Debug)]
pub struct XrLaserDrawHandsInput<'a> {
    pub context_open: bool,
    pub context_owner: Option<HandSide>,
    pub held_hand: Option<HandSide>,
    pub lens_active: bool,
    pub primary_hand: Option<HandSide>,
    pub smooth_left: bool,
    pub smooth_right: bool,
    pub trigger: [f32; 2],
    pub cfg: &'a InteractionLaserConfig,
}

/// Hands that should render an interaction laser this frame (`[left, right]` slots).
///
/// Dual beams are **Primary-trigger gated** ([`InteractionLaserConfig::beam_visible`]).
/// Grab hold / Lens / Context keep drawing the owning hand without requiring trigger.
pub fn xr_laser_draw_hands(input: XrLaserDrawHandsInput<'_>) -> [Option<HandSide>; 2] {
    let mut out = [None, None];
    let pose_ok = |hand: HandSide| match hand {
        HandSide::Left => input.smooth_left,
        HandSide::Right => input.smooth_right,
    };
    let mut push = |hand: HandSide| {
        if !pose_ok(hand) {
            return;
        }
        let idx = hand_index(hand);
        if out[idx].is_none() {
            out[idx] = Some(hand);
        }
    };
    if input.context_open {
        if let Some(owner) = input.context_owner {
            push(owner);
        }
        return out;
    }
    for hand in [HandSide::Left, HandSide::Right] {
        let analog = input.trigger[hand_index(hand)];
        if analog.is_finite() && input.cfg.beam_visible(analog) {
            push(hand);
        }
    }
    if let Some(hand) = input.held_hand {
        push(hand);
    }
    if input.lens_active {
        if let Some(hand) = input.primary_hand {
            push(hand);
        }
    }
    out
}

/// CPU-side draw instructions for the OpenXR / emu submit path.
#[derive(Clone, Debug)]
pub struct XrFrameDraw {
    pub floor_model: Mat4,
    pub highlight: Option<u32>,
    /// Densely packed stage-space lasers (not hand-indexed; ≤ [`LASER_BEAM_SLOTS`]).
    /// Primary trigger on each hand · Grab/Lens exceptions.
    pub laser_beams: [Option<LaserBeamDraw>; LASER_BEAM_SLOTS],
    /// Optional 3D Direct-Manipulation Gizmo mesh in world space (S14 · `Arc` zero-copy share).
    pub gizmo_mesh: Option<std::sync::Arc<crate::gizmo::GizmoMeshData>>,
    pub draw_ui_panels: bool,
    #[allow(dead_code)] // Reserved for post-present click timing experiments / emu HUD.
    pub head: (Vec3, Quat),
    #[allow(dead_code)]
    pub smooth_aim: Option<(Vec3, Quat)>,
}

/// One XR session's backend-agnostic frame logic.
pub struct XrFrameCore {
    pub ui: SystemUi,
    pub dash_pack: DashPanelPack,
    nameplate_cache: crate::nameplate::NameplateCache,
    pub ui_upload_headers: Vec<crate::spatial_lens::GpuPanelHeader>,
    pub ui_upload_prims: Vec<crate::spatial_lens::GpuUiPrim>,
    menu_was_down: bool,
    select_was_down: bool,
    context_was_down_l: bool,
    context_was_down_r: bool,
    context_radial: ContextRadialState,
    context_view: AdaptedLayout,
    context_board: Option<(Vec3, Quat)>,
    context_leave_miss: u32,
    context_pending_anchor: Option<(HandSide, u32)>,
    context_save_pending: bool,
    context_save_correlation: Option<u64>,
    context_save_corr_seq: u64,
    context_save_owner: Option<HandSide>,
    context_save_started_at: Option<Instant>,
    held_grab: Option<HeldGrabState>,
    /// Per-hand controller grip hysteresis state `[left, right]` (#560).
    grip_held: [bool; 2],
    view_yaw: f32,
    snap_armed: bool,
    was_vr_active: bool,
    laser: XrLaserHands,
    logged_box_count: Option<usize>,
    /// Hotswitch resume: snap laser on the next rendered frame (not empty).
    pending_resume_snap: bool,
    /// Device-agnostic Personal Spatial Lens controller (S10 · shared API with Desktop).
    pub lens: SpatialLensController,
    /// Head-locked Virtual Keyboard used while editing an entity Name in XR Spatial Lens (S10).
    lens_keyboard: VirtualKeyboardState,
    lens_keyboard_view: AdaptedLayout,
    lens_kb_primary_was_down: bool,
    /// True when the active hand ray hit the XR Lens Virtual Keyboard on the previous frame (blocks world Grab).
    lens_kb_hit_active: bool,
    /// Throttle XR world-grab bimanual Scale scrub puts (same floor as Gizmo · s-697).
    last_grab_scale_scrub: Option<Instant>,
    /// Empty-hand user scale: hand distance when gesture began (s-698).
    user_scale_start_dist: Option<f32>,
    /// UserRoot uniform at user-scale gesture begin (s-698).
    user_scale_base: f32,
    /// Set when Exit UiAction fires; outer session should request_exit.
    pub exit_requested: bool,
}

impl XrFrameCore {
    pub fn new(shared: &SharedState) -> Self {
        let mut ui = SystemUi::new();
        // false: Desktop authors session shell / Inventory Live peers (x007f / x0123).
        // Start/HostRescue still emit UiAction; this surface delegates via PresentationGate.
        ui.state.room.home_session_actions_enabled = false;
        ui.vr_keyboard_enabled = true;
        ui.state.room.home_room_id = shared.get_room_id().to_string();
        ui.state.hotswitch_available = false;
        ui.state.hotswitch_auto = shared
            .presentation
            .hotswitch_auto
            .load(std::sync::atomic::Ordering::SeqCst);
        ui.state.hotswitch_suppressed = shared
            .presentation
            .auto_suppressed
            .load(std::sync::atomic::Ordering::SeqCst);
        ui.state.refresh_hotswitch_label();
        {
            let prefs = crate::operator_prefs::load();
            ui.state.server_operator = prefs.server_operator;
            ui.state.show_desktop_hud_help = prefs.show_desktop_hud_help;
            ui.state.connection.connection_profiles = prefs.recent_profiles();
        }
        ui.state.laser = crate::laser_prefs::load();
        if shared.overlay_asset_home_status(&mut ui.state.connection.home_status) {
            ui.state.open = true;
            ui.state.tab = crate::system_ui::DashTab::Home;
            ui.mark_dash_logic_dirty();
        }
        ui.pull_dash_logic(shared);
        ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        ui.rebuild();

        let mut context_radial = ContextRadialState::default();
        context_radial.canvas_w = UI_CANVAS_W as f32;
        context_radial.canvas_h = UI_CANVAS_H as f32;

        Self {
            ui,
            dash_pack: DashPanelPack::default(),
            nameplate_cache: crate::nameplate::NameplateCache::default(),
            ui_upload_headers: Vec::new(),
            ui_upload_prims: Vec::new(),
            menu_was_down: false,
            select_was_down: false,
            context_was_down_l: false,
            context_was_down_r: false,
            context_radial,
            context_view: AdaptedLayout::default(),
            context_board: None,
            context_leave_miss: 0,
            context_pending_anchor: None,
            context_save_pending: false,
            context_save_correlation: None,
            context_save_corr_seq: 0,
            context_save_owner: None,
            context_save_started_at: None,
            held_grab: None,
            grip_held: [false; 2],
            view_yaw: 0.0,
            snap_armed: true,
            was_vr_active: true,
            laser: XrLaserHands::default(),
            logged_box_count: None,
            pending_resume_snap: false,
            lens: SpatialLensController::new(),
            lens_keyboard: VirtualKeyboardState::default(),
            lens_keyboard_view: AdaptedLayout::default(),
            lens_kb_primary_was_down: false,
            lens_kb_hit_active: false,
            last_grab_scale_scrub: None,
            user_scale_start_dist: None,
            user_scale_base: 1.0,
            exit_requested: false,
        }
    }

    /// Dash / IME / KeyStale / inventory / Context Save settle (runs even when session not focused).
    pub fn pre_frame(&mut self, shared: &SharedState) {
        self.ui.pull_dash_logic(shared);
        self.ui.flush_ime_injects_to_bridge(shared);
        let _ = self.ui.pull_ime_snapshot(shared);
        let _ = shared.poll_pending_room_aead_grace();
        let stale = shared.key_stale();
        if self.ui.state.room.worlds_key_stale != stale {
            self.ui.state.room.worlds_key_stale = stale;
            if stale {
                self.ui.state.room.worlds_status = "Room updated — reconnect required".into();
                self.ui.state.open = true;
                self.ui.state.tab = crate::system_ui::DashTab::Home;
                self.ui.state.connection.shell = crate::system_ui::OnboardingShell::Dash;
            }
            self.ui.mark_dash_chrome_dirty();
            self.ui.rebuild();
        }
        let voice = self.ui.pull_voice(shared);
        let (mirror_dirty, put_back) = self.ui.pull_inventory_mirror(shared);
        let worlds_mirror_dirty = self.ui.pull_worlds_mirror(shared);
        let mut inventory_ui_dirty = mirror_dirty || worlds_mirror_dirty || voice;
        if self.ui.state.tab == crate::system_ui::DashTab::Inventory {
            inventory_ui_dirty |= self.ui.sync_inventory_scene_meshes(shared);
        }
        if inventory_ui_dirty {
            self.ui.rebuild();
        }
        if self.context_save_pending {
            let mut settled = false;
            if let Some((ok, corr)) = put_back {
                if corr == self.context_save_correlation {
                    settled = true;
                    self.context_save_pending = false;
                    self.context_save_correlation = None;
                    self.context_save_started_at = None;
                    if ok {
                        self.held_grab = None;
                        self.last_grab_scale_scrub = None;
                        shared.clear_held_grab_prediction();
                        self.context_radial.close();
                        self.context_board = None;
                        self.context_leave_miss = 0;
                    } else {
                        if !self.context_radial.open {
                            let hand = self.context_save_owner.unwrap_or(HandSide::Right);
                            let _ = self.context_radial.toggle_or_reanchor(hand);
                            self.context_board = None;
                            self.context_leave_miss = 0;
                        }
                        let st = self.ui.state.inventory_status.clone();
                        self.context_radial.set_status(if st.is_empty() {
                            "put_back failed".into()
                        } else {
                            st
                        });
                    }
                    self.context_save_owner = None;
                }
            }
            if !settled
                && self
                    .context_save_started_at
                    .is_some_and(|t| t.elapsed() >= CONTEXT_SAVE_TIMEOUT)
            {
                self.context_save_pending = false;
                self.context_save_correlation = None;
                self.context_save_started_at = None;
                if !self.context_radial.open {
                    let hand = self.context_save_owner.unwrap_or(HandSide::Right);
                    let _ = self.context_radial.toggle_or_reanchor(hand);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                }
                self.context_radial
                    .set_status("Save timed out (Desktop busy?)");
                self.context_save_owner = None;
            }
        }
        sync_xr_hotswitch_ui(&mut self.ui, shared);
    }

    pub fn push_dash_logic(&mut self, shared: &SharedState) {
        self.ui.push_dash_logic(shared);
    }

    /// Hotswitch yield/resume edge. Call **before** `frame_wait.wait` (same as pre-x0120).
    pub fn apply_vr_active_edge(&mut self, shared: &SharedState, vr_active: bool) {
        let resuming_vr = !self.was_vr_active && vr_active;
        if self.was_vr_active && !vr_active {
            self.held_grab = None;
            self.grip_held = [false; 2];
            self.last_grab_scale_scrub = None;
            shared.clear_held_grab_prediction();
            shared.clear_move_intent();
            self.laser.clear_had();
            self.laser.empty_streak = 0;
            log::info!("hotswitch: XR cleared Intent / yielded to Desktop");
        }
        self.was_vr_active = vr_active;
        // Snap on the next rendered frame only (not empty compositor blanks).
        if resuming_vr {
            self.pending_resume_snap = true;
        }
    }

    /// Empty present path after wait/begin (`!vr_active || !should_render`).
    pub fn on_empty_compositor_frame(&mut self, shared: &SharedState, should_render: bool) {
        if !should_render {
            self.laser.note_empty_frame();
        }
        self.ui.push_dash_logic(shared);
    }

    /// Computes this frame's locomotion `MoveIntent` and advances `self.view_yaw`
    /// using the already-resolved `ui.state.open`, `held_grab`, and `context_radial.open`.
    fn compute_locomotion_intent(
        &mut self,
        input: &XrInputSample,
        dt: f32,
        user_scale: f32,
    ) -> MoveIntent {
        let left_ori = input.aim[0].map(|(_, o)| o).unwrap_or(Quat::IDENTITY);
        let right_ori = input.aim[1].map(|(_, o)| o).unwrap_or(Quat::IDENTITY);
        let dash_open = self.ui.state.open;
        let max_speed = self.ui.state.max_speed;
        let turn_settings = self.ui.state.turn;
        let mut intent = MoveIntent {
            suppress: dash_open,
            ..Default::default()
        };
        if !dash_open {
            let loco_sticks = mask_locomotion_sticks(
                input.stick,
                self.held_grab.map(|g| g.hand),
                self.context_radial.open,
            );
            let turn_axis = combine_turn_axes(loco_sticks[0].x, loco_sticks[1].x);
            self.view_yaw = update_turn_yaw(
                self.view_yaw,
                turn_axis,
                turn_settings,
                dt,
                &mut self.snap_armed,
                TURN_DEADZONE,
            );
            let stage_move = intent_from_sticks(
                left_ori,
                (loco_sticks[0].x, loco_sticks[0].y),
                right_ori,
                (loco_sticks[1].x, loco_sticks[1].y),
                max_speed,
                DEFAULT_MOVE_SPEED,
                STICK_DEADZONE,
            );
            let v = stage_move_to_world(stage_move, self.view_yaw, user_scale);
            intent.move_x = v.x;
            intent.move_y = v.y;
            intent.move_z = v.z;
        }
        intent
    }

    /// Writes `MoveIntent` from thumbsticks + aim pose (or suppresses when Dash is open).
    pub fn apply_locomotion(&mut self, input: &XrInputSample, dt: f32, shared: &SharedState) {
        let intent = self.compute_locomotion_intent(input, dt, shared.user_scale_uniform());
        if let Ok(mut slot) = shared.intent.lock() {
            *slot = intent;
        }
    }

    /// Menu rising edge → dash toggle (closes Context when opening).
    pub fn apply_menu_edge(&mut self, menu_down: bool) {
        if menu_down && !self.menu_was_down {
            self.ui.toggle();
            if self.ui.state.open {
                self.context_radial.close();
                self.context_board = None;
                self.context_leave_miss = 0;
                self.context_pending_anchor = None;
            }
            log::info!("XR menu → system_ui open={}", self.ui.state.open);
        }
        self.menu_was_down = menu_down;
    }

    /// Per-hand controller grip state machine for world Grab (#560).
    ///
    /// - World Grab is driven strictly by `input.grab` (controller grip), never by
    ///   Primary trigger or `select`.
    /// - Starting a grab requires a rising edge on that hand's grip while its ray
    ///   hits a grabbable box (holding grip across a box or across Dash/Context
    ///   transitions will not auto-grab).
    /// - Releasing the owning hand's grip immediately drops `held_grab` regardless
    ///   of the opposite hand's grip state.
    pub fn apply_grab_hold(
        &mut self,
        grip_analog: [f32; 2],
        world_hits: [Option<HeldGrabState>; 2],
        gate: GrabGate,
    ) -> Option<HeldGrabState> {
        let prev = self.grip_held;
        let next = [
            update_grip_hysteresis(prev[0], grip_analog[0]),
            update_grip_hysteresis(prev[1], grip_analog[1]),
        ];
        self.grip_held = next;

        match gate {
            GrabGate::Blocked => {
                if let Some(released) = self.held_grab.take() {
                    log::info!("XR Grab hold release (blocked)");
                    return Some(released);
                }
            }
            GrabGate::Frozen => {}
            GrabGate::Active => {
                if let Some(held) = self.held_grab {
                    if !next[hand_index(held.hand)] {
                        self.held_grab = None;
                        log::info!("XR Grab hold release hand={:?}", held.hand);
                        return Some(held);
                    }
                    return None;
                }
                for hand in [HandSide::Right, HandSide::Left] {
                    let idx = hand_index(hand);
                    if next[idx] && !prev[idx] {
                        if let Some(candidate) = world_hits[idx] {
                            self.held_grab = Some(candidate);
                            log::info!(
                                "XR Grab hold begin hand={:?} entity={} dist={:.2}",
                                hand,
                                candidate.entity_id,
                                candidate.distance
                            );
                            return None;
                        }
                    }
                }
            }
        }
        None
    }

    /// Applies world Grab state directly from an [`XrInputSample`], ensuring only
    /// `input.grab` drives Grab (never `input.trigger` or `input.select`) and honoring
    /// Dash / Context / hotswitch-resume gates (#560).
    /// Returns the released [`HeldGrabState`] when a hold ends (#565).
    fn apply_grab_from_sample(
        &mut self,
        input: &XrInputSample,
        world_hits: [Option<HeldGrabState>; 2],
        resuming_from_yield: bool,
    ) -> Option<HeldGrabState> {
        let gate = select_grab_gate(
            self.ui.state.open,
            self.context_radial.open,
            resuming_from_yield,
        );
        self.apply_grab_hold(input.grab, world_hits, gate)
    }

    #[cfg(test)]
    pub fn held_grab(&self) -> Option<u32> {
        self.held_grab.map(|g| g.entity_id)
    }

    #[cfg(test)]
    pub fn held_grab_hand(&self) -> Option<HandSide> {
        self.held_grab.map(|g| g.hand)
    }

    /// Full active-frame logic. Caller must only invoke this when
    /// `vr_active && should_render` after wait/begin, with a freshly filled `input`.
    ///
    /// `_targets` is reserved for x0121 GPU-in-core; P0 leaves GPU draw to the session.
    pub fn step(
        &mut self,
        input: &XrInputSample,
        dt: f32,
        shared: &SharedState,
        _targets: Option<super::backend::EyeTargets<'_>>,
    ) -> XrFrameDraw {
        debug_assert!(
            input.vr_active && input.should_render,
            "step requires active present; use on_empty_compositor_frame otherwise"
        );
        self.laser.note_rendered_frame();
        let resuming_from_yield = self.pending_resume_snap;
        if self.pending_resume_snap {
            self.laser.clear_had();
            self.pending_resume_snap = false;
        }

        let box_defs = shared.box_defs_snapshot();
        shared.begin_display_frame();
        let user_root = shared.user_root_pose();
        let user_root_xyz = Vec3::new(user_root.x, user_root.y, user_root.z);
        let make_floor_model = |view_yaw: f32| {
            xr_floor_model_from_user_root(user_root_xyz, view_yaw, shared.user_scale_uniform())
        };
        let pick_floor_model = make_floor_model(self.view_yaw);
        let (grabbable_boxes, _) = shared.grabbable_display_poses();
        let draw_box_count = shared
            .world
            .lock()
            .ok()
            .map(|w| {
                w.entities
                    .keys()
                    .filter(|id| box_defs.half_extents.contains_key(id))
                    .count()
            })
            .unwrap_or(0);
        if self.logged_box_count != Some(draw_box_count) {
            if draw_box_count == 0 {
                log::warn!("XR: no Manifest boxes in entity map yet (waiting for host frame)");
            } else if let Some((_, p0)) = grabbable_boxes.first() {
                log::info!(
                    "XR boxes ready: draw={} grab={} first=({:.2},{:.2},{:.2})",
                    draw_box_count,
                    grabbable_boxes.len(),
                    p0.x,
                    p0.y,
                    p0.z
                );
            } else {
                log::info!(
                    "XR boxes ready: draw={} grab=0 (non-grabbable cuboids only)",
                    draw_box_count
                );
            }
            self.logged_box_count = Some(draw_box_count);
        }

        let (head_pos, head_orient) = input.head;
        let aim_left_pose = input.aim[0];
        let aim_right_pose = input.aim[1];
        let laser_cfg = self.ui.state.laser;
        let mut smooth_left = self
            .laser
            .smooth_hand(HandSide::Left, aim_left_pose, &laser_cfg, dt);
        let mut smooth_right =
            self.laser
                .smooth_hand(HandSide::Right, aim_right_pose, &laser_cfg, dt);

        self.apply_menu_edge(input.menu);

        let ctx_l = input.context[0];
        let ctx_r = input.context[1];
        // Safe Mode panic chord (x0152 Phase 3): both context buttons while Dash is closed —
        // works without opening Dash. Edge on becoming both-held; skips radial open this frame.
        // Hold PTT is suppressed while the left button is held and on the chord frame. A brief
        // window remains if the right button is pressed first (PTT until left joins); exit/chord
        // still force mic OFF.
        let both_context = ctx_l && ctx_r;
        let was_both_context = self.context_was_down_l && self.context_was_down_r;
        let safe_mode_chord = !self.ui.state.open && both_context && !was_both_context;
        // Hold-to-talk on the right context button (x0152 Phase 2). When Hold is active the
        // right button is reserved for PTT and does not open the context radial. Edge-trigger
        // so switching into Hold while context is already down cannot start send without a
        // fresh press. Left held / panic chord suppress PTT (Safe Mode territory).
        let hold_talk = shared.voice.control.talk_mode() == crate::voice_control::TalkMode::Hold;
        if hold_talk {
            if ctx_l || safe_mode_chord {
                shared.voice.control.release_ptt();
            } else if ctx_r && !self.context_was_down_r {
                shared.voice.control.set_ptt_held(true);
            } else if !ctx_r {
                shared.voice.control.release_ptt();
            }
        }
        if safe_mode_chord {
            use crate::system_ui::voice_ui::{self, VoiceUiOp};
            voice_ui::apply_op(&shared.voice.control, VoiceUiOp::ToggleSafeMode, None);
        }
        if !self.ui.state.open && !safe_mode_chord {
            if ctx_l && !self.context_was_down_l {
                let same_hand_close =
                    self.context_radial.open && self.context_radial.owner == Some(HandSide::Left);
                if same_hand_close {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Left);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                } else if let Some(raw) = aim_left_pose {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Left);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut self.laser, HandSide::Left, raw, head_orient);
                    smooth_left = Some(snapped);
                    self.context_board = Some(board);
                    self.context_leave_miss = 0;
                } else {
                    self.context_pending_anchor =
                        Some((HandSide::Left, CONTEXT_AIM_PENDING_FRAMES));
                }
            }
            if ctx_r && !self.context_was_down_r && !hold_talk {
                let same_hand_close =
                    self.context_radial.open && self.context_radial.owner == Some(HandSide::Right);
                if same_hand_close {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Right);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                } else if let Some(raw) = aim_right_pose {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Right);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut self.laser, HandSide::Right, raw, head_orient);
                    smooth_right = Some(snapped);
                    self.context_board = Some(board);
                    self.context_leave_miss = 0;
                } else {
                    self.context_pending_anchor =
                        Some((HandSide::Right, CONTEXT_AIM_PENDING_FRAMES));
                }
            }

            if let Some((hand, frames_left)) = self.context_pending_anchor {
                let aim = match hand {
                    HandSide::Left => aim_left_pose,
                    HandSide::Right => aim_right_pose,
                };
                if let Some(raw) = aim {
                    let same_hand_close =
                        self.context_radial.open && self.context_radial.owner == Some(hand);
                    if !same_hand_close {
                        let _ = self.context_radial.toggle_or_reanchor(hand);
                        let (board, snapped) =
                            snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => smooth_left = Some(snapped),
                            HandSide::Right => smooth_right = Some(snapped),
                        }
                        self.context_board = Some(board);
                        self.context_leave_miss = 0;
                    }
                    self.context_pending_anchor = None;
                } else if frames_left == 0 {
                    self.context_pending_anchor = None;
                } else {
                    self.context_pending_anchor = Some((hand, frames_left - 1));
                }
            }
        } else {
            self.context_pending_anchor = None;
        }
        self.context_was_down_l = ctx_l;
        self.context_was_down_r = ctx_r;

        let mut smooth_aim_pose = smooth_right.or(smooth_left);
        let mut smooth_owner_aim = match self.context_radial.owner {
            Some(HandSide::Left) => smooth_left,
            Some(HandSide::Right) => smooth_right,
            None => smooth_aim_pose,
        };
        let pick_hand_world_hit = |hand: HandSide, pose: Option<(Vec3, Quat)>, fm: Mat4| {
            let (aim_pos, aim_orient) = pose?;
            let stage_ray = pose_to_ray(aim_pos, aim_orient);
            let world_ray = ray_to_world(stage_ray, fm);
            ray_hit_grabbable_boxes_with_extents(world_ray, &grabbable_boxes, |id| {
                box_defs.grab_half_extent(id)
            })
            .and_then(|hit| {
                // Hit AABB may use a drawn descendant pose; attach uses ObjectRoot pose (s-736).
                // Do not fall back to hit_pose — that would re-init prediction on the draw node.
                let move_pose = shared.grab_move_display_pose(hit.entity_id)?;
                Some((
                    hit,
                    build_held_grab_state(hit, hand, world_ray, Some(move_pose)),
                ))
            })
        };
        let lens_blocks_world =
            self.lens.is_visible() && (self.lens.hit_t().is_some() || self.lens_kb_hit_active);
        let mut world_hit_pairs: [Option<(BoxHit, HeldGrabState)>; 2] = if !self.ui.state.open
            && !self.context_radial.open
            && !lens_blocks_world
            && self.held_grab.is_none()
            && !resuming_from_yield
        {
            [
                pick_hand_world_hit(HandSide::Left, smooth_left, pick_floor_model),
                pick_hand_world_hit(HandSide::Right, smooth_right, pick_floor_model),
            ]
        } else {
            [None, None]
        };

        let select_bool = input.select;
        let trigger_l = input.trigger[0];
        let trigger_r = input.trigger[1];
        let trigger_down =
            trigger_l >= PRIMARY_TRIGGER_THRESHOLD || trigger_r >= PRIMARY_TRIGGER_THRESHOLD;
        let select_down_for_ui = select_bool || trigger_down;
        if shared.overlay_asset_home_status(&mut self.ui.state.connection.home_status) {
            self.ui.state.open = true;
            self.ui.state.tab = crate::system_ui::DashTab::Home;
            self.ui.mark_dash_logic_dirty();
            self.ui.rebuild();
        }
        if self.ui.state.open {
            self.context_radial.close();
            self.context_board = None;
            self.context_leave_miss = 0;
            self.context_pending_anchor = None;
        }
        // S14: when Spatial Lens has a selection and both grips are held (using the same
        // hysteresis state machine as world Grab) or a 3D Gizmo drag/hover owns the pointer,
        // defer world physical Grab so two-hand scale/rotate & Gizmo never conflict.
        let next_grip_left = update_grip_hysteresis(self.grip_held[0], input.grab[0]);
        let next_grip_right = update_grip_hysteresis(self.grip_held[1], input.grab[1]);
        let both_grips_for_manip = self.lens.is_visible()
            && self.lens.state.selected_entity_id.is_some()
            && next_grip_left
            && next_grip_right;
        let suppress_world_grab = self.lens.is_visible()
            && (self.lens.gizmo.captures_pointer()
                || both_grips_for_manip
                || self.lens.state.is_ref_bind_pending());
        let grab_candidates = if suppress_world_grab {
            [None, None]
        } else {
            [
                world_hit_pairs[0].map(|(_, state)| state),
                world_hit_pairs[1].map(|(_, state)| state),
            ]
        };
        let prev_held_id = self.held_grab.map(|h| h.entity_id);
        let grab_release = if both_grips_for_manip && self.held_grab.is_some() {
            // Cleanly release a 1-frame-early single-hand Grab through the normal commit/Undo path
            // before starting two-hand manipulation on the next frame.
            self.apply_grab_hold(input.grab, [None, None], GrabGate::Blocked)
        } else {
            self.apply_grab_from_sample(input, grab_candidates, resuming_from_yield)
        };
        let grab_released_this_frame = grab_release.is_some();
        let mut grab_scale_cmds: Vec<SpatialLensCommand> = Vec::new();
        if let Some(released) = grab_release {
            self.last_grab_scale_scrub = None;
            if !resuming_from_yield {
                let scale_cmd = xr_grab_release_scale_command(&released);
                let host_confirmed = shared.take_held_grab_host_confirmed(released.entity_id);
                if host_confirmed {
                    if scale_cmd.is_some() {
                        if let Ok(mut owned) = shared.owned_prediction.lock() {
                            owned.stash_released_scale(released.entity_id, released.current_scale);
                        }
                    }
                    if let Some(end_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                        &shared.epoch,
                        released.entity_id,
                    ) {
                        shared.queue_grab_release_commit(
                            released.entity_id,
                            released.start_xyz,
                            end_xyz,
                        );
                    }
                    if let Some(cmd) = scale_cmd {
                        grab_scale_cmds.push(cmd);
                    }
                }
            } else {
                shared.clear_held_grab_prediction();
            }
        } else if prev_held_id.is_none() {
            if let Some(started) = self.held_grab.as_mut() {
                if let Some(epoch_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                    &shared.epoch,
                    started.entity_id,
                ) {
                    started.start_xyz = epoch_xyz;
                }
                if let Some(trs) = crate::spatial_lens::extract::world_trs_for_entities(
                    &shared.epoch,
                    &[started.entity_id],
                )
                .into_iter()
                .next()
                {
                    if trs.scale.iter().all(|v| v.is_finite() && *v > 0.0) {
                        started.start_scale = [
                            f64::from(trs.scale[0]),
                            f64::from(trs.scale[1]),
                            f64::from(trs.scale[2]),
                        ];
                        started.current_scale = trs.scale;
                        started.bimanual_base_scale = trs.scale;
                    }
                }
                let aim = started.last_world_aim;
                let rot = started.world_rot;
                let pred = crate::owned_prediction::PredictionPose::xyz_quat(
                    aim.x, aim.y, aim.z, rot.x, rot.y, rot.z, rot.w,
                );
                let entity_id = started.entity_id;
                if !shared.begin_held_grab(entity_id, pred) {
                    // Keep physical grip_held: no rising edge until the user releases.
                    // Swallow reject latch so Intent does not resurrect GRAB.
                    let _ = shared
                        .owned_prediction
                        .lock()
                        .ok()
                        .map(|mut o| o.take_grab_rejected());
                    self.held_grab = None;
                }
                self.last_grab_scale_scrub = None;
            }
        }
        if !self.ui.state.open && !self.context_radial.open && !resuming_from_yield {
            if let Some(held) = self.held_grab.as_mut() {
                apply_stick_grab_manipulate(held, input.stick[hand_index(held.hand)], dt);
            }
        }
        // Run locomotion after this frame's Dash / Context / Grab state is resolved so stick
        // masking matches the current frame with zero 1-frame lag or dual-action conflict (#562).
        let pre_loco_yaw = self.view_yaw;
        self.apply_locomotion(input, dt, shared);
        let mut floor_model = make_floor_model(self.view_yaw);
        if self.view_yaw.to_bits() != pre_loco_yaw.to_bits()
            && !self.ui.state.open
            && !self.context_radial.open
            && !lens_blocks_world
            && self.held_grab.is_none()
            && !resuming_from_yield
        {
            // Refresh open-air laser hit against the post-turn floor_model so rendered world,
            // highlight, and laser tip stay aligned on turn frames with zero 1-frame lag.
            world_hit_pairs = [
                pick_hand_world_hit(HandSide::Left, smooth_left, floor_model),
                pick_hand_world_hit(HandSide::Right, smooth_right, floor_model),
            ];
        }
        let held_before_aim = self.held_grab.map(|h| h.entity_id);
        let held_intent = resolve_held_grab_world_aim(
            &mut self.held_grab,
            self.context_radial.open,
            smooth_left,
            smooth_right,
            floor_model,
        );
        // Tracking loss clears `held_grab` inside resolve without the grip-release path.
        if held_before_aim.is_some() && self.held_grab.is_none() && grab_release.is_none() {
            shared.clear_held_grab_prediction();
        }
        // s-697: world Grab bimanual Scale (same entity + both grips → hand-distance ratio).
        // Independent of Lens Gizmo `tick_two_hand` (blocked while `held_grab` is Some).
        if !self.ui.state.open
            && !self.context_radial.open
            && !resuming_from_yield
            && !suppress_world_grab
            && !lens_blocks_world
        {
            if let Some(held) = self.held_grab.as_mut() {
                let both = self.grip_held[0] && self.grip_held[1];
                let opp = opposite_hand(held.hand);
                let opp_smooth = match opp {
                    HandSide::Left => smooth_left,
                    HandSide::Right => smooth_right,
                };
                let opp_hit = if both {
                    pick_hand_world_hit(opp, opp_smooth, floor_model).map(|(hit, _)| hit.entity_id)
                } else {
                    None
                };
                // Latch on rising same-entity hit; keep while both grips held (tolerate brief ray misses).
                let (next_latched, clear_start) =
                    xr_bimanual_latch_update(held.bimanual_latched, both, held.entity_id, opp_hit);
                held.bimanual_latched = next_latched;
                if clear_start {
                    held.bimanual_start_dist = None;
                }
                let active = xr_bimanual_grab_scale_active(
                    held.entity_id,
                    both,
                    if held.bimanual_latched {
                        Some(held.entity_id)
                    } else {
                        opp_hit
                    },
                );
                if active {
                    let inv_floor = floor_model.inverse();
                    // Smoothed aim origins: same space as opposite-hand hit gate.
                    let left_w = smooth_left.map(|(p, _)| inv_floor.transform_point3(p));
                    let right_w = smooth_right.map(|(p, _)| inv_floor.transform_point3(p));
                    if let (Some(lp), Some(rp)) = (left_w, right_w) {
                        let dist = (lp - rp).length();
                        if held.bimanual_start_dist.is_none()
                            && dist.is_finite()
                            && dist >= XR_BIMANUAL_MIN_HAND_DIST
                        {
                            held.bimanual_start_dist = Some(dist);
                            held.bimanual_base_scale = held.current_scale;
                        }
                        if let Some(start_dist) = held.bimanual_start_dist {
                            let next = xr_bimanual_uniform_scale_from_hand_dist(
                                held.bimanual_base_scale,
                                start_dist,
                                dist,
                            );
                            if next != held.current_scale {
                                let preview_ok =
                                    shared
                                        .owned_prediction
                                        .lock()
                                        .ok()
                                        .is_some_and(|mut owned| {
                                            owned.set_held_scale(held.entity_id, next)
                                        });
                                if preview_ok {
                                    held.current_scale = next;
                                    let min =
                                        Duration::from_millis(crate::gizmo::GIZMO_SCRUB_PUT_MIN_MS);
                                    let due = self
                                        .last_grab_scale_scrub
                                        .is_none_or(|t| t.elapsed() >= min);
                                    if due {
                                        let aim = held.last_world_aim;
                                        let rot = held.world_rot;
                                        grab_scale_cmds.push(
                                            SpatialLensCommand::VolatileTransformScrub {
                                                entity_id: held.entity_id,
                                                pos: [
                                                    f64::from(aim.x),
                                                    f64::from(aim.y),
                                                    f64::from(aim.z),
                                                ],
                                                rot: [
                                                    f64::from(rot.x),
                                                    f64::from(rot.y),
                                                    f64::from(rot.z),
                                                    f64::from(rot.w),
                                                ],
                                                scale: [
                                                    f64::from(next[0]),
                                                    f64::from(next[1]),
                                                    f64::from(next[2]),
                                                ],
                                                dirty_mask: alchemy_protocol::scrub_dirty::SCALE_X
                                                    | alchemy_protocol::scrub_dirty::SCALE_Y
                                                    | alchemy_protocol::scrub_dirty::SCALE_Z,
                                            },
                                        );
                                        self.last_grab_scale_scrub = Some(Instant::now());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // s-698: Context Scale ON + empty hands + both grips → UserRoot self scale.
        // Yields to s-697 whenever `held_grab` is active (object bimanual wins).
        // Hand distance is measured in stage space so the ratio is independent of floor scale.
        let both_grips = self.grip_held[0] && self.grip_held[1];
        let user_scale_ok =
            xr_user_scale_gate(shared.scale_mode(), self.held_grab.is_some(), both_grips);
        if user_scale_ok
            && !self.ui.state.open
            && !self.context_radial.open
            && !resuming_from_yield
            && !suppress_world_grab
            && !lens_blocks_world
        {
            if let (Some((lp, _)), Some((rp, _))) = (smooth_left, smooth_right) {
                let dist = (lp - rp).length();
                if self.user_scale_start_dist.is_none()
                    && dist.is_finite()
                    && dist >= XR_BIMANUAL_MIN_HAND_DIST
                {
                    self.user_scale_start_dist = Some(dist);
                    self.user_scale_base = shared.user_scale_uniform();
                }
                if let Some(start_dist) = self.user_scale_start_dist {
                    let next = xr_user_scale_uniform_from_hand_dist(
                        self.user_scale_base,
                        start_dist,
                        dist,
                    );
                    if (next - shared.user_scale_uniform()).abs() > f32::EPSILON {
                        shared.set_user_scale_uniform(next);
                        // Same-frame draw uses refreshed floor; early-frame pick converges next tick.
                        floor_model = make_floor_model(self.view_yaw);
                    }
                }
            }
        } else {
            self.user_scale_start_dist = None;
        }
        if let Some((entity_id, tip, rot)) = held_intent {
            let pred = crate::owned_prediction::PredictionPose::xyz_quat(
                tip.x, tip.y, tip.z, rot.x, rot.y, rot.z, rot.w,
            );
            shared.predict_held_grab(Some(entity_id), Some(pred));
        }
        if let Ok(mut slot) = shared.intent.lock() {
            write_grab_intent(&mut slot, held_intent);
        }
        if !grab_scale_cmds.is_empty() {
            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                q.extend(grab_scale_cmds);
            }
        }

        let spatial_laser_cfg = self.ui.state.laser;
        let mut context_save_eid: Option<u32> = None;
        let mut context_closed_this_frame = false;
        let mut context_sticky_tip: Option<([f32; 2], bool)> = None;
        if self.context_radial.open && !self.ui.state.open {
            if self.context_board.is_none() {
                let late_hand = match self.context_radial.owner {
                    Some(h) => Some(h),
                    None if aim_right_pose.is_some() => Some(HandSide::Right),
                    None if aim_left_pose.is_some() => Some(HandSide::Left),
                    None => None,
                };
                if let Some(hand) = late_hand {
                    let raw = match hand {
                        HandSide::Left => aim_left_pose,
                        HandSide::Right => aim_right_pose,
                    };
                    if let Some(raw) = raw {
                        let (board, snapped) =
                            snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => smooth_left = Some(snapped),
                            HandSide::Right => smooth_right = Some(snapped),
                        }
                        self.context_board = Some(board);
                        self.context_leave_miss = 0;
                        smooth_aim_pose = smooth_right.or(smooth_left);
                        smooth_owner_aim = match self.context_radial.owner {
                            Some(HandSide::Left) => smooth_left,
                            Some(HandSide::Right) => smooth_right,
                            None => smooth_aim_pose,
                        };
                    }
                }
            }
            // `None` = not grabbing (Save / Duplicate hidden, #408 / S11);
            // `Some(ok)` = grabbing, `ok` = item enabled.
            let grab_save = self.held_grab.map(|held| {
                !self.ui.state.inventory_blocked()
                    && shared
                        .scene_meshes()
                        .iter()
                        .any(|(id, b)| *id == held.entity_id && b.len() == 64)
            });
            let grab_duplicate = self.held_grab.map(|_| self.ui.state.room_save_live());
            let (can_undo, can_redo) = shared
                .undo_stack
                .lock()
                .map(|s| (s.can_undo(), s.can_redo()))
                .unwrap_or((false, false));
            let scale_mode = shared.scale_mode.load(std::sync::atomic::Ordering::Relaxed);
            let create_entity_enabled = self.ui.state.room_save_live();
            self.context_radial
                .set_items(context_radial::build_items_with_history(
                    grab_save,
                    grab_duplicate,
                    can_undo,
                    can_redo,
                    scale_mode,
                    create_entity_enabled,
                ));
            if let Ok(mut st) = shared.undo_status.lock() {
                if let Some(msg) = st.take() {
                    self.context_radial.set_status(msg);
                }
            }
            // Save is no longer disabled-while-grabbing: drop a stale "Save needs ..." hint (#408).
            if grab_save != Some(false) && self.context_radial.status.starts_with("Save needs") {
                self.context_radial.set_status("");
            }
            self.context_radial.primary_down = match self.context_radial.owner {
                Some(HandSide::Left) => trigger_l >= PRIMARY_TRIGGER_THRESHOLD,
                Some(HandSide::Right) => trigger_r >= PRIMARY_TRIGGER_THRESHOLD,
                None => select_down_for_ui,
            };
            let ctx_hand = select_laser_hand(
                true,
                self.context_radial.owner,
                None,
                smooth_left,
                smooth_right,
                input.trigger,
                spatial_laser_cfg.laser_show_primary_min,
            );
            let ctx_trigger = match ctx_hand {
                Some(HandSide::Left) => trigger_l.max(if select_bool { 1.0 } else { 0.0 }),
                Some(HandSide::Right) => trigger_r.max(if select_bool { 1.0 } else { 0.0 }),
                None => {
                    if select_down_for_ui {
                        1.0
                    } else {
                        0.0
                    }
                }
            };
            let mut leave_close = false;
            if let (Some((board_center, board_orient)), Some((aim_pos, aim_orient))) =
                (self.context_board, smooth_owner_aim)
            {
                let (sticky_tip, should_leave) = self.resolve_context_pointer_step(
                    board_center,
                    board_orient,
                    aim_pos,
                    aim_orient,
                    ctx_hand,
                    ctx_trigger,
                    &spatial_laser_cfg,
                    dt,
                );
                context_sticky_tip = sticky_tip;
                leave_close = should_leave;
            }
            if leave_close {
                context_closed_this_frame = true;
                self.context_radial.close();
                self.context_board = None;
                self.context_leave_miss = 0;
                self.context_pending_anchor = None;
                context_sticky_tip = None;
                self.laser.clear_all_ui_stickiness();
            } else {
                match self.context_radial.tick_interaction() {
                    ContextEvent::Fired(ContextItemId::Save) => {
                        context_save_eid = self.held_grab.map(|g| g.entity_id);
                    }
                    ContextEvent::Fired(ContextItemId::Duplicate) => {
                        if let Some(held) = self.held_grab {
                            if let Ok(mut q) = shared.duplicate_requests.lock() {
                                q.push(held.entity_id);
                            }
                            self.context_radial.set_status("Duplicate queued");
                        }
                    }
                    ContextEvent::Fired(ContextItemId::CreateEntity) => {
                        // Live + Zenoh drain on Desktop; queue only when Live (parity with Desktop gate).
                        if self.ui.state.room_save_live() {
                            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                q.push(crate::spatial_lens::SpatialLensCommand::Action(
                                    crate::spatial_lens::InspectorAction::CreateNode {
                                        parent_entity_id: 0,
                                        name: "Empty".to_string(),
                                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                                        attach_light: false,
                                        attach_procedural_box: false,
                                        reparent_child_after_create: None,
                                    },
                                ));
                            }
                            self.context_radial.set_status("New Entity queued");
                        } else {
                            self.context_radial
                                .set_status("New Entity needs Live session");
                        }
                    }
                    ContextEvent::Fired(ContextItemId::Undo) => {
                        if let Ok(mut q) = shared.undo_requests.lock() {
                            q.push(crate::spatial_lens::undo_stack::UndoFlightKind::Undo);
                        }
                        self.context_radial.set_status("Undo queued");
                    }
                    ContextEvent::Fired(ContextItemId::Redo) => {
                        if let Ok(mut q) = shared.undo_requests.lock() {
                            q.push(crate::spatial_lens::undo_stack::UndoFlightKind::Redo);
                        }
                        self.context_radial.set_status("Redo queued");
                    }
                    ContextEvent::Fired(ContextItemId::Scale) => {
                        let next = shared.toggle_scale_mode();
                        self.context_radial.set_status(if next {
                            "Scale mode ON (self)"
                        } else {
                            "Scale mode OFF"
                        });
                        // Same-frame ON/OFF label (set_items ran before tick_interaction).
                        self.context_radial
                            .set_items(context_radial::build_items_with_history(
                                grab_save,
                                grab_duplicate,
                                can_undo,
                                can_redo,
                                next,
                                self.ui.state.room_save_live(),
                            ));
                    }
                    ContextEvent::Fired(ContextItemId::Inspector) => {
                        let frame = FrameViewPair::new(
                            shared.epoch.display_frame_snapshot(),
                            shared.scene_store.load(),
                        );
                        let head_forward = head_orient * Vec3::NEG_Z;
                        let pick_ray = smooth_owner_aim.map(|(p, o)| pose_to_ray(p, o));
                        let visible = self.lens.toggle(
                            head_pos,
                            head_forward,
                            pick_ray,
                            1.35,
                            shared,
                            &frame,
                        );
                        if !visible {
                            self.lens_keyboard.set_visible(false);
                            self.lens_kb_primary_was_down = false;
                            self.lens_kb_hit_active = false;
                        }
                        context_closed_this_frame = true;
                        self.context_board = None;
                        self.context_leave_miss = 0;
                        self.context_pending_anchor = None;
                        context_sticky_tip = None;
                        self.laser.clear_all_ui_stickiness();
                        log::info!("XR spatial_lens visible={visible}");
                    }
                    ContextEvent::None => {}
                }
            }
            if self.context_radial.dirty {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
                self.context_radial.dirty = false;
            }
        } else {
            self.context_leave_miss = 0;
        }
        if let Some(eid) = context_save_eid {
            if self.ui.state.inventory_blocked() {
                self.context_radial.set_status("Save needs Live session");
            } else if self.context_save_pending {
                self.context_radial.set_status("Save already in flight");
            } else {
                match shared.inventory_peer_actions.lock() {
                    Ok(mut q) => {
                        self.context_save_corr_seq = self.context_save_corr_seq.wrapping_add(1);
                        let corr = self.context_save_corr_seq;
                        q.push(InventoryPeerRequest::PutBack {
                            entity_ids: vec![eid],
                            correlation: Some(corr),
                        });
                        self.context_save_owner = self.context_radial.owner;
                        self.context_save_correlation = Some(corr);
                        self.context_save_pending = true;
                        self.context_save_started_at = Some(Instant::now());
                        self.context_radial.set_status("Saving…");
                    }
                    Err(_) => {
                        self.context_radial.set_status("Save queue unavailable");
                        log::warn!("inventory_peer_actions lock poisoned — XR Save dropped");
                    }
                }
            }
            if self.context_radial.open && self.context_radial.dirty {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
                self.context_radial.dirty = false;
            }
        }

        let laser_hand = if context_closed_this_frame {
            // Avoid a 1-frame mismatch where world_hit_pairs and grab hold ran while Context was
            // still open before leave_close cleared context_board.
            None
        } else {
            select_laser_hand(
                self.context_radial.open,
                self.context_radial.owner,
                self.held_grab.map(|g| g.hand),
                smooth_left,
                smooth_right,
                input.trigger,
                spatial_laser_cfg.laser_show_primary_min,
            )
        };
        let active_world_hit = laser_hand.and_then(|hand| world_hit_pairs[hand_index(hand)]);
        let world_hit_raw = active_world_hit.map(|(hit, _)| hit);
        let world_hit_id = active_world_hit.map(|(_, state)| state.entity_id);
        // Keep Dash UI hover / click ray and rendered laser hand unified (#560).
        smooth_aim_pose = resolve_active_aim_pose(laser_hand, smooth_left, smooth_right);

        if self.ui.state.open {
            self.ui.prepare_dash_frame();
        }

        let (dash_click_target, dash_tip_stage, dash_cursor_kind) = self.resolve_dash_pointer_step(
            head_pos,
            head_orient,
            smooth_aim_pose,
            laser_hand,
            input.trigger,
            select_bool,
            select_down_for_ui,
            &spatial_laser_cfg,
            dt,
        );

        // S10: Device-agnostic Spatial Lens driven by active XR hand laser + trigger + Virtual Keyboard.
        let lens_active = self.lens.is_visible()
            && !self.ui.state.open
            && !self.context_radial.open
            && !context_closed_this_frame;
        let lens_trigger = match laser_hand {
            Some(HandSide::Left) => trigger_l,
            Some(HandSide::Right) => trigger_r,
            None => 0.0,
        }
        .max(if select_bool { 1.0 } else { 0.0 });
        let lens_primary_down = select_down_for_ui || lens_trigger >= PRIMARY_TRIGGER_THRESHOLD;
        let mut lens_kb_tip_stage: Option<(Vec3, LaserCursorKind)> = None;
        let mut gizmo_mesh: Option<std::sync::Arc<crate::gizmo::GizmoMeshData>> = None;
        if lens_active {
            let stage_ray_opt = smooth_aim_pose.map(|(p, o)| pose_to_ray(p, o));

            let editing_text = self.lens.is_editing_text();
            self.lens_keyboard.set_visible(editing_text);
            let mut kb_consumed_ray = false;
            if editing_text {
                if let Some(stage_ray) = stage_ray_opt {
                    if let Some(kb_hit) = ray_hit_keyboard_board(head_pos, head_orient, stage_ray) {
                        kb_consumed_ray = true;
                        self.lens_keyboard.set_pointer(kb_hit.px, kb_hit.py);
                        let kb_rising = lens_primary_down && !self.lens_kb_primary_was_down;
                        if kb_rising {
                            if let PressResult::Consumed(Some(ev)) =
                                self.lens_keyboard.press(kb_hit.px, kb_hit.py)
                            {
                                if let Some(act) = self.apply_lens_keyboard_event(ev) {
                                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                        q.push(crate::spatial_lens::SpatialLensCommand::Action(
                                            act,
                                        ));
                                    }
                                }
                            }
                        }
                        let len = (kb_hit.t - LASER_TIP_GAP).max(0.01);
                        lens_kb_tip_stage = Some((
                            stage_ray.origin + stage_ray.dir * len,
                            LaserCursorKind::Text,
                        ));
                    } else {
                        self.lens_keyboard.clear_pointer();
                    }
                } else {
                    self.lens_keyboard.clear_pointer();
                }
            }
            // Track raw trigger state regardless of keyboard hit so sweeping an already-held
            // trigger onto the keyboard never fires a spurious rising-edge press.
            let lens_trigger_rising = lens_primary_down && !self.lens_kb_primary_was_down;
            self.lens_kb_primary_was_down = lens_primary_down;
            self.lens_kb_hit_active = kb_consumed_ray;

            let frame = FrameViewPair::new(
                shared.epoch.display_frame_snapshot(),
                shared.scene_store.load(),
            );
            let mut cmds = self.lens.tick(
                SpatialLensPointerInput {
                    eye_pos: head_pos,
                    ray: if kb_consumed_ray { None } else { stage_ray_opt },
                    ray_already_smoothed: true,
                    primary_down: !kb_consumed_ray && lens_primary_down,
                    trigger_analog: if kb_consumed_ray { 0.0 } else { lens_trigger },
                    active_grab_entity: self.held_grab.map(|g| g.entity_id),
                },
                shared,
                &frame,
                &spatial_laser_cfg,
            );
            // S15: XR laser reference bind — trigger rising edge on a world entity while
            // off-panel completes pending EntityRef / ComponentRef binding.
            if !kb_consumed_ray
                && lens_trigger_rising
                && self.lens.hit_t().is_none()
                && !self.lens.gizmo.captures_pointer()
                && self.lens.state.is_ref_bind_pending()
            {
                if let Some(eid) = world_hit_id {
                    if let Some(act) = self.lens.state.try_complete_world_ref_bind(eid, &frame) {
                        cmds.push(crate::spatial_lens::SpatialLensCommand::Action(act));
                    }
                }
            }
            if !cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(cmds);
                }
            }
            // S14: OpenXR two-hand scale/rotate & 3D Gizmo laser drag in world space.
            // Collect selected targets once and share across both paths.
            let gizmo_targets = self.lens.collect_selected_gizmo_targets(shared, &frame);
            let inv_floor = floor_model.inverse();
            let left_world = aim_left_pose.map(|(p, _)| inv_floor.transform_point3(p));
            let right_world = aim_right_pose.map(|(p, _)| inv_floor.transform_point3(p));
            let two_hand_blocked = self.ui.state.open
                || self.context_radial.open
                || self.held_grab.is_some()
                || grab_released_this_frame;
            // On the handoff frame where a 1-frame-early single-hand Grab is releasing,
            // withhold `both_grab_down` so `two_hand_was_down` stays `false` and the next
            // frame sees a clean rising edge into `TwoHandManipState::begin`.
            let both_grips_for_two_hand =
                self.grip_held[0] && self.grip_held[1] && !grab_released_this_frame;
            let two_hand_cmds = self.lens.tick_two_hand_with_targets(
                &gizmo_targets,
                left_world,
                right_world,
                both_grips_for_two_hand,
                two_hand_blocked,
            );
            let world_ray = if kb_consumed_ray {
                None
            } else {
                stage_ray_opt.map(|r| ray_to_world(r, floor_model))
            };
            let cam_world = inv_floor.transform_point3(head_pos);
            let (gizmo_cmds, mesh) = self.lens.tick_gizmo_with_targets(
                &gizmo_targets,
                cam_world,
                world_ray,
                !kb_consumed_ray && lens_primary_down,
                two_hand_blocked,
            );
            gizmo_mesh = mesh
                .is_some()
                .then(|| self.lens.gizmo.cached_mesh_arc())
                .flatten();
            if !two_hand_cmds.is_empty() || !gizmo_cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(two_hand_cmds);
                    q.extend(gizmo_cmds);
                }
            }
            self.lens_keyboard.set_visible(self.lens.is_editing_text());
        } else {
            if self.lens.is_visible() && !context_closed_this_frame {
                self.lens.suspend_interaction(shared);
            }
            self.lens.gizmo.cancel();
            self.lens_keyboard.set_visible(false);
            self.lens_kb_hit_active = false;
            self.lens_kb_primary_was_down = lens_primary_down;
        }

        let draw_hands = if context_closed_this_frame {
            [None, None]
        } else {
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                context_open: self.context_radial.open,
                context_owner: self.context_radial.owner,
                held_hand: self.held_grab.map(|g| g.hand),
                lens_active,
                primary_hand: laser_hand,
                smooth_left: smooth_left.is_some(),
                smooth_right: smooth_right.is_some(),
                trigger: input.trigger,
                cfg: &spatial_laser_cfg,
            })
        };
        // Dense pack into GPU prepare slots (index ≠ HandSide).
        let mut laser_beams: [Option<LaserBeamDraw>; LASER_BEAM_SLOTS] = [None; LASER_BEAM_SLOTS];
        let mut beam_i = 0usize;
        for hand in [HandSide::Left, HandSide::Right] {
            if draw_hands[hand_index(hand)].is_none() || beam_i >= LASER_BEAM_SLOTS {
                continue;
            }
            let Some((aim_pos, aim_orient)) = (match hand {
                HandSide::Left => smooth_left,
                HandSide::Right => smooth_right,
            }) else {
                continue;
            };
            let raw_orient = match hand {
                HandSide::Left => aim_left_pose.map(|(_, o)| o).unwrap_or(aim_orient),
                HandSide::Right => aim_right_pose.map(|(_, o)| o).unwrap_or(aim_orient),
            };
            let stage_ray = pose_to_ray(aim_pos, aim_orient);
            let raw_dir = pose_to_ray(aim_pos, raw_orient).dir;
            let is_primary = laser_hand == Some(hand);
            let hand_hit = world_hit_pairs[hand_index(hand)];
            let hand_hit_raw = hand_hit.map(|(hit, _)| hit);
            let hand_hit_id = hand_hit.map(|(_, state)| state.entity_id);
            let (target_stage, cursor) = if self.ui.state.open {
                if is_primary {
                    let tip = dash_tip_stage.unwrap_or_else(|| {
                        stage_ray.origin + stage_ray.dir * OPEN_AIR_LASER_LENGTH
                    });
                    (tip, dash_cursor_kind)
                } else {
                    (
                        stage_ray.origin + stage_ray.dir * OPEN_AIR_LASER_LENGTH,
                        LaserCursorKind::Default,
                    )
                }
            } else if let (true, Some((c, o))) = (self.context_radial.open, self.context_board) {
                if let Some((vis_uv, hovered)) = context_sticky_tip {
                    let (bw, bh) =
                        context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                    let header = GpuPanelHeader {
                        world_matrix: context_board_world_matrix(c, o).to_cols_array_2d(),
                        dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
                        prim_start_index: 0,
                        prim_count: 0,
                        lod_level: 0,
                        _pad: 0,
                    };
                    let tip = canvas_uv_to_world_pos(&header, vis_uv[0], vis_uv[1], LASER_TIP_GAP);
                    let kind = if hovered {
                        LaserCursorKind::Interaction
                    } else {
                        LaserCursorKind::Default
                    };
                    (tip, kind)
                } else {
                    let len = laser_length_context_board(c, o, stage_ray);
                    (
                        stage_ray.origin + stage_ray.dir * len,
                        LaserCursorKind::Default,
                    )
                }
            } else if let Some(held) = self.held_grab.filter(|h| h.hand == hand) {
                (
                    grab_anchor_stage_pos(
                        held,
                        shared.grab_move_display_pose(held.entity_id),
                        floor_model,
                        stage_ray,
                    ),
                    LaserCursorKind::Grab,
                )
            } else if is_primary {
                if let Some((kb_tip, kb_kind)) = lens_kb_tip_stage {
                    (kb_tip, kb_kind)
                } else if let Some(lens_t) = lens_active.then(|| self.lens.hit_t()).flatten() {
                    let len = (lens_t - LASER_TIP_GAP).max(0.01);
                    (
                        stage_ray.origin + stage_ray.dir * len,
                        self.lens.cursor_kind(),
                    )
                } else {
                    let len = laser_length_from_world_hit(hand_hit_raw.or(world_hit_raw));
                    let eid = hand_hit_id.or(world_hit_id);
                    let kind = if let Some(eid) = eid {
                        if shared.is_peer_soft_leased(eid) {
                            LaserCursorKind::PeerLocked
                        } else {
                            LaserCursorKind::Grab
                        }
                    } else {
                        LaserCursorKind::Default
                    };
                    (stage_ray.origin + stage_ray.dir * len, kind)
                }
            } else {
                let len = laser_length_from_world_hit(hand_hit_raw);
                let kind = if let Some(eid) = hand_hit_id {
                    if shared.is_peer_soft_leased(eid) {
                        LaserCursorKind::PeerLocked
                    } else {
                        LaserCursorKind::Grab
                    }
                } else {
                    LaserCursorKind::Default
                };
                (stage_ray.origin + stage_ray.dir * len, kind)
            };
            laser_beams[beam_i] = Some(LaserBeamDraw {
                curve: QuadraticBezier3::from_raw_aim(
                    aim_pos.to_array(),
                    raw_dir.to_array(),
                    target_stage.to_array(),
                ),
                cursor,
            });
            beam_i += 1;
        }

        self.ui_upload_headers.clear();
        self.ui_upload_prims.clear();
        let ui_cw = UI_CANVAS_W as f32;
        let ui_ch = UI_CANVAS_H as f32;
        let dash_key = self.ui.dash_pack_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        let dash_hud_key = self.ui.dash_hud_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        let boards_tier2 = self.ui.keyboard_overlay().is_some()
            || self.ui.candidates_overlay().is_some()
            || self.context_radial.open
            || self.lens.is_visible();
        let reuse_dash = self.ui.state.open && self.dash_pack.can_reuse_dash(dash_key);
        if self.ui.state.open && !reuse_dash {
            self.dash_pack.begin_dash_tier2_frame();
        }
        if boards_tier2 {
            self.dash_pack.begin_boards_tier2_frame();
        }
        if self.lens.is_visible() {
            let lens_frame = crate::spatial_lens::FrameViewPair::new(
                shared.epoch.display_frame_snapshot(),
                shared.scene_store.load(),
            );
            self.lens
                .repack_with_tier2(shared, &lens_frame, &mut self.dash_pack.tier2_boards);
        }
        let draw_ui_panels = if self.ui.state.open {
            let (chrome, page, popup) = self.ui.dash_pack_ref();
            let hud = self.ui.dash_hud_ref();
            self.dash_pack.pack_dash_with_hud_into(
                chrome,
                ui_cw,
                ui_ch,
                head_pos,
                head_orient,
                page,
                popup,
                hud,
                0,
                0,
                dash_key,
                dash_hud_key,
                &mut self.ui_upload_headers,
                &mut self.ui_upload_prims,
            );
            if let Some(kb) = self.ui.keyboard_overlay() {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                let (bw, bh) = keyboard_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                self.dash_pack.pack_board(
                    kb,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    1,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            if let Some(cand) = self.ui.candidates_overlay() {
                use crate::ime_candidates::{
                    candidates_board_size, candidates_board_world_matrix, CAND_CANVAS_H,
                    CAND_CANVAS_W,
                };
                let (bw, bh) = candidates_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                let panel_index = self.ui_upload_headers.len() as u16;
                self.dash_pack.pack_board(
                    cand,
                    CAND_CANVAS_W,
                    CAND_CANVAS_H,
                    bw,
                    bh,
                    candidates_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            true
        } else if self.context_radial.open {
            if self.context_view.paint.prims.is_empty() {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            }
            if let Some((center, orient)) = self.context_board {
                let (bw, bh) =
                    context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                self.dash_pack.pack_board(
                    &self.context_view,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    bw,
                    bh,
                    context_board_world_matrix(center, orient),
                    0,
                    0,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
                true
            } else {
                false
            }
        } else if self.lens.is_visible() {
            self.lens
                .append_panels_to(&mut self.ui_upload_headers, &mut self.ui_upload_prims);
            if self.lens_keyboard.visible {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                match self.lens_keyboard.take_paint_dirty() {
                    PaintDirty::Full => {
                        build_keyboard_view(&mut self.lens_keyboard_view, &mut self.lens_keyboard);
                    }
                    PaintDirty::Hover => {
                        if self.lens_keyboard_view.paint.prims.is_empty() {
                            build_keyboard_view(
                                &mut self.lens_keyboard_view,
                                &mut self.lens_keyboard,
                            );
                        } else {
                            apply_keyboard_hover_colors(
                                &mut self.lens_keyboard_view,
                                &self.lens_keyboard,
                            );
                        }
                    }
                    PaintDirty::Clean => {
                        if self.lens_keyboard_view.paint.prims.is_empty() {
                            build_keyboard_view(
                                &mut self.lens_keyboard_view,
                                &mut self.lens_keyboard,
                            );
                        }
                    }
                }
                let (bw, bh) = keyboard_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                let panel_index = self.ui_upload_headers.len() as u16;
                self.dash_pack.pack_board(
                    &self.lens_keyboard_view,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            !self.ui_upload_headers.is_empty()
        } else {
            false
        };

        // Official default nameplates (x0152 Phase 2): world-space, Dash-independent.
        // `boards_tier2` already began the Tier2 atlas when KB / candidates / context packed.
        let mut boards_tier2_begun = boards_tier2;
        let anchors = shared.remote_nameplate_anchors();
        let has_nameplates = self.nameplate_cache.pack_from_shared(
            shared,
            &mut self.dash_pack,
            &anchors,
            head_pos,
            &mut self.ui_upload_headers,
            &mut self.ui_upload_prims,
            &mut boards_tier2_begun,
        );
        let draw_ui_panels = draw_ui_panels || has_nameplates;

        let highlight = self.held_grab.map(|g| g.entity_id).or(world_hit_id);

        // Select click (CPU UI) — reuses the stickiness / press-lock resolved UV (#556).
        if select_down_for_ui && !self.select_was_down {
            if let Some(target) = dash_click_target {
                let action = match target {
                    DashClickTarget::Candidates(px, py) => {
                        if let Some(idx) = self.ui.on_candidates_click(px, py) {
                            shared.ime_bridge.request_candidate_select(idx);
                        }
                        UiAction::None
                    }
                    DashClickTarget::Keyboard(px, py) => {
                        let action = self.ui.on_keyboard_click(px, py);
                        self.ui.flush_ime_injects_to_bridge(shared);
                        self.ui.push_dash_logic(shared);
                        action
                    }
                    DashClickTarget::Dash(px, py) => {
                        let action = self.ui.on_click(px, py);
                        self.ui.flush_ime_injects_to_bridge(shared);
                        action
                    }
                };
                self.dispatch_ui_action(action, shared);
                // Clear stickiness / press-lock after click dispatch so tab switches, modals,
                // or layout changes never inherit a stale sticky rect or 150ms lock (#556).
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                }
            }
        }
        self.select_was_down = select_down_for_ui;
        self.ui.push_dash_logic(shared);

        XrFrameDraw {
            floor_model,
            highlight,
            laser_beams,
            gizmo_mesh,
            draw_ui_panels,
            head: (head_pos, head_orient),
            smooth_aim: smooth_aim_pose,
        }
    }

    /// Route an XR Virtual Keyboard event into Name or Hierarchy-filter editing (S10 / S13 / P2-2).
    fn apply_lens_keyboard_event(
        &mut self,
        ev: KeyboardEvent,
    ) -> Option<crate::spatial_lens::InspectorAction> {
        match ev {
            KeyboardEvent::Text(text) => {
                self.lens.on_text_input(&text);
                None
            }
            KeyboardEvent::Backspace => {
                self.lens.on_backspace();
                None
            }
            KeyboardEvent::Enter | KeyboardEvent::Hide => {
                if self.lens.is_editing_hierarchy_filter() {
                    self.lens.finish_hierarchy_filter_edit();
                    None
                } else {
                    self.lens.finish_name_edit()
                }
            }
            KeyboardEvent::ImeToggle | KeyboardEvent::ImeCycleProfile => None,
        }
    }

    /// Resolves Context Radial pointer UV with magnetic stickiness and trigger press-lock (#556).
    #[allow(clippy::too_many_arguments)]
    fn resolve_context_pointer_step(
        &mut self,
        board_center: Vec3,
        board_orient: Quat,
        aim_pos: Vec3,
        aim_orient: Quat,
        ctx_hand: Option<HandSide>,
        ctx_trigger: f32,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> (Option<([f32; 2], bool)>, bool) {
        if let Some(hand) = ctx_hand {
            self.laser.clear_other_hand_ui_stickiness(hand);
        }
        let ray = pose_to_ray(aim_pos, aim_orient);
        match classify_context_board_ray(
            board_center,
            board_orient,
            ray,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
        ) {
            ContextBoardRayHit::Inside { px, py } | ContextBoardRayHit::Edge { px, py } => {
                let (hovered_binding, hovered_rect) = self
                    .context_radial
                    .hit_item_with_rect(px, py)
                    .unwrap_or((0, [0.0; 4]));
                let (visual_uv, hit_uv, sticky_binding) = if let Some(hand) = ctx_hand {
                    let res = self.laser.apply_ui_stickiness(
                        hand,
                        UiStickySurface::Context,
                        [px, py],
                        hovered_binding,
                        hovered_rect,
                        ctx_trigger,
                        cfg,
                        dt,
                    );
                    (res.visual_uv, res.hit_uv, res.binding)
                } else {
                    ([px, py], [px, py], hovered_binding)
                };
                // Keep the board crosshair aligned with the visual laser tip whenever `visual_uv`
                // already lands in the same sticky item's arc; only fall back to the rect-clamped
                // `hit_uv` when press-lock or margin stickiness holds the item from outside its arc.
                let pointer_uv = if sticky_binding != 0
                    && !self
                        .context_radial
                        .hit_item_with_rect(visual_uv[0], visual_uv[1])
                        .is_some_and(|(b, _)| b == sticky_binding)
                {
                    hit_uv
                } else {
                    visual_uv
                };
                self.context_radial
                    .set_pointer(pointer_uv[0], pointer_uv[1]);
                self.context_leave_miss = 0;
                (Some((visual_uv, sticky_binding != 0)), false)
            }
            ContextBoardRayHit::Miss => {
                if let Some(hand) = ctx_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, ctx_trigger);
                }
                self.context_radial.clear_pointer();
                let mut leave_close = false;
                if !self.context_save_pending {
                    self.context_leave_miss = self.context_leave_miss.saturating_add(1);
                    if self.context_leave_miss >= context_radial::LEAVE_MISS_FRAMES {
                        leave_close = true;
                    }
                }
                (None, leave_close)
            }
        }
    }

    /// Resolves Dash / Keyboard / Candidates pointer UV, stickiness, press-lock, tip position,
    /// and context-sensitive cursor kind (#556).
    #[allow(clippy::too_many_arguments)]
    fn resolve_dash_pointer_step(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_aim_pose: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        trigger: [f32; 2],
        select_bool: bool,
        select_down_for_ui: bool,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> (Option<DashClickTarget>, Option<Vec3>, LaserCursorKind) {
        let dash_trigger = match laser_hand {
            Some(HandSide::Left) => trigger[0],
            Some(HandSide::Right) => trigger[1],
            None => 0.0,
        }
        .max(if select_bool { 1.0 } else { 0.0 });
        if !self.ui.state.open {
            if !self.context_radial.open {
                self.laser.clear_all_ui_stickiness();
                self.laser.sync_ui_trigger(HandSide::Left, trigger[0]);
                self.laser.sync_ui_trigger(HandSide::Right, trigger[1]);
            }
            self.ui.clear_pointer();
            self.ui.clear_candidates_pointer();
            return (None, None, LaserCursorKind::Default);
        }
        if let Some(hand) = laser_hand {
            let other = match hand {
                HandSide::Left => HandSide::Right,
                HandSide::Right => HandSide::Left,
            };
            self.laser.clear_ui_stickiness(other);
            self.laser
                .sync_ui_trigger(other, trigger[hand_index(other)]);
        }
        let Some((aim_pos, aim_orient)) = smooth_aim_pose else {
            self.laser.clear_all_ui_stickiness();
            self.laser.sync_ui_trigger(HandSide::Left, trigger[0]);
            self.laser.sync_ui_trigger(HandSide::Right, trigger[1]);
            self.ui.clear_pointer();
            self.ui.clear_candidates_pointer();
            return (None, None, LaserCursorKind::Default);
        };
        let ray = pose_to_ray(aim_pos, aim_orient);
        match pick_open_dash_ui_board(
            head_pos,
            head_orient,
            ray,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
            self.ui.keyboard.visible,
            self.ui.candidates.visible,
        ) {
            Some(n) if n.kind == UiBoardHitKind::Candidates => {
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, dash_trigger);
                }
                self.ui.clear_keyboard_pointer();
                self.ui.on_candidates_pointer(n.hit.px, n.hit.py);
                let len = (n.hit.t - LASER_TIP_GAP).max(0.01);
                (
                    Some(DashClickTarget::Candidates(n.hit.px, n.hit.py)),
                    Some(ray.origin + ray.dir * len),
                    LaserCursorKind::Text,
                )
            }
            Some(n) if n.kind == UiBoardHitKind::Keyboard => {
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, dash_trigger);
                }
                self.ui.clear_candidates_pointer();
                self.ui.on_keyboard_pointer(n.hit.px, n.hit.py);
                let len = (n.hit.t - LASER_TIP_GAP).max(0.01);
                (
                    Some(DashClickTarget::Keyboard(n.hit.px, n.hit.py)),
                    Some(ray.origin + ray.dir * len),
                    LaserCursorKind::Text,
                )
            }
            Some(n) if n.kind == UiBoardHitKind::Dash => {
                let scroll_dragging = self.ui.state.settings_scroll_drag.is_some()
                    || self.ui.state.organizing_scroll_drag.is_some();
                let raw_hit = self.ui.hit_test_with_rect(n.hit.px, n.hit.py);
                let on_slider =
                    raw_hit.is_some_and(|(id, _)| id.cursor_kind() == LaserCursorKind::Slider);
                let press_locked = laser_hand.is_some_and(|h| self.laser.is_ui_press_locked(h));
                let (visual_uv, hit_uv) = if scroll_dragging || (on_slider && !press_locked) {
                    if let Some(hand) = laser_hand {
                        self.laser.clear_ui_stickiness(hand);
                        self.laser.sync_ui_trigger(hand, dash_trigger);
                    }
                    ([n.hit.px, n.hit.py], [n.hit.px, n.hit.py])
                } else {
                    // Exclude non-interactive full-canvas sinks (Default) so blockers never steal
                    // stickiness from foreground buttons; Slider widgets are handled above.
                    let (hovered_binding, hovered_rect) = raw_hit
                        .filter(|(id, _)| id.cursor_kind() != LaserCursorKind::Default)
                        .map(|(id, r)| ((id as u32) + 1, r))
                        .unwrap_or((0, [0.0; 4]));
                    if let Some(hand) = laser_hand {
                        let res = self.laser.apply_ui_stickiness(
                            hand,
                            UiStickySurface::Dash,
                            [n.hit.px, n.hit.py],
                            hovered_binding,
                            hovered_rect,
                            dash_trigger,
                            cfg,
                            dt,
                        );
                        (res.visual_uv, res.hit_uv)
                    } else {
                        ([n.hit.px, n.hit.py], [n.hit.px, n.hit.py])
                    }
                };
                self.ui.clear_keyboard_pointer();
                self.ui.clear_candidates_pointer();
                self.ui.on_pointer(hit_uv[0], hit_uv[1], select_down_for_ui);
                let dash_header = dash_hit_header(
                    head_pos,
                    head_orient,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    QUAD_WIDTH,
                    QUAD_HEIGHT,
                    QUAD_DISTANCE,
                );
                let tip =
                    canvas_uv_to_world_pos(&dash_header, visual_uv[0], visual_uv[1], LASER_TIP_GAP);
                let cursor = if self.ui.state.settings_scroll_drag.is_some()
                    || self.ui.state.organizing_scroll_drag.is_some()
                {
                    LaserCursorKind::Slider
                } else {
                    self.ui
                        .state
                        .hover
                        .map(WidgetId::cursor_kind)
                        .unwrap_or(LaserCursorKind::Default)
                };
                (
                    Some(DashClickTarget::Dash(hit_uv[0], hit_uv[1])),
                    Some(tip),
                    cursor,
                )
            }
            _ => {
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, dash_trigger);
                }
                self.ui.clear_pointer();
                self.ui.clear_candidates_pointer();
                (None, None, LaserCursorKind::Default)
            }
        }
    }

    fn dispatch_ui_action(&mut self, action: UiAction, shared: &SharedState) {
        match action {
            UiAction::ExitClientOnly | UiAction::ExitClientAndHost => {
                log::info!("XR UI: exit (handover + stop local host via Desktop)");
                shared.presentation.request_host_shutdown();
                self.exit_requested = true;
            }
            UiAction::ApplyOperatorEndpoints => {
                self.ui.push_dash_logic(shared);
                shared.presentation.request_apply_operator_endpoints();
                self.ui.state.connection.home_status =
                    "Applying server… (Desktop owns endpoints)".into();
                self.ui.rebuild();
            }
            UiAction::AuthLogin => {
                self.ui.push_dash_logic(shared);
                if let Ok(mut slot) = shared.xr_auth_handoff.lock() {
                    *slot = Some(crate::surface::XrAuthHandoff::Login {
                        identifier: self.ui.state.connection.home_identifier.clone(),
                        password: self.ui.state.connection.home_password.clone(),
                        remember: self.ui.state.connection.home_remember_me,
                    });
                }
                shared.presentation.request_auth_login();
                self.ui.state.connection.home_status =
                    "Signing in… (Desktop owns auth HTTP)".into();
                self.ui.rebuild();
            }
            UiAction::AuthRegister => {
                self.ui.push_dash_logic(shared);
                if let Ok(mut slot) = shared.xr_auth_handoff.lock() {
                    *slot = Some(crate::surface::XrAuthHandoff::Register {
                        username: self.ui.state.connection.home_username.clone(),
                        email: self.ui.state.connection.home_email.clone(),
                        birthday: self.ui.state.connection.home_birthday.clone(),
                        password: self.ui.state.connection.home_password.clone(),
                        remember: self.ui.state.connection.home_remember_me,
                        tos_agreed: self.ui.state.connection.home_tos_agreed,
                    });
                }
                shared.presentation.request_auth_register();
                self.ui.state.connection.home_status =
                    "Registering… (Desktop owns auth HTTP)".into();
                self.ui.rebuild();
            }
            UiAction::AuthLogout => {
                shared.presentation.request_leave();
                self.ui.state.end_session_enter();
                self.ui.state.room.worlds_waiting_host = false;
                self.ui.state.room.worlds_host_disconnect = false;
                self.ui.state.room.worlds_can_host_rescue = false;
                self.ui.state.room.worlds_seen_frame_tick = None;
                self.ui.state.room.worlds_last_frame_at = None;
                self.ui.state.room.worlds_in_room = false;
                self.ui.state.room.worlds_key_stale = false;
                self.ui.state.room.worlds_rooms.clear();
                self.ui.state.room.worlds_selected = None;
                self.ui.state.room.worlds_catalog_scroll = 0;
                self.ui.state.room.worlds_catalog_scroll_accum = 0.0;
                self.ui.state.room.worlds_status.clear();
                self.ui.state.room.in_session_peer = false;
                self.ui.state.room.inventory_live_peer = false;
                if self.ui.state.tab == crate::system_ui::DashTab::Room {
                    self.ui.state.tab = crate::system_ui::DashTab::Home;
                }
                self.ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
                self.ui.state.connection.home_logged_in_as = None;
                self.ui.state.room.home_create_open = false;
                self.ui.state.connection.shell = crate::system_ui::OnboardingShell::Step1Operator;
                self.ui.state.connection.home_status =
                    "Signing out… (Desktop owns Zenoh leave) — choose where to connect".into();
                self.ui.state.reload_connection_profiles();
                self.ui.mark_dash_chrome_dirty();
                self.ui.mark_dash_logic_dirty();
                self.ui.rebuild();
            }
            UiAction::WorldsLeave | UiAction::ReportKeepAndLeave => {
                // x0154: "keep audio for report and leave" keeps the explicit draft first; when
                // nothing could be kept the user still leaves (and can report without audio).
                if action == UiAction::ReportKeepAndLeave {
                    let _ = self
                        .ui
                        .apply_report_op(shared, crate::system_ui::ReportOp::KeepDraft);
                }
                shared.presentation.request_session_leave();
                self.ui.state.end_session_enter();
                self.ui.state.room.worlds_waiting_host = false;
                self.ui.state.room.worlds_host_disconnect = false;
                self.ui.state.room.worlds_in_room = false;
                self.ui.state.room.worlds_status = "Leaving… (Desktop owns Zenoh leave)".into();
                self.ui.state.room.in_session_peer = false;
                self.ui.state.room.inventory_live_peer = false;
                if self.ui.state.tab == crate::system_ui::DashTab::Room {
                    self.ui.state.tab = crate::system_ui::DashTab::Home;
                }
                self.ui.mark_dash_chrome_dirty();
                self.ui.mark_dash_logic_dirty();
                self.ui.rebuild();
            }
            UiAction::WorldsRejoin => {
                shared.presentation.request_rejoin();
                self.ui.state.room.worlds_status = "Rejoining… (Desktop owns HTTP/Zenoh)".into();
                self.ui.mark_dash_chrome_dirty();
                self.ui.mark_dash_form_dirty();
                self.ui.rebuild();
            }
            UiAction::StartSession => {
                // x0123: PCVR companion owns HTTP/Zenoh/HostSupervisor — pull form on Desktop.
                self.ui.push_dash_logic(shared);
                shared.presentation.request_start_session();
                self.ui.state.connection.home_status =
                    "Starting session… (Desktop owns host HTTP/Zenoh)".into();
                self.ui.mark_dash_form_dirty();
                self.ui.rebuild();
            }
            UiAction::WorldsHostRescue => {
                // x0123: push chrome so Desktop sees server_operator; rescue eligibility stays Desktop-local.
                self.ui.push_dash_logic(shared);
                shared.presentation.request_host_rescue();
                self.ui.state.room.worlds_status =
                    "Hosting… (Desktop owns Host Rescue HTTP/Zenoh)".into();
                self.ui.state.connection.home_status = self.ui.state.room.worlds_status.clone();
                self.ui.mark_dash_form_dirty();
                self.ui.rebuild();
            }
            action @ (UiAction::JoinRoom
            | UiAction::WorldsRefresh
            | UiAction::WorldsJoinGuest
            | UiAction::WorldsHostRoom
            | UiAction::WorldsTakeover
            | UiAction::RoomKick) => {
                enqueue_worlds_peer(&mut self.ui, shared, action);
            }
            action @ (UiAction::InventoryOpen
            | UiAction::InventoryRefresh
            | UiAction::InventoryTakeOut
            | UiAction::InventoryPutBack
            | UiAction::InventoryDespawn
            | UiAction::RoomSaveChanges) => {
                enqueue_inventory_peer(&mut self.ui, shared, action);
            }
            UiAction::HotswitchAutoChanged => {
                shared
                    .presentation
                    .set_hotswitch_auto(self.ui.state.hotswitch_auto);
                if self.ui.state.hotswitch_auto {
                    shared
                        .presentation
                        .auto_suppressed
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                    self.ui.state.hotswitch_suppressed = false;
                    self.ui.state.refresh_hotswitch_label();
                }
                self.ui.rebuild();
            }
            UiAction::ServerOperatorChanged => {
                let server_operator = self.ui.state.server_operator;
                crate::operator_prefs::update_prefs(|prefs| {
                    prefs.server_operator = server_operator;
                });
            }
            UiAction::DesktopHudHelpChanged => {
                let show_desktop_hud_help = self.ui.state.show_desktop_hud_help;
                crate::operator_prefs::update_prefs(|prefs| {
                    prefs.show_desktop_hud_help = show_desktop_hud_help;
                });
            }
            UiAction::LaserConfigChanged => {
                crate::laser_prefs::save(&self.ui.state.laser);
            }
            UiAction::Voice(op) => self.ui.apply_voice_op(shared, op),
            UiAction::Report(op) => {
                let _ = self.ui.apply_report_op(shared, op);
            }
            UiAction::GrabRadialSave(_) => {}
            UiAction::GrabRadialDuplicate(_) => {}
            // x014a: the re-consent prompt is opened only by the Desktop auth flow and is
            // never mirrored to XR, so this action cannot originate here.
            UiAction::TosReconsentAccept => {}
            UiAction::None => {}
        }
    }
}

fn enqueue_worlds_peer(ui: &mut SystemUi, shared: &SharedState, action: UiAction) {
    let req = match action {
        UiAction::WorldsRefresh => {
            let mine_only = ui.state.main_hub_tab == crate::system_ui::MainHubTab::Organizing;
            WorldsPeerRequest::Refresh { mine_only }
        }
        UiAction::JoinRoom => {
            // Push form so Desktop force_pull sees XR-typed home_room_id.
            ui.push_dash_logic(shared);
            WorldsPeerRequest::JoinRoom
        }
        UiAction::WorldsJoinGuest => {
            let Some(room_id) = ui.state.room.worlds_selected.clone() else {
                ui.state.room.worlds_status = "Select a room first".into();
                ui.rebuild();
                return;
            };
            WorldsPeerRequest::JoinGuest { room_id }
        }
        UiAction::WorldsHostRoom => {
            ui.push_dash_logic(shared);
            let Some(room_id) = ui.state.room.worlds_selected.clone() else {
                ui.state.room.worlds_status = "Select a room to host".into();
                ui.rebuild();
                return;
            };
            WorldsPeerRequest::HostRoom { room_id }
        }
        UiAction::WorldsTakeover => {
            ui.push_dash_logic(shared);
            WorldsPeerRequest::Takeover
        }
        UiAction::RoomKick => {
            let target_sub = ui.state.room_kick_sub.trim().to_string();
            if target_sub.is_empty() {
                ui.state.room_kick_status = "Enter a target sub to kick".into();
                ui.mark_dash_form_dirty();
                ui.rebuild();
                return;
            }
            WorldsPeerRequest::Kick { target_sub }
        }
        _ => return,
    };
    match shared.worlds_peer_actions.lock() {
        Ok(mut q) => q.push(req),
        Err(_) => {
            ui.state.room.worlds_status = "worlds peer queue unavailable".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
            ui.rebuild();
            log::warn!("worlds_peer_actions lock poisoned — XR Worlds op dropped");
            return;
        }
    }
    match action {
        UiAction::JoinRoom => {
            ui.state.connection.home_status = "Joining… (Desktop owns HTTP/Zenoh)".into();
            ui.mark_dash_form_dirty();
        }
        UiAction::WorldsRefresh => {
            ui.state.room.worlds_status = "Refreshing… (Desktop owns catalog HTTP)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::WorldsJoinGuest => {
            ui.state.room.worlds_status = "Joining… (Desktop owns HTTP/Zenoh)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::WorldsHostRoom => {
            ui.state.room.worlds_status = "Hosting… (Desktop owns host HTTP/Zenoh)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::WorldsTakeover => {
            ui.state.room.worlds_status = "Taking over… (Desktop owns host HTTP/Zenoh)".into();
            ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        }
        UiAction::RoomKick => {
            ui.state.room_kick_status = "Kicking… (Desktop owns HTTP)".into();
            ui.mark_dash_form_dirty();
        }
        _ => {}
    }
    ui.rebuild();
}

fn enqueue_inventory_peer(ui: &mut SystemUi, shared: &SharedState, action: UiAction) {
    let reqs: Vec<InventoryPeerRequest> = match action {
        // Open loads Drive on Desktop (#431); do not stack Refresh (avoid double HTTP).
        UiAction::InventoryOpen => vec![InventoryPeerRequest::Open],
        UiAction::InventoryRefresh => vec![InventoryPeerRequest::Refresh],
        UiAction::InventoryTakeOut => {
            let Some(i) = ui.state.inventory_selected else {
                ui.state.inventory_status = "select a blob or prefab node first".into();
                ui.rebuild();
                return;
            };
            let Some((node_id, kind, _)) = ui.state.inventory_nodes.get(i) else {
                ui.state.inventory_status = "select a blob or prefab node first".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::TakeOut {
                node_id: node_id.clone(),
                kind: kind.clone(),
            }]
        }
        UiAction::InventoryPutBack => {
            let entity_ids: Vec<u32> = ui
                .state
                .scene_selected
                .iter()
                .filter_map(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid))
                .collect();
            if entity_ids.is_empty() {
                ui.state.inventory_status =
                    "select one or more scene meshes first (Refresh if empty)".into();
                ui.rebuild();
                return;
            }
            vec![InventoryPeerRequest::PutBack {
                entity_ids,
                correlation: None,
            }]
        }
        UiAction::InventoryDespawn => {
            let Some(&i) = ui.state.scene_selected.first() else {
                ui.state.inventory_status = "select a scene mesh first (Refresh if empty)".into();
                ui.rebuild();
                return;
            };
            let Some(&(entity_id, _)) = ui.state.scene_meshes.get(i) else {
                ui.state.inventory_status = "select a scene mesh first (Refresh if empty)".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::Despawn { entity_id }]
        }
        UiAction::RoomSaveChanges => vec![InventoryPeerRequest::RoomSaveChanges],
        _ => return,
    };
    match shared.inventory_peer_actions.lock() {
        Ok(mut q) => q.extend(reqs),
        Err(_) => {
            ui.state.inventory_status = "inventory peer queue unavailable".into();
            ui.rebuild();
            log::warn!("inventory_peer_actions lock poisoned — XR Inventory op dropped");
        }
    }
}

fn sync_xr_hotswitch_ui(ui: &mut SystemUi, shared: &SharedState) {
    let started = shared.presentation.xr_session_started();
    let auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    let suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    let prev_label = ui.state.hotswitch_label.clone();
    let prev_auto = ui.state.hotswitch_auto;
    let prev_suppressed = ui.state.hotswitch_suppressed;
    let prev_available = ui.state.hotswitch_available;
    ui.state.hotswitch_available = started;
    ui.state.hotswitch_auto = auto;
    ui.state.hotswitch_suppressed = suppressed;
    ui.state.refresh_hotswitch_label();
    let view_changed = prev_auto != auto
        || prev_suppressed != suppressed
        || prev_available != ui.state.hotswitch_available
        || ui.state.hotswitch_label != prev_label;
    if view_changed && ui.state.open {
        ui.rebuild();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    fn core_for_logic_tests() -> XrFrameCore {
        // Minimal core without SharedState::new — fill via Default-like local shell.
        let mut ui = SystemUi::new();
        ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        let mut context_radial = ContextRadialState::default();
        context_radial.canvas_w = UI_CANVAS_W as f32;
        context_radial.canvas_h = UI_CANVAS_H as f32;
        XrFrameCore {
            ui,
            dash_pack: DashPanelPack::default(),
            nameplate_cache: crate::nameplate::NameplateCache::default(),
            ui_upload_headers: Vec::new(),
            ui_upload_prims: Vec::new(),
            menu_was_down: false,
            select_was_down: false,
            context_was_down_l: false,
            context_was_down_r: false,
            context_radial,
            context_view: AdaptedLayout::default(),
            context_board: None,
            context_leave_miss: 0,
            context_pending_anchor: None,
            context_save_pending: false,
            context_save_correlation: None,
            context_save_corr_seq: 0,
            context_save_owner: None,
            context_save_started_at: None,
            held_grab: None,
            grip_held: [false; 2],
            view_yaw: 0.0,
            snap_armed: true,
            was_vr_active: true,
            laser: XrLaserHands::default(),
            logged_box_count: None,
            pending_resume_snap: false,
            lens: SpatialLensController::new(),
            lens_keyboard: VirtualKeyboardState::default(),
            lens_keyboard_view: AdaptedLayout::default(),
            lens_kb_primary_was_down: false,
            lens_kb_hit_active: false,
            last_grab_scale_scrub: None,
            user_scale_start_dist: None,
            user_scale_base: 1.0,
            exit_requested: false,
        }
    }

    #[test]
    fn menu_edge_toggles_dash_open() {
        let mut core = core_for_logic_tests();
        assert!(!core.ui.state.open);
        core.apply_menu_edge(false);
        core.apply_menu_edge(true);
        assert!(core.ui.state.open);
        core.apply_menu_edge(false);
        core.apply_menu_edge(true);
        assert!(!core.ui.state.open);
    }

    fn sample_grab(entity_id: u32) -> HeldGrabState {
        sample_grab_for_hand(entity_id, HandSide::Right)
    }

    fn sample_grab_for_hand(entity_id: u32, hand: HandSide) -> HeldGrabState {
        HeldGrabState {
            entity_id,
            hand,
            distance: 2.0,
            local_anchor: Vec3::new(0.1, 0.0, 0.2),
            world_rot: Quat::IDENTITY,
            last_world_aim: Vec3::new(0.0, 1.0, -2.0),
            start_xyz: [0.0, 1.0, -2.0],
            start_scale: [1.0, 1.0, 1.0],
            current_scale: [1.0, 1.0, 1.0],
            bimanual_start_dist: None,
            bimanual_base_scale: [1.0, 1.0, 1.0],
            bimanual_latched: false,
        }
    }

    #[test]
    fn xr_bimanual_grab_scale_active_requires_same_entity_and_both_grips() {
        assert!(!xr_bimanual_grab_scale_active(10, false, Some(10)));
        assert!(!xr_bimanual_grab_scale_active(10, true, None));
        assert!(!xr_bimanual_grab_scale_active(10, true, Some(11)));
        assert!(!xr_bimanual_grab_scale_active(0, true, Some(0)));
        assert!(xr_bimanual_grab_scale_active(10, true, Some(10)));
    }

    #[test]
    fn xr_bimanual_latch_survives_brief_ray_miss_while_both_grips() {
        assert_eq!(
            xr_bimanual_latch_update(false, true, 10, Some(10)),
            (true, false)
        );
        assert_eq!(
            xr_bimanual_latch_update(true, true, 10, None),
            (true, false)
        );
        assert_eq!(
            xr_bimanual_latch_update(true, false, 10, None),
            (false, true)
        );
        assert_eq!(
            xr_bimanual_latch_update(false, true, 10, Some(11)),
            (false, true)
        );
    }

    #[test]
    fn xr_user_scale_gate_requires_mode_empty_hands_both_grips() {
        assert!(!xr_user_scale_gate(false, false, true));
        assert!(!xr_user_scale_gate(true, true, true));
        assert!(!xr_user_scale_gate(true, false, false));
        assert!(xr_user_scale_gate(true, false, true));
    }

    #[test]
    fn xr_user_scale_uniform_grows_shrinks_and_clamps() {
        use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
        assert!((xr_user_scale_uniform_from_hand_dist(1.0, 0.2, 0.4) - 2.0).abs() < 1e-5);
        assert!((xr_user_scale_uniform_from_hand_dist(2.0, 0.4, 0.2) - 1.0).abs() < 1e-5);
        assert!(
            (xr_user_scale_uniform_from_hand_dist(50.0, 0.1, 10.0) - GIZMO_SCALE_MAX).abs() < 1e-5
        );
        assert!(
            (xr_user_scale_uniform_from_hand_dist(0.05, 1.0, 0.01) - GIZMO_SCALE_MIN).abs() < 1e-5
        );
        assert!((xr_user_scale_uniform_from_hand_dist(1.0, 0.01, 0.5) - 1.0).abs() < 1e-5);
        assert!((xr_user_scale_uniform_from_hand_dist(1.0, 0.2, f32::NAN) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn xr_floor_model_user_scale_compresses_world_into_stage() {
        let root = Vec3::new(2.0, 0.0, -4.0);
        let unscaled = xr_floor_model_from_user_root(root, 0.0, 1.0);
        let scaled = xr_floor_model_from_user_root(root, 0.0, 2.0);
        let world_pt = root + Vec3::new(0.0, 0.0, -2.0);
        let stage_1 = unscaled.transform_point3(world_pt);
        let stage_2 = scaled.transform_point3(world_pt);
        assert!((stage_1 - Vec3::new(0.0, 0.0, -2.0)).length() < 1e-4);
        // User 2× larger → same world offset is half as far in stage (world looks smaller).
        assert!((stage_2 - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4);
        let inv = scaled.inverse();
        let back = inv.transform_point3(Vec3::new(0.0, 0.0, -1.0));
        assert!((back - world_pt).length() < 1e-4);
    }

    #[test]
    fn xr_bimanual_uniform_scale_grows_shrinks_and_clamps() {
        use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
        let base = [1.0, 1.0, 1.0];
        let grown = xr_bimanual_uniform_scale_from_hand_dist(base, 0.2, 0.4);
        assert!((grown[0] - 2.0).abs() < 1e-4, "grown={grown:?}");
        assert_eq!(grown[0], grown[1]);
        let shrunk = xr_bimanual_uniform_scale_from_hand_dist(base, 0.4, 0.2);
        assert!((shrunk[0] - 0.5).abs() < 1e-4, "shrunk={shrunk:?}");
        let maxed = xr_bimanual_uniform_scale_from_hand_dist([50.0, 50.0, 50.0], 0.1, 10.0);
        assert!((maxed[0] - GIZMO_SCALE_MAX).abs() < 1e-3);
        let mined = xr_bimanual_uniform_scale_from_hand_dist([0.05, 0.05, 0.05], 1.0, 0.01);
        assert!(mined[0] >= GIZMO_SCALE_MIN - 1e-5);
        // One-handed / invalid distances leave scale unchanged.
        assert_eq!(
            xr_bimanual_uniform_scale_from_hand_dist(base, 0.01, 0.5),
            base
        );
        assert_eq!(
            xr_bimanual_uniform_scale_from_hand_dist(base, 0.2, f32::NAN),
            base
        );
    }

    #[test]
    fn xr_grab_release_scale_commit_entries_skip_unchanged() {
        assert!(xr_grab_release_scale_commit_entries([1.0; 3], [1.0; 3]).is_empty());
        let entries = xr_grab_release_scale_commit_entries([1.0, 1.0, 1.0], [2.0, 2.0, 2.0]);
        assert_eq!(entries.len(), 3);
        assert!(xr_grab_release_scale_command(&sample_grab(7)).is_none());
        let mut held = sample_grab(7);
        held.current_scale = [2.0, 2.0, 2.0];
        let cmd = xr_grab_release_scale_command(&held).expect("scale dirty");
        match cmd {
            SpatialLensCommand::CommitGizmoEntries(entries) => {
                assert_eq!(entries.len(), 1);
                assert!(entries[0].scale_dirty);
                assert!(!entries[0].pos_dirty);
                assert!(!entries[0].rot_dirty);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn grip_hysteresis_threshold_and_non_finite_fail_closed() {
        assert!(!update_grip_hysteresis(false, 0.0));
        assert!(!update_grip_hysteresis(false, GRAB_PRESS_THRESHOLD - 0.01));
        assert!(update_grip_hysteresis(false, GRAB_PRESS_THRESHOLD));
        // Once held, stays held down to GRAB_RELEASE_THRESHOLD (hysteresis band).
        assert!(update_grip_hysteresis(true, 0.35));
        assert!(update_grip_hysteresis(true, GRAB_RELEASE_THRESHOLD));
        assert!(!update_grip_hysteresis(true, GRAB_RELEASE_THRESHOLD - 0.01));
        // Non-finite analog inputs fail closed.
        assert!(!update_grip_hysteresis(false, f32::NAN));
        assert!(!update_grip_hysteresis(true, f32::NAN));
        assert!(!update_grip_hysteresis(true, f32::INFINITY));
    }

    #[test]
    fn grab_squeeze_threshold_starts_and_releases_hold() {
        let mut core = core_for_logic_tests();
        core.apply_grab_hold([0.0, 0.0], [None, Some(sample_grab(7))], GrabGate::Active);
        assert!(core.held_grab().is_none());
        core.apply_grab_hold([0.0, 0.8], [None, Some(sample_grab(7))], GrabGate::Active);
        assert_eq!(core.held_grab(), Some(7));
        assert_eq!(core.held_grab_hand(), Some(HandSide::Right));
        // While held, a different hover hit does not steal or reset the held grab.
        core.apply_grab_hold([0.0, 0.4], [None, Some(sample_grab(9))], GrabGate::Active);
        assert_eq!(core.held_grab(), Some(7));
        // Dropping below release threshold immediately releases without opening Dash.
        core.apply_grab_hold([0.0, 0.2], [None, Some(sample_grab(7))], GrabGate::Active);
        assert!(core.held_grab().is_none());
    }

    #[test]
    fn grab_requires_rising_edge_and_does_not_auto_grab_on_sweep_or_dash_close() {
        let mut core = core_for_logic_tests();
        // Holding grip in empty space, then sweeping laser onto a box must NOT auto-grab.
        core.apply_grab_hold([0.0, 0.9], [None, None], GrabGate::Active);
        assert!(core.held_grab().is_none());
        core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(5))], GrabGate::Active);
        assert!(core.held_grab().is_none());
        // Release and press again while aimed at the box → rising edge grabs.
        core.apply_grab_hold([0.0, 0.0], [None, Some(sample_grab(5))], GrabGate::Active);
        core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(5))], GrabGate::Active);
        assert_eq!(core.held_grab(), Some(5));

        // Open Dash while still holding grip → releases grab and tracks grip_held = true.
        core.apply_grab_hold([0.0, 0.9], [None, None], GrabGate::Blocked);
        assert!(core.held_grab().is_none());
        // Close Dash while grip is still held → must NOT re-grab on next active frame.
        core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(5))], GrabGate::Active);
        assert!(core.held_grab().is_none());
    }

    #[test]
    fn grab_releases_on_owning_hand_only_and_supports_left_hand() {
        let mut core = core_for_logic_tests();
        // Grab with Right hand while Left grip is already held.
        core.apply_grab_hold([0.9, 0.0], [None, Some(sample_grab(7))], GrabGate::Active);
        core.apply_grab_hold([0.9, 0.9], [None, Some(sample_grab(7))], GrabGate::Active);
        assert_eq!(core.held_grab(), Some(7));
        assert_eq!(core.held_grab_hand(), Some(HandSide::Right));
        // Releasing Right hand immediately drops the grab even though Left grip stays held.
        core.apply_grab_hold([0.9, 0.0], [None, Some(sample_grab(7))], GrabGate::Active);
        assert!(core.held_grab().is_none());

        // Left hand can independently grab and release its own target.
        let left_hit = sample_grab_for_hand(12, HandSide::Left);
        core.apply_grab_hold([0.0, 0.0], [Some(left_hit), None], GrabGate::Active);
        core.apply_grab_hold([0.8, 0.0], [Some(left_hit), None], GrabGate::Active);
        assert_eq!(core.held_grab(), Some(12));
        assert_eq!(core.held_grab_hand(), Some(HandSide::Left));
        core.apply_grab_hold([0.1, 0.9], [Some(left_hit), None], GrabGate::Active);
        assert!(core.held_grab().is_none());
    }

    #[test]
    fn grab_frozen_during_context_radial_then_releases_after_close_if_grip_dropped() {
        let mut core = core_for_logic_tests();
        core.apply_grab_hold([0.0, 0.8], [None, Some(sample_grab(15))], GrabGate::Active);
        assert_eq!(core.held_grab(), Some(15));
        // Context Radial opens and user releases grip while choosing Save → stays frozen.
        core.apply_grab_hold([0.0, 0.0], [None, None], GrabGate::Frozen);
        assert_eq!(core.held_grab(), Some(15));
        // Context Radial closes while grip remains released → drops immediately on Active.
        core.apply_grab_hold([0.0, 0.0], [None, Some(sample_grab(15))], GrabGate::Active);
        assert!(core.held_grab().is_none());
    }

    #[test]
    fn grab_blocked_when_dash_open_path() {
        let mut core = core_for_logic_tests();
        core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(3))], GrabGate::Blocked);
        assert!(core.held_grab().is_none());
    }

    #[test]
    fn sample_trigger_and_select_never_set_move_intent_grab_bit() {
        let mut core = core_for_logic_tests();
        let right_pose = Some((Vec3::new(0.2, 1.0, 0.0), Quat::IDENTITY));
        let hits = [None, Some(sample_grab(7))];

        // Pulling both triggers and pressing Select must NEVER start a world Grab.
        let trigger_only = XrInputSample {
            select: true,
            trigger: [1.0, 1.0],
            grab: [0.0, 0.0],
            aim: [None, right_pose],
            ..Default::default()
        };
        core.apply_grab_from_sample(&trigger_only, hits, false);
        let held_intent = resolve_held_grab_world_aim(
            &mut core.held_grab,
            false,
            None,
            right_pose,
            Mat4::IDENTITY,
        );
        let mut intent = MoveIntent::default();
        write_grab_intent(&mut intent, held_intent);
        assert_eq!(intent.buttons & input_buttons::GRAB, 0);
        assert_eq!(intent.grab_entity_id, 0);

        // Rising edge on right controller grip starts Grab and sets GRAB intent bit.
        let grip_press = XrInputSample {
            grab: [0.0, 0.85],
            aim: [None, right_pose],
            ..Default::default()
        };
        core.apply_grab_from_sample(&grip_press, hits, false);
        let held_intent = resolve_held_grab_world_aim(
            &mut core.held_grab,
            false,
            None,
            right_pose,
            Mat4::IDENTITY,
        );
        write_grab_intent(&mut intent, held_intent);
        assert_ne!(intent.buttons & input_buttons::GRAB, 0);
        assert_eq!(intent.grab_entity_id, 7);

        // Releasing right grip clears GRAB intent immediately without opening Dash.
        let grip_release = XrInputSample {
            select: true,
            trigger: [1.0, 1.0],
            grab: [0.0, 0.1],
            aim: [None, right_pose],
            ..Default::default()
        };
        core.apply_grab_from_sample(&grip_release, hits, false);
        let held_intent = resolve_held_grab_world_aim(
            &mut core.held_grab,
            false,
            None,
            right_pose,
            Mat4::IDENTITY,
        );
        write_grab_intent(&mut intent, held_intent);
        assert_eq!(intent.buttons & input_buttons::GRAB, 0);
        assert_eq!(intent.grab_entity_id, 0);
    }

    #[test]
    fn hotswitch_resume_syncs_held_grip_without_false_rising_edge() {
        let mut core = core_for_logic_tests();
        let hits = [None, Some(sample_grab(21))];
        // Simulate hotswitch yield reset followed by resume while user already squeezes grip.
        core.grip_held = [false; 2];
        let squeezing = XrInputSample {
            grab: [0.0, 0.9],
            ..Default::default()
        };
        // First rendered frame on resume (`resuming_from_yield = true`) syncs grip_held only.
        core.apply_grab_from_sample(&squeezing, hits, true);
        assert!(core.held_grab().is_none());
        // Second frame still holding grip must NOT fire a false rising edge.
        core.apply_grab_from_sample(&squeezing, hits, false);
        assert!(core.held_grab().is_none());
        // Release then squeeze again → deliberate rising edge grabs.
        core.apply_grab_from_sample(&XrInputSample::default(), hits, false);
        core.apply_grab_from_sample(&squeezing, hits, false);
        assert_eq!(core.held_grab(), Some(21));
    }

    #[test]
    fn dash_open_left_trigger_unifies_laser_hand_and_aim_pose() {
        let left_pose = Some((Vec3::new(-0.3, 1.1, 0.0), Quat::from_rotation_y(0.4)));
        let right_pose = Some((Vec3::new(0.3, 1.1, 0.0), Quat::from_rotation_y(-0.4)));
        let laser_hand =
            select_laser_hand(false, None, None, left_pose, right_pose, [0.8, 0.0], 0.1);
        assert_eq!(laser_hand, Some(HandSide::Left));
        assert_eq!(
            resolve_active_aim_pose(laser_hand, left_pose, right_pose),
            left_pose
        );
    }

    #[test]
    fn stick_y_pulls_closer_and_pushes_farther_across_long_range() {
        let mut held = sample_grab(99);
        held.distance = 1000.0;
        // Pull toward user (negative Y) brings distant object closer.
        apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, -1.0), 0.1);
        assert!(held.distance < 1000.0, "dist={}", held.distance);
        let after_pull = held.distance;
        // Push away (positive Y) moves it back out symmetrically.
        apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, 1.0), 0.1);
        assert!(
            (held.distance - 1000.0).abs() < 1e-3,
            "expected symmetric return to 1000, got {} (after_pull={after_pull})",
            held.distance
        );
        // Deadzone and non-finite inputs leave distance unchanged.
        apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, 0.1), 0.1);
        assert!((held.distance - 1000.0).abs() < 1e-3);
        apply_stick_grab_manipulate(&mut held, Vec2::new(f32::NAN, f32::INFINITY), 0.1);
        assert!((held.distance - 1000.0).abs() < 1e-3);
        // Clamps to MIN_GRAB_DISTANCE and MAX_HIT_DISTANCE.
        held.distance = MIN_GRAB_DISTANCE;
        apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, -1.0), 0.1);
        assert!((held.distance - MIN_GRAB_DISTANCE).abs() < 1e-5);
        held.distance = MAX_HIT_DISTANCE;
        apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, 1.0), 0.1);
        assert!((held.distance - MAX_HIT_DISTANCE).abs() < 1e-3);
    }

    #[test]
    fn stick_x_rotates_held_object_right_and_left() {
        let mut held = sample_grab(88);
        // Front face (+Z toward viewer): right stick (+X) rotates front face toward +X (right).
        apply_stick_grab_manipulate(&mut held, Vec2::new(1.0, 0.0), 0.1);
        let front_right = held.world_rot * Vec3::Z;
        assert!(front_right.x > 0.1, "front_right={front_right:?}");

        // Equal left stick (-X) returns front face back to +Z.
        apply_stick_grab_manipulate(&mut held, Vec2::new(-1.0, 0.0), 0.1);
        let front_back = held.world_rot * Vec3::Z;
        assert!(front_back.x.abs() < 1e-4 && front_back.z > 0.99);

        // Further left stick rotates front face toward -X (left).
        apply_stick_grab_manipulate(&mut held, Vec2::new(-1.0, 0.0), 0.1);
        let front_left = held.world_rot * Vec3::Z;
        assert!(front_left.x < -0.1, "front_left={front_left:?}");
    }

    #[test]
    fn mask_locomotion_sticks_suppresses_only_owning_hand_while_grabbing() {
        let sticks = [Vec2::new(0.5, 0.8), Vec2::new(-0.7, 0.9)];
        let right_masked = mask_locomotion_sticks(sticks, Some(HandSide::Right), false);
        assert_eq!(right_masked[0], sticks[0]);
        assert_eq!(right_masked[1], Vec2::ZERO);

        let left_masked = mask_locomotion_sticks(sticks, Some(HandSide::Left), false);
        assert_eq!(left_masked[0], Vec2::ZERO);
        assert_eq!(left_masked[1], sticks[1]);

        // While Context Radial is open, grab manipulation is frozen so locomotion keeps sticks.
        assert_eq!(
            mask_locomotion_sticks(sticks, Some(HandSide::Right), true),
            sticks
        );
    }

    #[test]
    fn grab_tip_world_aim_moves_with_wrist_rotation() {
        let origin = Vec3::new(0.0, 1.2, 0.0);
        let forward = Ray {
            origin,
            dir: Vec3::NEG_Z,
        };
        let rotated = Ray {
            origin,
            dir: Vec3::new(1.0, 0.0, -1.0).normalize(),
        };
        let tip_a = point_along_ray_clamped(forward, 3.0);
        let tip_b = point_along_ray_clamped(rotated, 3.0);
        assert!((tip_a - Vec3::new(0.0, 1.2, -3.0)).length() < 1e-5);
        assert!(tip_b.x > 2.0, "tip_b={tip_b:?}");
        assert!(((tip_b - origin).length() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn grab_anchor_locks_laser_tip_to_moved_box_pose() {
        let initial_pose = EntityPose {
            x: 0.0,
            y: 1.0,
            z: -2.0,
            ..EntityPose::default()
        };
        let world_ray = Ray {
            origin: Vec3::new(0.0, 1.0, 0.0),
            dir: Vec3::NEG_Z,
        };
        let hit = BoxHit {
            entity_id: 11,
            t: 1.75,
        };
        let held = build_held_grab_state(hit, HandSide::Right, world_ray, Some(initial_pose));
        assert!((held.distance - 1.75).abs() < 1e-5);
        assert!((held.local_anchor - Vec3::new(0.0, 0.0, 0.25)).length() < 1e-5);

        // Box lags behind after wrist swings right and scales up 2x; locked tip stays on box face.
        let moved_pose = EntityPose {
            x: 0.8,
            y: 1.0,
            z: -1.9,
            sx: 2.0,
            sy: 2.0,
            sz: 2.0,
            ..initial_pose
        };
        let floor_model = Mat4::from_translation(Vec3::new(0.0, 0.0, 1.0));
        let fallback_ray = Ray {
            origin: Vec3::new(0.0, 1.0, 1.0),
            dir: Vec3::X,
        };
        let locked_stage = grab_anchor_stage_pos(held, Some(moved_pose), floor_model, fallback_ray);
        let expected_stage = floor_model.transform_point3(Vec3::new(0.8, 1.0, -1.4));
        assert!(
            (locked_stage - expected_stage).length() < 1e-5,
            "locked={locked_stage:?} expected={expected_stage:?}"
        );
    }

    #[test]
    fn held_grab_freezes_aim_during_context_radial_and_releases_on_owning_hand_loss() {
        let mut held = Some(sample_grab(42));
        let left_pose = Some((Vec3::new(-0.3, 1.0, 0.0), Quat::from_rotation_y(0.7)));
        let right_swung = Some((Vec3::new(0.3, 1.0, 0.0), Quat::from_rotation_y(-0.9)));

        // While Context Radial is open, swinging the wrist must NOT move the held aim target.
        let frozen =
            resolve_held_grab_world_aim(&mut held, true, left_pose, right_swung, Mat4::IDENTITY);
        assert_eq!(
            frozen,
            Some((42, Vec3::new(0.0, 1.0, -2.0), Quat::IDENTITY))
        );
        assert!(held.is_some());

        // Outside Context Radial, losing the owning hand (Right) clears held_grab instead of
        // jumping to the Left hand or desyncing from host.
        let lost = resolve_held_grab_world_aim(&mut held, false, left_pose, None, Mat4::IDENTITY);
        assert_eq!(lost, None);
        assert!(held.is_none());
    }

    #[test]
    fn select_laser_hand_prefers_context_owner_then_held_hand_then_trigger_then_right() {
        let p = Some((Vec3::ZERO, Quat::IDENTITY));
        assert_eq!(
            select_laser_hand(false, None, None, p, p, [0.0, 0.0], 0.1),
            Some(HandSide::Right)
        );
        assert_eq!(
            select_laser_hand(false, None, None, p, None, [0.0, 0.0], 0.1),
            Some(HandSide::Left)
        );
        // Pulling only the Left trigger switches the active laser to Left even when Right is tracked.
        assert_eq!(
            select_laser_hand(false, None, None, p, p, [0.5, 0.0], 0.1),
            Some(HandSide::Left)
        );
        // Pulling Left trigger also selects Left in always-on laser mode (trigger_min = 0.0).
        assert_eq!(
            select_laser_hand(false, None, None, p, p, [0.5, 0.0], 0.0),
            Some(HandSide::Left)
        );
        // Left-hand grab stays locked to Left even when Right is tracked and pulling trigger.
        assert_eq!(
            select_laser_hand(false, None, Some(HandSide::Left), p, p, [0.0, 1.0], 0.1),
            Some(HandSide::Left)
        );
        // Right-hand grab does not jump to Left when Right tracking drops.
        assert_eq!(
            select_laser_hand(false, None, Some(HandSide::Right), p, None, [1.0, 0.0], 0.1),
            None
        );
        assert_eq!(
            select_laser_hand(
                true,
                Some(HandSide::Left),
                Some(HandSide::Right),
                p,
                p,
                [0.0, 1.0],
                0.1,
            ),
            Some(HandSide::Left)
        );
        assert_eq!(
            select_laser_hand(true, Some(HandSide::Left), None, None, p, [0.0, 1.0], 0.1),
            None
        );
    }

    #[test]
    fn xr_laser_draw_hands_shows_both_when_both_triggers_and_keeps_grab_hand() {
        let cfg = InteractionLaserConfig {
            laser_show_primary_min: 0.1,
            ..InteractionLaserConfig::default()
        };
        let base = XrLaserDrawHandsInput {
            context_open: false,
            context_owner: None,
            held_hand: None,
            lens_active: false,
            primary_hand: None,
            smooth_left: true,
            smooth_right: true,
            trigger: [0.0, 0.0],
            cfg: &cfg,
        };
        // Idle: no beams.
        assert_eq!(xr_laser_draw_hands(base), [None, None]);
        // Both triggers: both beams (draw is not right-exclusive).
        assert_eq!(
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                trigger: [0.5, 0.5],
                ..base
            }),
            [Some(HandSide::Left), Some(HandSide::Right)]
        );
        // Left grab without triggers: only Left.
        assert_eq!(
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                held_hand: Some(HandSide::Left),
                primary_hand: Some(HandSide::Left),
                ..base
            }),
            [Some(HandSide::Left), None]
        );
        // Left grab + Right trigger: both (Grab UX + opposite aim laser).
        assert_eq!(
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                held_hand: Some(HandSide::Left),
                primary_hand: Some(HandSide::Left),
                trigger: [0.0, 0.8],
                ..base
            }),
            [Some(HandSide::Left), Some(HandSide::Right)]
        );
        // Context: owner only even if both triggers.
        assert_eq!(
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                context_open: true,
                context_owner: Some(HandSide::Right),
                trigger: [1.0, 1.0],
                ..base
            }),
            [None, Some(HandSide::Right)]
        );
    }

    #[test]
    fn empty_should_render_advances_laser_streak() {
        let mut core = core_for_logic_tests();
        assert_eq!(core.laser.empty_streak(), 0);
        for _ in 0..LASER_EMPTY_SNAP_FRAMES {
            core.laser.note_empty_frame();
        }
        // After threshold, had-tracking cleared; streak kept counting.
        assert!(core.laser.empty_streak() >= LASER_EMPTY_SNAP_FRAMES);
        core.laser.note_rendered_frame();
        assert_eq!(core.laser.empty_streak(), 0);
    }

    #[test]
    fn locomotion_suppresses_when_dash_open() {
        let mut core = core_for_logic_tests();
        core.ui.state.open = true;
        let mut intent = MoveIntent::default();
        let input = XrInputSample {
            stick: [Vec2::new(0.0, 1.0), Vec2::ZERO],
            aim: [
                Some((Vec3::ZERO, Quat::IDENTITY)),
                Some((Vec3::ZERO, Quat::IDENTITY)),
            ],
            ..Default::default()
        };
        // Inline the dash-open branch of apply_locomotion without SharedState.
        intent.suppress = core.ui.state.open;
        if !core.ui.state.open {
            let stage_move = intent_from_sticks(
                Quat::IDENTITY,
                (input.stick[0].x, input.stick[0].y),
                Quat::IDENTITY,
                (input.stick[1].x, input.stick[1].y),
                core.ui.state.max_speed,
                DEFAULT_MOVE_SPEED,
                STICK_DEADZONE,
            );
            let v = stage_move_to_world(stage_move, core.view_yaw, 1.0);
            intent.move_x = v.x;
            intent.move_y = v.y;
            intent.move_z = v.z;
        }
        assert!(intent.suppress);
        assert_eq!(intent.move_x, 0.0);
        assert_eq!(intent.move_z, 0.0);
    }

    #[test]
    fn locomotion_applies_stick_when_dash_closed() {
        let mut core = core_for_logic_tests();
        core.ui.state.open = false;
        let input = XrInputSample {
            stick: [Vec2::new(0.0, 1.0), Vec2::ZERO],
            aim: [
                Some((Vec3::ZERO, Quat::IDENTITY)),
                Some((Vec3::ZERO, Quat::IDENTITY)),
            ],
            ..Default::default()
        };
        let stage_move = intent_from_sticks(
            Quat::IDENTITY,
            (input.stick[0].x, input.stick[0].y),
            Quat::IDENTITY,
            (input.stick[1].x, input.stick[1].y),
            core.ui.state.max_speed,
            DEFAULT_MOVE_SPEED,
            STICK_DEADZONE,
        );
        let v = stage_move_to_world(stage_move, core.view_yaw, 1.0);
        assert!(
            v.length_squared() > 0.0,
            "forward stick should produce non-zero stage move"
        );
    }

    #[test]
    fn grab_begin_and_locomotion_same_frame_masks_grabbing_hand() {
        let mut core = core_for_logic_tests();
        core.ui.state.open = false;
        let initial_yaw = core.view_yaw;
        let candidate = HeldGrabState {
            entity_id: 10,
            hand: HandSide::Right,
            distance: 4.0,
            local_anchor: Vec3::ZERO,
            world_rot: Quat::IDENTITY,
            last_world_aim: Vec3::new(0.0, 1.0, -4.0),
            start_xyz: [0.0, 1.0, -4.0],
            start_scale: [1.0, 1.0, 1.0],
            current_scale: [1.0, 1.0, 1.0],
            bimanual_start_dist: None,
            bimanual_base_scale: [1.0, 1.0, 1.0],
            bimanual_latched: false,
        };
        let input = XrInputSample {
            grab: [0.0, 1.0],
            stick: [Vec2::ZERO, Vec2::new(1.0, 1.0)],
            aim: [
                Some((Vec3::ZERO, Quat::IDENTITY)),
                Some((Vec3::ZERO, Quat::IDENTITY)),
            ],
            ..Default::default()
        };
        // Mirrors XrFrameCore::step order: grab state resolves before apply_locomotion.
        core.apply_grab_from_sample(&input, [None, Some(candidate)], false);
        assert!(core.held_grab.is_some());
        let intent = core.compute_locomotion_intent(&input, 1.0 / 60.0, 1.0);

        assert_eq!(
            core.view_yaw, initial_yaw,
            "right-hand stick must not turn camera on the same frame right-hand Grab starts"
        );
        assert_eq!(intent.move_x, 0.0);
        assert_eq!(intent.move_y, 0.0);
        assert_eq!(intent.move_z, 0.0);
    }

    #[test]
    fn sample_default_is_copy_reusable() {
        let mut a = XrInputSample::default();
        a.menu = true;
        let b = a;
        assert!(b.menu);
        assert!(a.vr_active);
        assert!(a.should_render);
    }

    /// Aim orientation from `origin` toward canvas pixel `(px, py)` on a panel `header`.
    fn aim_at_panel_uv(origin: Vec3, header: &GpuPanelHeader, px: f32, py: f32) -> (Vec3, Quat) {
        let target = canvas_uv_to_world_pos(header, px, py, 0.0);
        let dir = (target - origin).normalize();
        let orient = Quat::from_rotation_arc(Vec3::NEG_Z, dir);
        (origin, orient)
    }

    /// Find any widget rect on the current Dash canvas by scanning `hit_test_with_rect`.
    fn find_dash_widget_rect(ui: &SystemUi, target: WidgetId) -> [f32; 4] {
        let (chrome, page, popup) = ui.dash_pack_ref();
        for layout in [Some(chrome), page, popup].into_iter().flatten() {
            if let Some(hit) = layout.hits.iter().rev().find(|h| h.widget == target) {
                return hit.rect;
            }
        }
        panic!("widget {target:?} not found on current Dash layout");
    }

    #[test]
    fn xr_dash_stickiness_holds_hover_bends_tip_and_clicks_button() {
        let mut core = core_for_logic_tests();
        core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        core.ui.state.open = true;
        core.ui.state.connection.shell = crate::system_ui::OnboardingShell::MainHub;
        core.ui.state.connection.home_logged_in_as = Some("tester".into());
        core.ui.rebuild();
        core.ui.prepare_dash_frame();

        let rect = find_dash_widget_rect(&core.ui, WidgetId::TabSettings);
        let cx = rect[0] + rect[2] * 0.5;
        let cy = rect[1] + rect[3] * 0.5;
        let header = dash_hit_header(
            Vec3::ZERO,
            Quat::IDENTITY,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            QUAD_DISTANCE,
        );
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };

        // Frame 1: aim directly at the Settings tab center to acquire sticky target.
        let aim_center = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy);
        let (_click1, _tip1, cursor1) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_center),
            Some(HandSide::Right),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));
        assert_eq!(cursor1, LaserCursorKind::Interaction);

        // Frame 2: drift 10px past the button's left edge (inside 24px stickiness margin) while hovering.
        let drifted_px = (rect[0] - 10.0).max(1.0);
        let aim_drift = aim_at_panel_uv(Vec3::ZERO, &header, drifted_px, cy);
        let raw_hit =
            crate::spatial_lens::ray_dash_canvas_uv(pose_to_ray(aim_drift.0, aim_drift.1), &header)
                .expect("raw drift hit");
        let raw_tip = canvas_uv_to_world_pos(&header, raw_hit.1, raw_hit.2, LASER_TIP_GAP);
        let (_click2, tip2, cursor2) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_drift),
            Some(HandSide::Right),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));
        assert_eq!(cursor2, LaserCursorKind::Interaction);
        // Visual Bezier tip must be pulled back toward the button (+X) relative to raw drift.
        let sticky_tip = tip2.expect("dash tip");
        assert!(
            sticky_tip.x > raw_tip.x + 1e-4,
            "sticky_tip={sticky_tip:?} raw_tip={raw_tip:?}"
        );

        // Frame 3: click while still held by stickiness -> activates the Settings tab.
        let (click3, _tip3, _cursor3) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_drift),
            Some(HandSide::Right),
            [0.0, 0.8],
            false,
            true,
            &cfg,
            1.0 / 60.0,
        );
        let Some(DashClickTarget::Dash(click_x, click_y)) = click3 else {
            panic!("expected DashClickTarget::Dash, got {click3:?}");
        };
        let _ = core.ui.on_click(click_x, click_y);
        assert_eq!(core.ui.state.tab, crate::system_ui::DashTab::Settings);
    }

    #[test]
    fn xr_dash_press_lock_prevents_click_slip_on_trigger_pull() {
        let mut core = core_for_logic_tests();
        core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        core.ui.state.open = true;
        core.ui.state.connection.shell = crate::system_ui::OnboardingShell::MainHub;
        core.ui.state.connection.home_logged_in_as = Some("tester".into());
        core.ui.rebuild();
        core.ui.prepare_dash_frame();

        let rect = find_dash_widget_rect(&core.ui, WidgetId::TabSettings);
        let cx = rect[0] + rect[2] * 0.5;
        let cy = rect[1] + rect[3] * 0.5;
        let header = dash_hit_header(
            Vec3::ZERO,
            Quat::IDENTITY,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            QUAD_DISTANCE,
        );
        let cfg = InteractionLaserConfig::default();

        // Frame 1: hover button with trigger released.
        let aim_center = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy);
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_center),
            Some(HandSide::Right),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));

        // Frame 2: begin pulling trigger (0.0 -> 0.2) to engage 150ms press-lock.
        let (_click2, tip2, _cursor2) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_center),
            Some(HandSide::Right),
            [0.0, 0.2],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        let locked_tip = tip2.expect("locked tip");

        // Frame 3: muzzle jerks far off the button while trigger finishes pulling (0.2 -> 0.8).
        // Press-lock must keep both the visual Bezier tip and click target locked.
        let aim_slipped = aim_at_panel_uv(Vec3::ZERO, &header, 20.0, 20.0);
        let (click, tip3, _cursor) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_slipped),
            Some(HandSide::Right),
            [0.0, 0.8],
            false,
            true,
            &cfg,
            1.0 / 60.0,
        );
        let tip3 = tip3.expect("locked tip on pull");
        assert!(
            (tip3 - locked_tip).length() < 1e-4,
            "visual tip must stay locked during trigger pull: tip3={tip3:?} locked_tip={locked_tip:?}"
        );
        assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));
        let Some(DashClickTarget::Dash(click_x, click_y)) = click else {
            panic!("expected DashClickTarget::Dash, got {click:?}");
        };
        let _ = core.ui.on_click(click_x, click_y);
        assert_eq!(core.ui.state.tab, crate::system_ui::DashTab::Settings);
    }

    #[test]
    fn xr_context_radial_stickiness_and_press_lock_hold_save_item() {
        let mut core = core_for_logic_tests();
        core.context_radial.open = true;
        core.context_radial.owner = Some(HandSide::Right);
        core.context_radial
            .set_items(context_radial::build_items(Some(true)));

        let board_center = Vec3::new(0.0, 0.0, -1.2);
        let board_orient = Quat::IDENTITY;
        let (bw, bh) = context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
        let header = GpuPanelHeader {
            world_matrix: context_board_world_matrix(board_center, board_orient).to_cols_array_2d(),
            dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
            prim_start_index: 0,
            prim_count: 0,
            lod_level: 0,
            _pad: 0,
        };
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };

        // Frame 1: aim at Save item in the upper annulus.
        let item_px = UI_CANVAS_W as f32 * 0.5;
        let item_py = UI_CANVAS_H as f32 * 0.5 - 120.0;
        let (p1, o1) = aim_at_panel_uv(Vec3::ZERO, &header, item_px, item_py);
        let (tip1, leave1) = core.resolve_context_pointer_step(
            board_center,
            board_orient,
            p1,
            o1,
            Some(HandSide::Right),
            0.0,
            &cfg,
            1.0 / 60.0,
        );
        assert!(!leave1);
        assert!(tip1.is_some_and(|(_, hovered)| hovered));
        let _ = core.context_radial.tick_interaction();
        assert_eq!(core.context_radial.hover, Some(0));

        // Frame 2: begin trigger pull (press-lock engages without jumping across the ring).
        let (tip2, _) = core.resolve_context_pointer_step(
            board_center,
            board_orient,
            p1,
            o1,
            Some(HandSide::Right),
            0.2,
            &cfg,
            1.0 / 60.0,
        );
        let (vis2, _) = tip2.expect("press-lock tip");
        assert!(
            (vis2[1] - item_py).abs() < 5.0,
            "context press-lock tip must stay at aimed annulus point, got vis2={vis2:?} item_py={item_py}"
        );

        // Frame 3: slip aim into inner hub while completing trigger pull -> hover & tip stay locked.
        let (p3, o3) = aim_at_panel_uv(
            Vec3::ZERO,
            &header,
            UI_CANVAS_W as f32 * 0.5,
            UI_CANVAS_H as f32 * 0.5,
        );
        let (tip3, leave3) = core.resolve_context_pointer_step(
            board_center,
            board_orient,
            p3,
            o3,
            Some(HandSide::Right),
            0.8,
            &cfg,
            1.0 / 60.0,
        );
        assert!(!leave3);
        let (vis3, hovered3) = tip3.expect("locked tip");
        assert!(hovered3);
        assert!(
            (vis3[0] - vis2[0]).abs() < 1e-4 && (vis3[1] - vis2[1]).abs() < 1e-4,
            "tip must remain locked during trigger pull: vis3={vis3:?} vis2={vis2:?}"
        );
        core.context_radial.primary_down = true;
        assert_eq!(core.context_radial.tick_interaction(), ContextEvent::None);
        assert_eq!(core.context_radial.hover, Some(0));

        // Frame 4: release trigger while press-lock still holds -> Save fires despite slipped aim.
        let _ = core.resolve_context_pointer_step(
            board_center,
            board_orient,
            p3,
            o3,
            Some(HandSide::Right),
            0.0,
            &cfg,
            1.0 / 60.0,
        );
        core.context_radial.primary_down = false;
        assert_eq!(
            core.context_radial.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Save)
        );
    }

    #[test]
    fn xr_dash_cursor_kind_distinguishes_interaction_text_slider_and_default() {
        assert_eq!(
            WidgetId::TabSettings.cursor_kind(),
            LaserCursorKind::Interaction
        );
        assert_eq!(
            WidgetId::HomeFieldIdentifier.cursor_kind(),
            LaserCursorKind::Text
        );
        assert_eq!(
            WidgetId::SettingsScrollThumb.cursor_kind(),
            LaserCursorKind::Slider
        );
        assert_eq!(
            WidgetId::SettingsPlaceholder.cursor_kind(),
            LaserCursorKind::Default
        );
    }

    #[test]
    fn xr_context_radial_disabled_item_does_not_stick_or_show_interaction_cursor() {
        let mut core = core_for_logic_tests();
        core.context_radial.open = true;
        core.context_radial.owner = Some(HandSide::Right);
        core.context_radial
            .set_items(context_radial::build_items(Some(false)));

        let board_center = Vec3::new(0.0, 0.0, -1.2);
        let board_orient = Quat::IDENTITY;
        let (bw, bh) = context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
        let header = GpuPanelHeader {
            world_matrix: context_board_world_matrix(board_center, board_orient).to_cols_array_2d(),
            dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
            prim_start_index: 0,
            prim_count: 0,
            lod_level: 0,
            _pad: 0,
        };
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };
        let item_px = UI_CANVAS_W as f32 * 0.5;
        let item_py = UI_CANVAS_H as f32 * 0.5 - 120.0;
        let (p1, o1) = aim_at_panel_uv(Vec3::ZERO, &header, item_px, item_py);
        let (tip1, leave1) = core.resolve_context_pointer_step(
            board_center,
            board_orient,
            p1,
            o1,
            Some(HandSide::Right),
            0.0,
            &cfg,
            1.0 / 60.0,
        );
        assert!(!leave1);
        assert!(
            tip1.is_some_and(|(_, hovered)| !hovered),
            "disabled Save item must not acquire stickiness or Interaction cursor"
        );
    }

    #[test]
    fn xr_dash_non_interactive_blocker_never_steals_stickiness_from_foreground_button() {
        let mut core = core_for_logic_tests();
        core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        core.ui.state.open = true;
        core.ui.state.connection.shell = crate::system_ui::OnboardingShell::MainHub;
        core.ui.state.connection.home_logged_in_as = Some("tester".into());
        core.ui.state.mic_mode_menu_open = true;
        core.ui.rebuild();
        core.ui.prepare_dash_frame();

        let header = dash_hit_header(
            Vec3::ZERO,
            Quat::IDENTITY,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            QUAD_DISTANCE,
        );
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };

        // Frame 1: aim at full-canvas MicModeMenuDismiss background.
        let aim_bg = aim_at_panel_uv(Vec3::ZERO, &header, 40.0, 40.0);
        let (_c1, _t1, cursor1) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_bg),
            Some(HandSide::Right),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(cursor1, LaserCursorKind::Default);

        // Frame 2: move to foreground MicModeMute row -> must immediately acquire Interaction
        // without being trapped by the full-canvas dismiss sink.
        let mute_rect = find_dash_widget_rect(&core.ui, WidgetId::MicModeMute);
        let aim_mute = aim_at_panel_uv(
            Vec3::ZERO,
            &header,
            mute_rect[0] + mute_rect[2] * 0.5,
            mute_rect[1] + mute_rect[3] * 0.5,
        );
        let (_c2, _t2, cursor2) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_mute),
            Some(HandSide::Right),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(core.ui.state.hover, Some(WidgetId::MicModeMute));
        assert_eq!(cursor2, LaserCursorKind::Interaction);
    }

    #[test]
    fn xr_dash_scrollbar_drag_bypasses_stickiness_and_press_lock() {
        let mut core = core_for_logic_tests();
        core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        core.ui.state.open = true;
        core.ui.state.connection.shell = crate::system_ui::OnboardingShell::Dash;
        core.ui.state.connection.home_logged_in_as = Some("tester".into());
        core.ui.state.tab = crate::system_ui::DashTab::Settings;
        core.ui.state.settings_category = crate::system_ui::SettingsCategory::Laser;
        core.ui.rebuild();
        core.ui.prepare_dash_frame();

        let thumb_rect = find_dash_widget_rect(&core.ui, WidgetId::SettingsScrollThumb);
        let cx = thumb_rect[0] + thumb_rect[2] * 0.5;
        let cy = thumb_rect[1] + thumb_rect[3] * 0.5;
        let header = dash_hit_header(
            Vec3::ZERO,
            Quat::IDENTITY,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            QUAD_DISTANCE,
        );
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };

        // Frame 1: press on scrollbar thumb.
        let aim_start = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy);
        let (_c1, _t1, cursor1) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_start),
            Some(HandSide::Right),
            [0.0, 0.8],
            false,
            true,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(cursor1, LaserCursorKind::Slider);
        assert!(core.ui.state.settings_scroll_drag.is_some());
        let scroll_before = core.ui.state.settings_scroll;

        // Frame 2: drag down by 12px (within 24px stickiness margin) -> scroll offset must advance.
        let aim_drag = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy + 12.0);
        let (_c2, _t2, cursor2) = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_drag),
            Some(HandSide::Right),
            [0.0, 0.8],
            false,
            true,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(cursor2, LaserCursorKind::Slider);
        assert!(
            core.ui.state.settings_scroll > scroll_before,
            "scrollbar drag must not be clamped by stickiness/press-lock"
        );
    }

    #[test]
    fn xr_dash_trigger_sync_and_hand_switch_prevent_stale_press_lock() {
        let mut core = core_for_logic_tests();
        core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        core.ui.state.open = true;
        core.ui.state.connection.shell = crate::system_ui::OnboardingShell::Dash;
        core.ui.state.connection.home_logged_in_as = Some("tester".into());
        core.ui.state.tab = crate::system_ui::DashTab::Settings;
        core.ui.state.settings_category = crate::system_ui::SettingsCategory::Laser;
        core.ui.rebuild();
        core.ui.prepare_dash_frame();

        let btn_rect = find_dash_widget_rect(&core.ui, WidgetId::TabHome);
        let thumb_rect = find_dash_widget_rect(&core.ui, WidgetId::SettingsScrollThumb);
        let header = dash_hit_header(
            Vec3::ZERO,
            Quat::IDENTITY,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            QUAD_DISTANCE,
        );
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };

        // 1. Trigger already held off-board -> entering a button must NOT spuriously press-lock.
        let aim_miss = (
            Vec3::ZERO,
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        );
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_miss),
            Some(HandSide::Right),
            [0.0, 0.9],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        let aim_btn = aim_at_panel_uv(
            Vec3::ZERO,
            &header,
            btn_rect[0] + btn_rect[2] * 0.5,
            btn_rect[1] + btn_rect[3] * 0.5,
        );
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_btn),
            Some(HandSide::Right),
            [0.0, 0.9],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert!(
            !core.laser.is_ui_press_locked(HandSide::Right),
            "entering button with already-held trigger must not trigger press-lock"
        );

        // 2. Release trigger, then begin trigger pull on button -> press-lock engages and survives
        //    a brief slip onto an adjacent slider widget.
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_btn),
            Some(HandSide::Right),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_btn),
            Some(HandSide::Right),
            [0.0, 0.25],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert!(core.laser.is_ui_press_locked(HandSide::Right));

        let aim_thumb = aim_at_panel_uv(
            Vec3::ZERO,
            &header,
            thumb_rect[0] + thumb_rect[2] * 0.5,
            thumb_rect[1] + thumb_rect[3] * 0.5,
        );
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_thumb),
            Some(HandSide::Right),
            [0.0, 0.8],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(
            core.ui.state.hover,
            Some(WidgetId::TabHome),
            "active press-lock must not be cancelled when aim slips onto a slider"
        );

        // 3. Switching laser hand to Left clears stale stickiness/press-lock on Right.
        let _ = core.resolve_dash_pointer_step(
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(aim_btn),
            Some(HandSide::Left),
            [0.0, 0.0],
            false,
            false,
            &cfg,
            1.0 / 60.0,
        );
        assert!(
            !core.laser.is_ui_press_locked(HandSide::Right),
            "switching active hand must clear inactive hand stickiness/press-lock"
        );
    }

    #[test]
    fn apply_grab_hold_returns_released_state_on_normal_and_blocked_only() {
        let mut core = core_for_logic_tests();
        let active = select_grab_gate(false, false, false);
        let frozen = select_grab_gate(false, true, false);
        let blocked = select_grab_gate(true, false, false);

        assert!(core
            .apply_grab_hold([0.0, 1.0], [None, Some(sample_grab(7))], active)
            .is_none());
        assert!(core
            .apply_grab_hold([0.0, 0.0], [None, None], frozen)
            .is_none());
        assert_eq!(core.held_grab(), Some(7));

        let released = core.apply_grab_hold([0.0, 0.0], [None, None], active);
        assert_eq!(released.map(|r| r.entity_id), Some(7));
        assert!(core.held_grab().is_none());

        assert!(core
            .apply_grab_hold([0.0, 1.0], [None, Some(sample_grab(9))], active)
            .is_none());
        let blocked_release = core.apply_grab_hold([0.0, 1.0], [None, None], blocked);
        assert_eq!(blocked_release.map(|r| r.entity_id), Some(9));
        assert!(core.held_grab().is_none());
    }

    #[test]
    fn xr_lens_keyboard_routes_text_backspace_and_enter_into_shared_controller() {
        use crate::spatial_lens::frame_view::InspectorDraft;

        let mut core = core_for_logic_tests();
        core.lens.state.visible = true;
        core.lens.state.selected_entity_id = Some(42);
        core.lens.state.name_editing = true;
        assert!(core.lens.is_editing_name());

        core.apply_lens_keyboard_event(KeyboardEvent::Text("Box".to_string()));
        core.apply_lens_keyboard_event(KeyboardEvent::Text("1".to_string()));
        match &core.lens.state.draft {
            Some(InspectorDraft::Text {
                entity_id, text, ..
            }) => {
                assert_eq!(*entity_id, 42);
                assert_eq!(text, "Box1");
            }
            other => panic!("expected Text draft, got {other:?}"),
        }

        core.apply_lens_keyboard_event(KeyboardEvent::Backspace);
        match &core.lens.state.draft {
            Some(InspectorDraft::Text { text, .. }) => assert_eq!(text, "Box"),
            other => panic!("expected Text draft after backspace, got {other:?}"),
        }

        core.apply_lens_keyboard_event(KeyboardEvent::Enter);
        assert!(!core.lens.is_editing_name());
        assert!(core.lens.state.draft.is_none());
    }

    #[test]
    fn s14_xr_laser_ray_to_world_drives_gizmo_scrub_and_commit_converging_with_floor_model() {
        use crate::gizmo::{GizmoCommand, GizmoMode, GizmoSpace, GizmoTargetPose, SnapConfig};

        let mut core = core_for_logic_tests();
        core.lens.state.visible = true;
        // Stage-to-world transform: user stands at world (2.0, 0.0, 5.0) facing -Z.
        let floor_model = Mat4::from_translation(Vec3::new(-2.0, 0.0, -5.0));
        let target = GizmoTargetPose {
            entity_id: 21,
            pos: [2.0, 1.0, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        };
        let cam_world = floor_model
            .inverse()
            .transform_point3(Vec3::new(0.0, 1.0, 0.0));
        let t0_ms: u64 = 0;

        // Stage-space laser pointing at Gizmo +X arrow (world x=2.5, y=1.0, z=0.0 -> stage x=0.5, y=1.0, z=-5.0).
        let stage_ray_start = Ray {
            origin: Vec3::new(0.5, 1.0, 0.0),
            dir: Vec3::NEG_Z,
        };
        let world_ray_start = ray_to_world(stage_ray_start, floor_model);
        let _ = core.lens.gizmo.tick_pointer(
            &[target],
            GizmoMode::Translate,
            GizmoSpace::World,
            SnapConfig::default(),
            cam_world,
            Some((world_ray_start.origin, world_ray_start.dir)),
            true,
            false,
            false,
            t0_ms,
        );
        assert!(core.lens.gizmo.is_dragging());

        // Move XR laser +0.75m along +X in stage space.
        let stage_ray_drag = Ray {
            origin: Vec3::new(1.25, 1.0, 0.0),
            dir: Vec3::NEG_Z,
        };
        let world_ray_drag = ray_to_world(stage_ray_drag, floor_model);
        let scrub_cmds = core.lens.gizmo.tick_pointer(
            &[target],
            GizmoMode::Translate,
            GizmoSpace::World,
            SnapConfig::default(),
            cam_world,
            Some((world_ray_drag.origin, world_ray_drag.dir)),
            true,
            false,
            false,
            t0_ms + 50,
        );
        assert_eq!(scrub_cmds.len(), 1);
        assert!(matches!(
            &scrub_cmds[0],
            GizmoCommand::VolatileScrub { entity_id: 21, pos, .. } if (pos[0] - 2.75).abs() < 1e-4
        ));

        let mesh = core.lens.gizmo.build_mesh(
            &[target],
            GizmoMode::Translate,
            GizmoSpace::World,
            cam_world,
        );
        assert!(mesh.is_some());

        // Release XR trigger -> Commit with converged world X = 2.75.
        let rel_cmds = core.lens.gizmo.tick_pointer(
            &[target],
            GizmoMode::Translate,
            GizmoSpace::World,
            SnapConfig::default(),
            cam_world,
            Some((world_ray_drag.origin, world_ray_drag.dir)),
            false,
            false,
            false,
            t0_ms + 90,
        );
        assert_eq!(rel_cmds.len(), 1);
        match &rel_cmds[0] {
            GizmoCommand::Commit(entries) => {
                assert_eq!(entries.len(), 1);
                assert!((entries[0].after.pos[0] - 2.75).abs() < 1e-4);
            }
            other => panic!("expected Commit, got {other:?}"),
        }

        // Handoff frame (single-hand Grab released -> both_grips_for_two_hand = false, blocked = true)
        // must NOT swallow the rising edge for two-hand manipulation on the very next frame.
        let left_p = Some(Vec3::new(-0.3, 1.0, 0.0));
        let right_p = Some(Vec3::new(0.3, 1.0, 0.0));
        assert!(core
            .lens
            .gizmo
            .tick_two_hand(
                &[target],
                SnapConfig::default(),
                left_p,
                right_p,
                false, // withheld on grab_released_this_frame
                true,  // two_hand_blocked = true
                t0_ms + 120,
            )
            .is_empty());
        assert!(!core.lens.gizmo.is_dragging());
        assert!(core
            .lens
            .gizmo
            .tick_two_hand(
                &[target],
                SnapConfig::default(),
                left_p,
                right_p,
                true,  // next frame: clean rising edge while both grips remain held
                false, // two_hand_blocked = false
                t0_ms + 136,
            )
            .is_empty());
        assert!(core.lens.gizmo.is_dragging());
    }
}
