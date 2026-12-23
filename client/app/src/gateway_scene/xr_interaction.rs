//! OpenXR stage-space fixed framing and two-hand (Left / Right) ray interaction for the
//! client-local onboarding garden (`gateway_scene/`, s-995).
//!
//! Guarantees:
//! - Places the garden at a fixed OpenXR stage-space offset ([`XR_GARDEN_STAGE_OFFSET`])
//!   completely independent of head pose (zero head-locked background motion / VR sickness).
//! - Shares the exact same [`xr_garden_stage_transform`] between dual-eye stereo projection
//!   and 3D hand ray hit-testing so Left/Right eye visuals and Left/Right hand lasers align.
//! - Supports both hands equally for drag-to-pedestal placement, select-then-click pedestal
//!   placement, and reversible reset without ever invoking shared-world Grab paths.
//! - Blocks garden input whenever Dash, Virtual Keyboard, Candidates, Context Radial, Lens,
//!   modals, text inputs, or warnings are active/hit, and clears all held state on hotswitch
//!   yield/resume so zero stuck press or grab survives ownership transfer.
//!
//! Non-guarantees:
//! - Persisting or synchronizing garden state across rooms or peers.
//! - Automatic camera movement or head-following garden motion.

#![forbid(unsafe_code)]

use std::time::Instant;

use glam::{Mat4, Quat, Vec3};

use super::hit_test::{
    is_world_pos_over_pedestal, project_ray_to_crystal_plane_garden_space,
    ray_hit_crystal_garden_space, ray_hit_pedestal_garden_space, XR_GARDEN_MAX_RAY_DISTANCE,
};
use super::interaction::GardenInteractionState;
use super::scene::{CRYSTAL_DRAG_Y, CRYSTAL_IDLE_POS, PEDESTAL_POS};
use super::state::GardenTouchPhase;

/// Fixed OpenXR stage-space translation placing the near island, pedestal, and crystal
/// comfortably in front of and slightly below chest height (beyond the head-locked Dash quad
/// at ~1.35 m) without following head movement.
pub const XR_GARDEN_STAGE_OFFSET: Vec3 = Vec3::new(0.0, 0.40, -2.6);

/// Minimum crystal world-space travel (meters) before an XR press-move gesture counts as a drag.
const XR_DRAG_MOVE_THRESHOLD_M: f32 = 0.08;

/// Gap kept in front of a hit target for the XR laser tip (matches `surface::xr::input::LASER_TIP_GAP`).
const XR_GARDEN_TIP_GAP_M: f32 = 0.02;

/// Fixed stage-space model transform of the onboarding garden (head-pose independent).
#[inline]
pub fn xr_garden_stage_transform() -> Mat4 {
    Mat4::from_translation(XR_GARDEN_STAGE_OFFSET)
}

/// Convert a garden-space point to OpenXR stage space.
#[inline]
pub fn garden_point_to_stage(point: Vec3) -> Vec3 {
    point + XR_GARDEN_STAGE_OFFSET
}

/// Convert an OpenXR stage-space point to garden space.
#[inline]
pub fn stage_point_to_garden(point: Vec3) -> Vec3 {
    point - XR_GARDEN_STAGE_OFFSET
}

/// Compute the per-eye `view_proj` matrix for rendering the stage-fixed garden in stereo.
#[inline]
pub fn xr_garden_eye_view_proj(view_stage: Mat4, proj: Mat4) -> Mat4 {
    proj * view_stage * xr_garden_stage_transform()
}

/// Cursor feedback kind for an XR hand laser pointing at the onboarding garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum XrGardenCursorKind {
    #[default]
    None,
    Hover,
    Grab,
}

/// Per-hand stage-space input snapshot for one XR frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct XrGardenHandInput {
    /// Smoothed stage-space aim pose `(position, orientation)` for this hand.
    pub aim_pose: Option<(Vec3, Quat)>,
    /// True when this hand's primary trigger (or select) is currently pressed.
    pub trigger_down: bool,
    /// True when this hand's controller grip is currently pressed.
    pub grip_down: bool,
    /// True when this hand's ray is occluded/captured by Dash, Virtual Keyboard, or Candidates.
    pub blocked_by_ui: bool,
}

impl XrGardenHandInput {
    #[inline]
    pub const fn action_down(self) -> bool {
        self.trigger_down || self.grip_down
    }
}

/// Complete XR frame input for [`XrGardenInputController::step`].
#[derive(Clone, Copy, Debug)]
pub struct XrGardenStepInput {
    /// `[left, right]` hand snapshots.
    pub hands: [XrGardenHandInput; 2],
    /// True when lifecycle is `Active`, garden is visible, and no modal/warning/text/context/lens blocks it.
    pub gate_allows: bool,
    /// True on the first rendered frame after hotswitch resume from Desktop.
    pub resuming_from_yield: bool,
    /// Monotonic frame timestamp.
    pub now: Instant,
}

/// Per-hand laser feedback produced by [`XrGardenInputController::step`].
#[derive(Clone, Copy, Debug, Default)]
pub struct XrGardenHandFeedback {
    /// Stage-space laser tip position when hovering or dragging a garden target.
    pub tip_stage: Option<Vec3>,
    /// Cursor style for the XR laser tip.
    pub cursor: XrGardenCursorKind,
    /// True when this hand is actively dragging the crystal.
    pub active_drag: bool,
}

/// Result of stepping XR two-hand garden interaction for one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct XrGardenStepOutput {
    /// Per-hand laser feedback (`[left, right]`).
    pub hands: [XrGardenHandFeedback; 2],
    /// Hand currently dragging or actively hovering a garden target (`0 = Left, 1 = Right`).
    pub active_hand: Option<usize>,
    /// True when any garden crystal/pedestal interaction was active or consumed this frame
    /// (used to guarantee shared-world Grab never runs on garden interactions).
    pub consumed_any: bool,
    /// Per-hand flags indicating that hand consumed a garden action this frame (`[left, right]`).
    pub consumed_hands: [bool; 2],
}

/// Per-session XR two-hand input controller for [`GardenInteractionState`] (s-995).
#[derive(Clone, Debug, Default)]
pub struct XrGardenInputController {
    action_was_down: [bool; 2],
    dragging_hand: Option<usize>,
    drag_start_world: [f32; 3],
    drag_grab_offset: [f32; 2],
    drag_moved: bool,
    drag_origin_phase: GardenTouchPhase,
}

impl XrGardenInputController {
    /// Hand index currently holding/dragging the garden crystal (`0 = Left, 1 = Right`).
    #[inline]
    pub const fn dragging_hand(&self) -> Option<usize> {
        self.dragging_hand
    }

    /// Clear all held/edge input states and transient garden flags immediately (hotswitch yield,
    /// room entry, logout, or shutdown).
    pub fn clear_all_inputs(&mut self, garden: &mut GardenInteractionState) {
        self.action_was_down = [false; 2];
        self.clear_drag_state();
        garden.clear_transient();
    }

    /// Step two-hand XR ray interaction against `garden` for one rendered frame.
    pub fn step(
        &mut self,
        garden: &mut GardenInteractionState,
        input: XrGardenStepInput,
    ) -> XrGardenStepOutput {
        let down = [input.hands[0].action_down(), input.hands[1].action_down()];

        if !input.gate_allows || input.resuming_from_yield {
            // Sync previous button state on yield/resume so holding a button across hotswitch
            // never synthesizes a false rising edge when control returns.
            self.clear_drag_state();
            if garden.has_transient() {
                garden.clear_transient();
                garden.note_visual_change(input.now);
            }
            self.action_was_down = down;
            return XrGardenStepOutput::default();
        }

        let rising = [
            down[0] && !self.action_was_down[0],
            down[1] && !self.action_was_down[1],
        ];
        self.action_was_down = down;

        let mut out = XrGardenStepOutput::default();

        // 1. Continue or finish an active crystal drag owned by one hand.
        if let Some(hand_idx) = self.dragging_hand {
            let hand = input.hands[hand_idx];
            if hand.blocked_by_ui || hand.aim_pose.is_none() {
                self.cancel_drag(garden, input.now);
                return out;
            }
            let Some((ray_origin, ray_dir)) = hand_garden_ray(hand) else {
                self.cancel_drag(garden, input.now);
                return out;
            };

            if !down[hand_idx] {
                let ped_hit =
                    ray_hit_pedestal_garden_space(ray_origin, ray_dir, XR_GARDEN_MAX_RAY_DISTANCE)
                        .is_some();
                let over_ped = garden
                    .drag_world_pos
                    .is_some_and(is_world_pos_over_pedestal);
                let moved = self.drag_moved;
                let origin = self.drag_origin_phase;
                self.clear_drag_state();
                garden.clear_drag_fields();
                garden.pressed = false;
                garden.pedestal_hovered = false;

                if moved {
                    if ped_hit || over_ped {
                        garden.place_crystal_on_pedestal(input.now);
                    } else {
                        garden.phase = origin;
                        garden.note_visual_change(input.now);
                    }
                } else {
                    // Click-without-drag toggles Idle -> FirstScaffoldSpawned or back.
                    if origin == GardenTouchPhase::FirstScaffoldSpawned {
                        garden.phase = GardenTouchPhase::Idle;
                    }
                    garden.note_visual_change(input.now);
                }
                out.consumed_any = true;
                out.consumed_hands[hand_idx] = true;
                return out;
            }

            // Still holding: measure horizontal travel relative to the press-start ray projection
            // so holding steady over multiple frames stays a click-select (zero 4cm plane-height jump),
            // and snap directly above the pedestal if the ray hits the pedestal volume from any height.
            let prev_pos = garden.drag_world_pos;
            let prev_ped = garden.pedestal_hovered;
            let ped_hit =
                ray_hit_pedestal_garden_space(ray_origin, ray_dir, XR_GARDEN_MAX_RAY_DISTANCE)
                    .is_some();
            let projected = project_drag_point_garden_space(ray_origin, ray_dir);
            let dx = projected[0] - self.drag_start_world[0];
            let dz = projected[2] - self.drag_start_world[2];
            if ped_hit || dx * dx + dz * dz >= XR_DRAG_MOVE_THRESHOLD_M * XR_DRAG_MOVE_THRESHOLD_M {
                self.drag_moved = true;
                garden.drag_moved = true;
            }
            if ped_hit {
                garden.drag_world_pos = Some([PEDESTAL_POS[0], CRYSTAL_DRAG_Y, PEDESTAL_POS[2]]);
                garden.pedestal_hovered = true;
            } else if self.drag_moved {
                let world = clamp_crystal_xz([
                    projected[0] + self.drag_grab_offset[0],
                    CRYSTAL_DRAG_Y,
                    projected[2] + self.drag_grab_offset[1],
                ]);
                garden.drag_world_pos = Some(world);
                garden.pedestal_hovered = is_world_pos_over_pedestal(world);
            } else {
                garden.drag_world_pos = Some(CRYSTAL_IDLE_POS);
                garden.pedestal_hovered = false;
            }
            if garden.drag_world_pos != prev_pos || garden.pedestal_hovered != prev_ped {
                garden.note_visual_change(input.now);
            }
            let crystal_pos = garden.drag_world_pos.unwrap_or(CRYSTAL_IDLE_POS);
            out.hands[hand_idx] = XrGardenHandFeedback {
                tip_stage: Some(garden_point_to_stage(Vec3::from_array(crystal_pos))),
                cursor: XrGardenCursorKind::Grab,
                active_drag: true,
            };
            out.active_hand = Some(hand_idx);
            out.consumed_any = true;
            out.consumed_hands[hand_idx] = true;
            return out;
        }

        // 2. Evaluate hover & rising-edge clicks for both hands (Right and Left equally capable).
        let base_visual = garden.hit_test_visual_state();
        let mut any_crystal_hover = false;
        let mut any_pedestal_hover = false;
        let mut best_hover_hand: Option<usize> = None;

        // Check Right (1) then Left (0) for tie-breaking when both hands click on the exact same frame.
        for hand_idx in [1usize, 0usize] {
            let hand = input.hands[hand_idx];
            if hand.blocked_by_ui {
                continue;
            }
            let Some((ray_origin, ray_dir)) = hand_garden_ray(hand) else {
                continue;
            };
            let crystal_t = ray_hit_crystal_garden_space(
                ray_origin,
                ray_dir,
                XR_GARDEN_MAX_RAY_DISTANCE,
                base_visual,
            );
            let ped_t = if crystal_t.is_none()
                && garden.phase() == GardenTouchPhase::FirstScaffoldSpawned
            {
                ray_hit_pedestal_garden_space(ray_origin, ray_dir, XR_GARDEN_MAX_RAY_DISTANCE)
            } else {
                None
            };

            if let Some(t) = crystal_t {
                any_crystal_hover = true;
                best_hover_hand.get_or_insert(hand_idx);
                let tip_garden = ray_origin + ray_dir * (t - XR_GARDEN_TIP_GAP_M).max(0.01);
                out.hands[hand_idx] = XrGardenHandFeedback {
                    tip_stage: Some(garden_point_to_stage(tip_garden)),
                    cursor: XrGardenCursorKind::Grab,
                    active_drag: false,
                };
                if rising[hand_idx] && !out.consumed_any {
                    self.begin_hand_crystal_action(
                        hand_idx, ray_origin, ray_dir, garden, input.now,
                    );
                    out.hands[hand_idx].active_drag = self.dragging_hand == Some(hand_idx);
                    out.active_hand = Some(hand_idx);
                    out.consumed_any = true;
                    out.consumed_hands[hand_idx] = true;
                }
            } else if let Some(t) = ped_t {
                any_pedestal_hover = true;
                best_hover_hand.get_or_insert(hand_idx);
                let tip_garden = ray_origin + ray_dir * (t - XR_GARDEN_TIP_GAP_M).max(0.01);
                out.hands[hand_idx] = XrGardenHandFeedback {
                    tip_stage: Some(garden_point_to_stage(tip_garden)),
                    cursor: XrGardenCursorKind::Hover,
                    active_drag: false,
                };
                if rising[hand_idx] && !out.consumed_any {
                    garden.pressed = false;
                    garden.place_crystal_on_pedestal(input.now);
                    out.active_hand = Some(hand_idx);
                    out.consumed_any = true;
                    out.consumed_hands[hand_idx] = true;
                }
            }
        }

        if !out.consumed_any {
            let prev_h = garden.hovered;
            let prev_p = garden.pedestal_hovered;
            let prev_pr = garden.pressed;
            garden.hovered = any_crystal_hover;
            garden.pedestal_hovered = any_pedestal_hover;
            if !any_crystal_hover {
                garden.pressed = false;
            }
            if garden.hovered != prev_h
                || garden.pedestal_hovered != prev_p
                || garden.pressed != prev_pr
            {
                garden.note_visual_change(input.now);
            }
            out.active_hand = best_hover_hand;
        }

        out
    }

    fn begin_hand_crystal_action(
        &mut self,
        hand_idx: usize,
        ray_origin: Vec3,
        ray_dir: Vec3,
        garden: &mut GardenInteractionState,
        now: Instant,
    ) {
        garden.hovered = true;
        garden.pressed = true;
        let anchor = project_drag_point_garden_space(ray_origin, ray_dir);
        let grab_offset = [
            CRYSTAL_IDLE_POS[0] - anchor[0],
            CRYSTAL_IDLE_POS[2] - anchor[2],
        ];
        match garden.phase() {
            GardenTouchPhase::Idle => {
                self.dragging_hand = Some(hand_idx);
                self.drag_start_world = anchor;
                self.drag_grab_offset = grab_offset;
                self.drag_moved = false;
                self.drag_origin_phase = GardenTouchPhase::Idle;
                garden.dragging = true;
                garden.drag_moved = false;
                garden.drag_origin_phase = GardenTouchPhase::Idle;
                garden.drag_world_pos = Some(CRYSTAL_IDLE_POS);
                garden.phase = GardenTouchPhase::FirstScaffoldSpawned;
                garden.note_visual_change(now);
            }
            GardenTouchPhase::FirstScaffoldSpawned => {
                self.dragging_hand = Some(hand_idx);
                self.drag_start_world = anchor;
                self.drag_grab_offset = grab_offset;
                self.drag_moved = false;
                self.drag_origin_phase = GardenTouchPhase::FirstScaffoldSpawned;
                garden.dragging = true;
                garden.drag_moved = false;
                garden.drag_origin_phase = GardenTouchPhase::FirstScaffoldSpawned;
                garden.drag_world_pos = Some(CRYSTAL_IDLE_POS);
                garden.note_visual_change(now);
            }
            GardenTouchPhase::BridgeBuilding { .. } | GardenTouchPhase::BridgeComplete => {
                self.clear_drag_state();
                garden.pressed = false;
                let _ = garden.reset_to_idle(now);
            }
        }
    }

    fn cancel_drag(&mut self, garden: &mut GardenInteractionState, now: Instant) {
        let moved = self.drag_moved;
        let origin = self.drag_origin_phase;
        self.clear_drag_state();
        garden.clear_drag_fields();
        garden.pressed = false;
        garden.hovered = false;
        garden.pedestal_hovered = false;
        if moved {
            garden.phase = origin;
        }
        garden.note_visual_change(now);
    }

    fn clear_drag_state(&mut self) {
        self.dragging_hand = None;
        self.drag_start_world = CRYSTAL_IDLE_POS;
        self.drag_grab_offset = [0.0, 0.0];
        self.drag_moved = false;
        self.drag_origin_phase = GardenTouchPhase::Idle;
    }
}

fn clamp_crystal_xz(p: [f32; 3]) -> [f32; 3] {
    [p[0].clamp(-2.2, 2.2), CRYSTAL_DRAG_Y, p[2].clamp(-1.8, 1.2)]
}

fn project_drag_point_garden_space(ray_origin: Vec3, ray_dir: Vec3) -> [f32; 3] {
    if let Some(p) =
        project_ray_to_crystal_plane_garden_space(ray_origin, ray_dir, XR_GARDEN_MAX_RAY_DISTANCE)
    {
        return p;
    }
    let dist = (Vec3::from_array(CRYSTAL_IDLE_POS) - ray_origin)
        .length()
        .clamp(0.25, XR_GARDEN_MAX_RAY_DISTANCE);
    let p = ray_origin + ray_dir * dist;
    clamp_crystal_xz([p.x, CRYSTAL_DRAG_Y, p.z])
}

fn hand_garden_ray(hand: XrGardenHandInput) -> Option<(Vec3, Vec3)> {
    let (pos, orient) = hand.aim_pose?;
    if !pos.is_finite() || !orient.is_finite() {
        return None;
    }
    let dir = (orient * Vec3::NEG_Z).normalize_or_zero();
    if !dir.is_finite() || dir.length_squared() <= 1e-8 {
        return None;
    }
    Some((stage_point_to_garden(pos), dir))
}
