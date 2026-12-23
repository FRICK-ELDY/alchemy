//! Per-frame OpenXR onboarding garden lifecycle, priority gating, and two-hand ray input (s-995).
//!
//! Guarantees:
//! - Reconciles [`GardenHandoffController`] with XR session visibility flags every frame and
//!   propagates `reduced_motion` / `lightweight_display` preferences.
//! - Blocks garden ray hits whenever Dash, Virtual Keyboard, Candidates, Context Radial, Spatial
//!   Lens, modals, text inputs/IME, or connection warnings take priority (zero click-through /
//!   grab-through Dash).
//! - Clears all held garden input on hotswitch yield/resume and room entry/leave/logout/shutdown
//!   so zero stuck presses or grabs survive ownership or lifecycle transitions.
//! - Never invokes shared-world Grab (`HeldGrabState`, `SharedState::intent`, `owned_prediction`,
//!   or `SceneStore`).
//!
//! Non-guarantees:
//! - GPU command submission or stereo eye encoding (see `wgpu_session/render.rs`).

use std::sync::OnceLock;
use std::time::Instant;

use glam::{Quat, Vec3};

fn env_reduced_motion_enabled() -> bool {
    static CACHED: OnceLock<bool> = OnceLock::new();
    *CACHED.get_or_init(|| {
        std::env::var("ALCHEMY_REDUCED_MOTION")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    })
}

use super::super::super::input::{pick_open_dash_ui_board, pose_to_ray};
use super::super::super::sample::XrInputSample;
use super::super::{XrFrameCore, GRAB_PRESS_THRESHOLD, PRIMARY_TRIGGER_THRESHOLD};
use crate::context_radial::HandSide;
use crate::gateway_scene::{
    GardenFrameInput, GardenHandoffEvent, GardenQualityPrefs, GardenVisibilityInput,
    XrGardenHandInput, XrGardenStepInput, XrGardenStepOutput,
};
use crate::scene::SharedState;

impl XrFrameCore {
    /// Current XR local garden visibility flags (shared between stereo draw and two-hand input).
    pub(in crate::surface::xr::core) fn garden_visibility_input(
        &self,
        shared: &SharedState,
    ) -> GardenVisibilityInput {
        let in_room = self.ui.state.room.worlds_in_room
            || shared.auth.lock().ok().is_some_and(|g| g.is_joined());
        GardenVisibilityInput {
            session_enter_active: self.ui.state.room.session_enter_active,
            in_room,
            pending_room_bind: false,
        }
    }

    /// Current display preferences governing optional XR garden scenery (s-985 / s-995).
    pub(in crate::surface::xr::core) fn garden_quality_prefs(&self) -> GardenQualityPrefs {
        GardenQualityPrefs {
            lightweight_display: self.ui.state.lightweight_display,
            reduced_motion: self.ui.state.reduced_motion || env_reduced_motion_enabled(),
        }
    }

    /// Apply an explicit garden lifecycle handoff event on XR session/auth/exit transitions.
    pub(in crate::surface::xr::core) fn apply_xr_garden_handoff(
        &mut self,
        event: GardenHandoffEvent,
    ) {
        let effect = self.garden_handoff.apply_event(event, &mut self.garden);
        if effect.release_gpu_transient || effect.shutdown_gpu {
            self.xr_garden_input.clear_all_inputs(&mut self.garden);
            self.garden_scenery.on_handoff_clear();
            self.garden_gpu_release_pending = true;
        }
        if effect.shutdown_gpu {
            self.garden_gpu_shutdown_pending = true;
        }
    }

    /// Step XR onboarding garden lifecycle, priority gates, and two-hand ray interaction.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::surface::xr::core) fn step_xr_garden(
        &mut self,
        input: &XrInputSample,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        resuming_from_yield: bool,
        shared: &SharedState,
        now: Instant,
    ) -> (XrGardenStepOutput, GardenFrameInput, bool) {
        let visibility = self.garden_visibility_input(shared);
        let sync_effect = self
            .garden_handoff
            .sync_from_visibility(visibility, &mut self.garden);
        if sync_effect.release_gpu_transient || sync_effect.shutdown_gpu {
            self.xr_garden_input.clear_all_inputs(&mut self.garden);
            self.garden_scenery.on_handoff_clear();
            self.garden_gpu_release_pending = true;
        }

        let prefs = self.garden_quality_prefs();
        self.garden.set_reduced_motion(prefs.reduced_motion, now);

        let garden_visible = self.garden_handoff.allows_input(visibility);
        let modal_active = self.ui.state.report.modal.is_some()
            || self.ui.state.gateway_prefs_open
            || self.ui.state.mic_mode_menu_open
            || self.ui.state.tos_reconsent_active()
            || self.ui.state.room.session_enter_active;
        let text_input_active = self.ui.accepts_text_input()
            || !self.ui.ime_preedit().is_empty()
            || self.lens.is_editing_text();
        let warning_active = matches!(
            self.ui.state.connection.home_affiliation,
            crate::api::auth::AffiliationState::OperatorMismatch { .. }
        ) || self.ui.state.cleartext_remote_warning().is_some();

        let gate_allows = garden_visible
            && !modal_active
            && !text_input_active
            && !warning_active
            && !self.context_radial.open
            && !self.lens.is_visible();

        if !garden_visible {
            self.garden.reset_all();
            self.xr_garden_input.clear_all_inputs(&mut self.garden);
        } else if gate_allows {
            let _ = self.garden.tick(now);
        }

        let is_blocked_by_dash = |pose: Option<(Vec3, Quat)>| -> bool {
            if !self.ui.state.open {
                return false;
            }
            let Some((pos, orient)) = pose else {
                return false;
            };
            let ray = pose_to_ray(pos, orient);
            pick_open_dash_ui_board(
                head_pos,
                head_orient,
                ray,
                self.dash_viewport,
                self.ui.keyboard.visible,
                self.ui.candidates.visible,
            )
            .is_some()
        };

        let left_select = input.select && laser_hand == Some(HandSide::Left);
        let right_select = input.select && laser_hand == Some(HandSide::Right);
        let hands = [
            XrGardenHandInput {
                aim_pose: smooth_left,
                trigger_down: input.trigger[0] >= PRIMARY_TRIGGER_THRESHOLD || left_select,
                grip_down: input.grab[0] >= GRAB_PRESS_THRESHOLD,
                blocked_by_ui: is_blocked_by_dash(smooth_left),
            },
            XrGardenHandInput {
                aim_pose: smooth_right,
                trigger_down: input.trigger[1] >= PRIMARY_TRIGGER_THRESHOLD || right_select,
                grip_down: input.grab[1] >= GRAB_PRESS_THRESHOLD,
                blocked_by_ui: is_blocked_by_dash(smooth_right),
            },
        ];

        let out = self.xr_garden_input.step(
            &mut self.garden,
            XrGardenStepInput {
                hands,
                gate_allows,
                resuming_from_yield,
                now,
            },
        );

        let garden_renders = self.garden_handoff.allows_render(visibility);
        let frame_input = GardenFrameInput {
            phase: self.garden_handoff.phase(),
            generation: self.garden_handoff.generation(),
            visibility,
            camera: crate::gateway_scene::GardenCameraSpec::Overview {
                focus_ndc_offset: [0.0, 0.0],
            },
            visual: self.garden.visual_state(),
        };
        (out, frame_input, garden_renders)
    }

    /// Take pending GPU transient-release / shutdown flags requested by garden handoff transitions.
    pub fn take_garden_gpu_ops(&mut self) -> (bool, bool) {
        let release = std::mem::take(&mut self.garden_gpu_release_pending);
        let shutdown = std::mem::take(&mut self.garden_gpu_shutdown_pending);
        (release, shutdown)
    }

    /// Snapshot of XR garden interaction state for unit/integration tests.
    #[cfg(test)]
    pub fn garden_state(&self) -> &crate::gateway_scene::GardenInteractionState {
        &self.garden
    }

    /// Mutable reference to XR garden scenery controller for budget downgrade tests.
    #[cfg(test)]
    pub fn garden_scenery_mut(&mut self) -> &mut crate::gateway_scene::GardenSceneryController {
        &mut self.garden_scenery
    }

    /// Hand currently dragging the XR garden crystal (`None` when idle).
    #[cfg(test)]
    pub fn garden_dragging_hand(&self) -> Option<HandSide> {
        match self.xr_garden_input.dragging_hand() {
            Some(0) => Some(HandSide::Left),
            Some(1) => Some(HandSide::Right),
            _ => None,
        }
    }
}
