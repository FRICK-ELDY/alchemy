//! Desktop pointer & keyboard arbitration for the client-local onboarding garden (s-982 / s-983).
//!
//! Guarantees:
//! - Constructs [`GardenInputGate`] and [`GardenInteractiveRegion`] from the exact same session,
//!   Welcome layout, modal, text-input/IME, and warning state as rendering.
//! - Advances sequential bridge steps per frame (`tick`) and clears transient drags on focus loss,
//!   cursor leave, resize, Dash clicks, or successful boot restore.
//! - Ensures Dash widgets, modals, text inputs, IME, and connection warnings always win over
//!   garden crystal input, and that garden clicks never trigger connection, look-capture, or
//!   shared scene edits.
//!
//! Non-guarantees:
//! - XR two-hand garden interaction (s-995).

use std::time::Instant;

use winit::keyboard::KeyCode;

use crate::gateway_scene::{
    garden_focus_ndc_offset, GardenCameraSpec, GardenFrameInput, GardenHandoffEffect,
    GardenHandoffEvent, GardenInputGate, GardenInteractiveRegion, GardenKey, GardenKeyOutcome,
    GardenLaserFeedback, GardenMoveKeys, GardenPointerOutcome, GardenQualityPrefs,
    GardenVisibilityInput,
};
use crate::surface::desktop::App;

impl App {
    /// True when the local onboarding garden is actively visible and Dash is closed,
    /// enabling client-local first-person walking and mouse look (s-1027).
    pub(in crate::surface::desktop) fn garden_exploration_active(&self) -> bool {
        let visibility = self.garden_visibility_input();
        self.garden_handoff.allows_render(visibility) && !self.ui.state.open
    }

    /// Advance client-local first-person garden walking when Dash is closed (s-1027).
    pub(in crate::surface::desktop) fn tick_garden_locomotion(&mut self, now: Instant) {
        if !self.garden_exploration_active()
            || !self.owns_input()
            || self.ui.accepts_text_input()
            || self.lens.is_editing_text()
        {
            self.garden_locomotion.pause_clock();
            return;
        }
        let sprint = self.keys_down.contains(&KeyCode::ShiftLeft)
            || self.keys_down.contains(&KeyCode::ShiftRight)
            || self.modifiers.shift_key();
        let keys = GardenMoveKeys {
            forward: self.keys_down.contains(&KeyCode::KeyW),
            back: self.keys_down.contains(&KeyCode::KeyS),
            left: self.keys_down.contains(&KeyCode::KeyA),
            right: self.keys_down.contains(&KeyCode::KeyD),
        };
        let visible_scaffolds = self.garden.phase().visible_scaffolds();
        let _ = self
            .garden_locomotion
            .step(now, keys, sprint, visible_scaffolds);
    }

    /// Apply GPU, locomotion, look-capture, and scenery staging side effects produced by
    /// [`crate::gateway_scene::GardenHandoffController`].
    pub(in crate::surface::desktop) fn apply_garden_handoff_effect(
        &mut self,
        effect: GardenHandoffEffect,
    ) {
        if should_release_garden_look_on_handoff(effect) {
            self.cancel_garden_laser_grab();
            self.set_look_capture(false);
            self.keys_down.clear();
        }
        if effect.shutdown_gpu || effect.release_gpu_transient {
            self.garden_laser_grab.clear_state_only();
            self.garden_laser_feedback = GardenLaserFeedback::OpenAir;
            self.garden_locomotion.reset();
            self.garden_scenery.on_handoff_clear();
        }
        if let Some(gpu) = self.gpu.as_mut() {
            if effect.shutdown_gpu {
                gpu.gateway_scene.shutdown();
            } else if effect.release_gpu_transient {
                gpu.gateway_scene.release_transient_resources();
            }
        }
    }

    /// Apply an explicit lifecycle handoff event to the unified garden controller (s-984 / s-1027).
    pub(in crate::surface::desktop) fn apply_garden_handoff(&mut self, event: GardenHandoffEvent) {
        let effect = self.garden_handoff.apply_event(event, &mut self.garden);
        self.apply_garden_handoff_effect(effect);
    }

    /// Reconcile the unified garden lifecycle controller with current session visibility flags (s-984 / s-1027).
    pub(in crate::surface::desktop) fn sync_garden_handoff(&mut self) {
        let visibility = self.garden_visibility_input();
        let effect = self
            .garden_handoff
            .sync_from_visibility(visibility, &mut self.garden);
        self.apply_garden_handoff_effect(effect);
    }

    /// Current local garden visibility flags (shared between rendering and input arbitration).
    pub(in crate::surface::desktop) fn garden_visibility_input(&self) -> GardenVisibilityInput {
        let in_room = !self.session_async.leave_in_flight
            && (self.ui.state.room.worlds_in_room
                || self.shared.auth.lock().ok().is_some_and(|g| g.is_joined()));
        GardenVisibilityInput {
            session_enter_active: self.ui.state.room.session_enter_active,
            in_room,
            pending_room_bind: self.pending_room_bind.is_some()
                || self.session_async.bind_in_flight
                || self.session_async.rejoin_in_flight,
        }
    }

    /// Build the strict priority gate deciding whether garden crystal interaction is allowed.
    pub(in crate::surface::desktop) fn garden_input_gate(&self) -> GardenInputGate {
        let visibility = self.garden_visibility_input();
        let garden_visible = self.garden_handoff.allows_input(visibility);
        let renderer_ready = self
            .gpu
            .as_ref()
            .is_some_and(|gpu| gpu.gateway_scene.is_ready());
        let welcome_active = self.ui.state.open && self.ui.state.step1_shows_welcome();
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

        GardenInputGate {
            garden_visible,
            renderer_ready,
            owns_input: self.owns_input(),
            dash_open: self.ui.state.open,
            welcome_active,
            modal_active,
            text_input_active,
            warning_active,
            context_radial_open: self.context_radial.open,
            look_captured: self.look_captured,
        }
    }

    /// Compute the dedicated logical dp garden region and matching NDC focus offset.
    pub(super) fn garden_interactive_region(&self) -> Option<GardenInteractiveRegion> {
        if self.viewport.is_suspended() || self.viewport.has_pending_update() {
            return None;
        }
        let vp = self.viewport.active();
        if vp.canvas_w <= 1.0 || vp.canvas_h <= 1.0 {
            return None;
        }
        if self.ui.state.open {
            if !self.ui.state.step1_shows_welcome() {
                return None;
            }
            let g = crate::system_ui::welcome_layout_rects(vp.canvas_w, vp.canvas_h).garden;
            let rect = [g.x, g.y, g.w, g.h];
            let focus_ndc_offset = garden_focus_ndc_offset(vp.canvas_w, vp.canvas_h, Some(rect));
            Some(GardenInteractiveRegion {
                canvas_w: vp.canvas_w,
                canvas_h: vp.canvas_h,
                rect,
                camera: GardenCameraSpec::Overview { focus_ndc_offset },
            })
        } else {
            Some(GardenInteractiveRegion {
                canvas_w: vp.canvas_w,
                canvas_h: vp.canvas_h,
                rect: [0.0, 0.0, vp.canvas_w, vp.canvas_h],
                camera: self.garden_locomotion.camera_spec(),
            })
        }
    }

    /// Current display preferences governing optional garden scenery (s-985).
    pub(super) fn garden_quality_prefs(&self) -> GardenQualityPrefs {
        GardenQualityPrefs {
            lightweight_display: self.ui.state.lightweight_display,
            reduced_motion: self.ui.state.reduced_motion
                || crate::surface::desktop::run::env_reduced_motion_enabled(),
        }
    }

    /// Build [`GardenFrameInput`] for `DesktopGpu::render`, keeping camera framing identical
    /// to [`Self::garden_interactive_region`].
    pub(super) fn build_garden_frame_input(&mut self, now: Instant) -> (GardenFrameInput, bool) {
        self.sync_garden_handoff();
        let visibility = self.garden_visibility_input();
        let gate = self.garden_input_gate();
        if !gate.garden_visible {
            self.garden.reset_all();
            self.garden_laser_grab.clear_state_only();
            self.garden_laser_feedback = GardenLaserFeedback::OpenAir;
        } else if !gate.allows_any_interaction() {
            self.garden_laser_grab.cancel(&mut self.garden, now);
            self.garden_laser_feedback = GardenLaserFeedback::OpenAir;
            self.garden.clear_transient();
        } else {
            let _ = self.garden.tick(now);
            if gate.allows_laser_grab() {
                let (origin, dir) = self.garden_locomotion.look_ray();
                self.garden_laser_feedback =
                    self.garden_laser_grab
                        .update_aim(true, origin, dir, &mut self.garden, now);
            } else {
                self.garden_laser_grab.cancel(&mut self.garden, now);
                self.garden_laser_feedback = GardenLaserFeedback::OpenAir;
            }
        }
        let camera = self
            .garden_interactive_region()
            .map(|r| r.camera)
            .unwrap_or_else(|| {
                if self.ui.state.open {
                    GardenCameraSpec::Overview {
                        focus_ndc_offset: [0.0, 0.0],
                    }
                } else {
                    self.garden_locomotion.camera_spec()
                }
            });
        let input = GardenFrameInput {
            phase: self.garden_handoff.phase(),
            generation: self.garden_handoff.generation(),
            visibility,
            camera,
            visual: self.garden.visual_state(),
        };
        (input, gate.allows_any_interaction())
    }

    /// Cancel any active first-person garden laser grab without disturbing Welcome 2D pointer drags (s-1034).
    pub(in crate::surface::desktop) fn cancel_garden_laser_grab(&mut self) {
        self.garden_laser_grab
            .cancel(&mut self.garden, Instant::now());
        self.garden_laser_feedback = GardenLaserFeedback::OpenAir;
    }

    /// Route Desktop RMB press/release to the client-local first-person garden laser grab (s-1034).
    pub(super) fn handle_garden_mouse_right(&mut self, pressed: bool) {
        let gate = self.garden_input_gate();
        let (origin, dir) = self.garden_locomotion.look_ray();
        let _ = self.garden_laser_grab.on_right_button(
            gate.allows_laser_grab(),
            origin,
            dir,
            pressed,
            &mut self.garden,
            Instant::now(),
        );
    }

    /// Adjust the held garden crystal distance with mouse wheel while laser-grabbing (s-1034).
    pub(super) fn handle_garden_mouse_wheel(&mut self, scroll_steps: f32) {
        if self.garden_input_gate().allows_laser_grab() && self.garden_laser_grab.is_grabbing() {
            let _ = self.garden_laser_grab.adjust_distance(scroll_steps);
        }
    }

    /// Update crystal hover state from Desktop cursor movement (respecting Dash widget hit priority).
    pub(super) fn update_garden_pointer_hover(&mut self, px: f32, py: f32, dash_hit: bool) {
        let gate = self.garden_input_gate();
        let region = self.garden_interactive_region();
        self.garden
            .on_pointer_move(gate, region, [px, py], dash_hit, Instant::now());
    }

    /// Try to consume a Desktop primary mouse press/release on the garden crystal.
    ///
    /// Returns `true` when consumed by the crystal so caller skips connection, look-capture,
    /// and shared scene edit paths.
    pub(super) fn try_handle_garden_mouse_left(
        &mut self,
        px: f32,
        py: f32,
        pressed: bool,
        dash_hit: bool,
    ) -> bool {
        let gate = self.garden_input_gate();
        let region = self.garden_interactive_region();
        matches!(
            self.garden.on_pointer_button(
                gate,
                region,
                [px, py],
                pressed,
                dash_hit,
                Instant::now()
            ),
            GardenPointerOutcome::Consumed { .. }
        )
    }

    /// Try to consume a Desktop keyboard key for the focused garden crystal (`Tab` / `Enter` /
    /// `Space` / `R` / `Backspace`).
    ///
    /// Returns `true` when consumed by the garden so caller skips Dash form submit / connect.
    pub(super) fn try_handle_garden_key(
        &mut self,
        code: KeyCode,
        pressed: bool,
        repeat: bool,
        is_synthetic: bool,
        shortcut_chord: bool,
    ) -> bool {
        let alt_held = self.modifiers.alt_key()
            || self.keys_down.contains(&KeyCode::AltLeft)
            || self.keys_down.contains(&KeyCode::AltRight);
        if !pressed || repeat || is_synthetic || shortcut_chord || alt_held {
            return false;
        }
        let garden_key = match code {
            KeyCode::Tab => GardenKey::FocusToggle,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => GardenKey::Activate,
            KeyCode::KeyR | KeyCode::Backspace => GardenKey::Reset,
            _ => return false,
        };
        let gate = self.garden_input_gate();
        matches!(
            self.garden
                .on_keyboard_action(gate, garden_key, Instant::now()),
            GardenKeyOutcome::Consumed { .. }
        )
    }
}

/// Pure transition guard deciding when a garden lifecycle handoff boundary must release Desktop
/// look-capture and held movement keys so capture/keys never leak across Join/Host, Leave, Logout,
/// operator switch, or shutdown transitions (s-1027).
#[inline]
pub(super) const fn should_release_garden_look_on_handoff(effect: GardenHandoffEffect) -> bool {
    effect.release_gpu_transient || effect.shutdown_gpu
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway_scene::{GardenHandoffController, GardenInteractionState};

    #[test]
    fn handoff_boundaries_release_look_capture_while_steady_state_ticks_do_not() {
        let mut controller = GardenHandoffController::new();
        let mut garden = GardenInteractionState::default();
        let pre_room = GardenVisibilityInput {
            session_enter_active: false,
            in_room: false,
            pending_room_bind: false,
        };
        let in_room = GardenVisibilityInput {
            session_enter_active: false,
            in_room: true,
            pending_room_bind: false,
        };

        // Steady-state Active visibility sync must not disturb look-capture.
        let steady_active = controller.sync_from_visibility(pre_room, &mut garden);
        assert!(!should_release_garden_look_on_handoff(steady_active));

        // Active -> Entering (Join/Host): must release look-capture and held keys.
        let enter_eff = controller.apply_event(GardenHandoffEvent::EnterStarted, &mut garden);
        assert!(should_release_garden_look_on_handoff(enter_eff));

        // Entering -> InRoom: boundary clears transient state cleanly.
        let live_eff = controller.apply_event(GardenHandoffEvent::RoomLive, &mut garden);
        assert!(should_release_garden_look_on_handoff(live_eff));

        // Steady-state InRoom visibility sync must NOT disturb shared-world look-capture.
        let steady_room = controller.sync_from_visibility(in_room, &mut garden);
        assert!(!should_release_garden_look_on_handoff(steady_room));

        // InRoom -> Active (Leave): releases any residual world look-capture / keys before garden resumes.
        let leave_eff = controller.apply_event(GardenHandoffEvent::RoomLeft, &mut garden);
        assert!(should_release_garden_look_on_handoff(leave_eff));

        // Active -> Active (Logout / operator switch): releases look-capture and keys.
        let logout_eff =
            controller.apply_event(GardenHandoffEvent::LoggedOutOrSwitched, &mut garden);
        assert!(should_release_garden_look_on_handoff(logout_eff));

        // Active -> ShuttingDown: releases look-capture.
        let shut_eff = controller.apply_event(GardenHandoffEvent::Shutdown, &mut garden);
        assert!(should_release_garden_look_on_handoff(shut_eff));
    }

    #[test]
    fn garden_desktop_laser_draw_respects_gate_and_maps_feedback_cursors() {
        use crate::spatial_lens::LaserCursorKind;
        use crate::surface::desktop::grab_laser::{
            resolve_garden_desktop_laser_draw, GardenDesktopLaserInput,
        };
        use crate::world_hit::Ray;

        let look_ray = Ray {
            origin: glam::Vec3::new(0.0, 1.0, 1.15),
            dir: glam::Vec3::NEG_Z,
        };

        assert!(resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
            show_in_desktop: false,
            laser_grab_allowed: true,
            look_ray,
            feedback: GardenLaserFeedback::OpenAir,
        })
        .is_none());
        assert!(resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
            show_in_desktop: true,
            laser_grab_allowed: false,
            look_ray,
            feedback: GardenLaserFeedback::OpenAir,
        })
        .is_none());

        let open = match resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
            show_in_desktop: true,
            laser_grab_allowed: true,
            look_ray,
            feedback: GardenLaserFeedback::OpenAir,
        }) {
            Some(d) => d,
            None => panic!("expected open-air garden laser"),
        };
        assert_eq!(open.cursor, LaserCursorKind::Default);

        let hover_crystal = match resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
            show_in_desktop: true,
            laser_grab_allowed: true,
            look_ray,
            feedback: GardenLaserFeedback::HoverCrystal { hit_t: 1.5 },
        }) {
            Some(d) => d,
            None => panic!("expected crystal-hover garden laser"),
        };
        assert_eq!(hover_crystal.cursor, LaserCursorKind::Grab);

        let hover_pedestal = match resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
            show_in_desktop: true,
            laser_grab_allowed: true,
            look_ray,
            feedback: GardenLaserFeedback::HoverPedestal { hit_t: 1.4 },
        }) {
            Some(d) => d,
            None => panic!("expected pedestal-hover garden laser"),
        };
        assert_eq!(hover_pedestal.cursor, LaserCursorKind::Interaction);

        let crystal_pos = [0.0, 0.76, 0.05];
        let grabbing = match resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
            show_in_desktop: true,
            laser_grab_allowed: true,
            look_ray,
            feedback: GardenLaserFeedback::GrabbingCrystal { crystal_pos },
        }) {
            Some(d) => d,
            None => panic!("expected grabbing garden laser"),
        };
        assert_eq!(grabbing.cursor, LaserCursorKind::Grab);
        assert_eq!(grabbing.curve.target, crystal_pos);
    }
}
