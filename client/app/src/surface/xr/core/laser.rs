//! Per-session XR laser smoothing, UI stickiness, and active laser hand selection
//! (x00f5 / #556).
//!
//! Guarantees: smooths both hand aim poses without OpenXR types; tracks per-hand UI sticky
//! surface and empty-frame streak.
//! Non-guarantees: GPU laser beam rendering or world Grab math (see [`super::grab_scale`]).

use glam::{Mat4, Quat, Vec3};

use super::super::input::{aim_orient_from_smoothed_dir, freeze_context_board, pose_to_ray, Ray};
use crate::context_radial::HandSide;
use crate::spatial_lens::{HandLaserState, InteractionLaserConfig};

use super::{hand_index, LASER_EMPTY_SNAP_FRAMES};

/// Which UI board currently owns a hand's sticky target (#556 / s-868).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum UiStickySurface {
    #[default]
    None,
    Dash,
    Context,
    WorldUi(u32),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct UiStickyResult {
    pub(super) visual_uv: [f32; 2],
    pub(super) hit_uv: [f32; 2],
    pub(super) binding: u32,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum DashClickTarget {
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
    pub(super) empty_streak: u32,
}

impl XrLaserHands {
    pub fn clear_had(&mut self) {
        self.had_left = false;
        self.had_right = false;
    }

    pub(super) fn hand_state_mut(&mut self, hand: HandSide) -> &mut HandLaserState {
        match hand {
            HandSide::Left => &mut self.left,
            HandSide::Right => &mut self.right,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_ui_stickiness(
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

    pub(super) fn clear_ui_stickiness(&mut self, hand: HandSide) {
        let idx = hand_index(hand);
        self.sticky_surface[idx] = UiStickySurface::None;
        self.hand_state_mut(hand).clear_stickiness();
    }

    pub(super) fn clear_other_hand_ui_stickiness(&mut self, active: HandSide) {
        let other = match active {
            HandSide::Left => HandSide::Right,
            HandSide::Right => HandSide::Left,
        };
        self.clear_ui_stickiness(other);
    }

    pub(super) fn sync_ui_trigger(&mut self, hand: HandSide, trigger_analog: f32) {
        self.hand_state_mut(hand).sync_trigger(trigger_analog);
    }

    pub(super) fn is_ui_press_locked(&self, hand: HandSide) -> bool {
        match hand {
            HandSide::Left => self.left.is_press_locked(),
            HandSide::Right => self.right.is_press_locked(),
        }
    }

    pub(super) fn clear_all_ui_stickiness(&mut self) {
        self.clear_ui_stickiness(HandSide::Left);
        self.clear_ui_stickiness(HandSide::Right);
    }

    pub(super) fn clear_dash_ui_stickiness(&mut self) {
        for hand in [HandSide::Left, HandSide::Right] {
            if self.sticky_surface[hand_index(hand)] == UiStickySurface::Dash {
                self.clear_ui_stickiness(hand);
            }
        }
    }

    pub(super) fn clear_world_ui_stickiness(&mut self) {
        for hand in [HandSide::Left, HandSide::Right] {
            if matches!(
                self.sticky_surface[hand_index(hand)],
                UiStickySurface::WorldUi(_)
            ) {
                self.clear_ui_stickiness(hand);
            }
        }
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

    pub(super) fn snap_hand(&mut self, hand: HandSide, raw: (Vec3, Quat)) -> (Vec3, Quat) {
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

    pub(super) fn smooth_hand(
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
pub(super) fn snap_hand_aim(raw: (Vec3, Quat), state: &mut HandLaserState) -> (Vec3, Quat) {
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

pub(super) fn snap_and_freeze_context(
    laser: &mut XrLaserHands,
    hand: HandSide,
    raw: (Vec3, Quat),
    head_orient: Quat,
) -> ((Vec3, Quat), (Vec3, Quat)) {
    let snapped = laser.snap_hand(hand, raw);
    let (c, o) = freeze_context_board(snapped.0, snapped.1, head_orient);
    ((c, o), snapped)
}

pub(super) fn ray_to_world(stage_ray: Ray, floor_model: Mat4) -> Ray {
    let inv = floor_model.inverse();
    let origin = inv.transform_point3(stage_ray.origin);
    let dir = inv.transform_vector3(stage_ray.dir).normalize_or_zero();
    Ray { origin, dir }
}

/// Selects the **primary** interaction hand (Dash / Lens / hover / highlight).
///
/// Drawing can include a second hand via [`xr_laser_draw_hands`] when that hand's
/// Primary trigger meets `laser_show_primary_min` (right still wins for primary).
pub(super) fn select_laser_hand(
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
