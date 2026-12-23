//! Desktop mouse-look, cursor capture/warp, aim picking, and laser beam assembly.
//!
//! Guarantees: maintains Confined/Locked cursor grab, single-source look delta application
//! (DeviceEvent vs CursorMoved fallback), aim highlight picking, and Desktop laser draw resolution.
//! Non-guarantees: Grab scale commits (see `grab_scale.rs`) or wgpu rendering.

use winit::dpi::PhysicalPosition;
use winit::keyboard::KeyCode;
use winit::window::{Cursor, CursorGrabMode, Window};

use crate::scene::{desktop_display_eye, CameraLook, EntityPose};
use crate::surface::xr::wgpu_overlays::LaserBeamDraw;
use crate::world_hit::{desktop_look_ray, pick_grabbable_desktop};

use crate::surface::desktop::grab_laser::{
    apply_desktop_grab_mouse_rotate, dash_requires_look_release, desktop_grab_world_aim,
    desktop_world_grab_button_held, resolve_desktop_laser_draw, resolve_garden_desktop_laser_draw,
    DesktopLaserInput, GardenDesktopLaserInput,
};
use crate::surface::desktop::{App, LOOK_SENSITIVITY, PITCH_LIMIT};

impl App {
    pub(in crate::surface::desktop) fn is_grab_rotate_mode(&self) -> bool {
        self.held_grab.is_some()
            && self.keys_down.contains(&KeyCode::KeyE)
            && self.look_captured
            && !self.ui.state.open
            && !self.context_radial.open
    }

    pub(in crate::surface::desktop) fn apply_look_delta(&mut self, dx: f64, dy: f64) {
        if !self.owns_input() || self.ui.state.open {
            return;
        }
        // Context pointer comes from board ray in `tick_context_radial` (XR-aligned).
        // Look still updates so gaze-relative WASD (s-694) stays live while the menu is open (x00ce).
        if !self.look_captured {
            return;
        }
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        if self.garden_exploration_active() {
            self.garden_locomotion
                .apply_mouse_delta(dx, dy, LOOK_SENSITIVITY, PITCH_LIMIT);
            return;
        }
        if self.is_grab_rotate_mode() {
            let look = self.shared.look.lock().ok().map(|g| *g).unwrap_or_default();
            if let Some(held) = self.held_grab.as_mut() {
                held.world_rot = apply_desktop_grab_mouse_rotate(held.world_rot, look, dx, dy);
            }
            self.rebuild_intent();
            return;
        }
        if let Ok(mut look) = self.shared.look.lock() {
            *look = look.apply_mouse_delta(dx, dy, LOOK_SENSITIVITY, PITCH_LIMIT);
        }
    }

    pub(in crate::surface::desktop) fn apply_hidden_cursor(&self, window: &Window) {
        window.set_cursor_visible(false);
        if let Some(blank) = self.blank_cursor.as_ref() {
            window.set_cursor(Cursor::Custom(blank.clone()));
        }
    }

    pub(in crate::surface::desktop) fn apply_default_cursor(&self, window: &Window) {
        window.set_cursor(Cursor::Icon(winit::window::CursorIcon::Default));
        window.set_cursor_visible(true);
    }

    /// After look grab ends/fails: keep OS cursor hidden while Context is open.
    pub(in crate::surface::desktop) fn apply_cursor_after_look_release(&self, window: &Window) {
        if self.context_radial.open {
            self.apply_hidden_cursor(window);
        } else {
            self.apply_default_cursor(window);
        }
    }

    pub(in crate::surface::desktop) fn warp_cursor_center(&mut self, mark_skip: bool) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let size = window.inner_size();
        if size.width < 2 || size.height < 2 {
            return;
        }
        let cx = size.width as f64 * 0.5;
        let cy = size.height as f64 * 0.5;
        if window
            .set_cursor_position(PhysicalPosition::new(cx, cy))
            .is_ok()
        {
            if mark_skip {
                self.skip_cursor_warp = true;
            }
            self.last_cursor = Some((cx, cy));
            self.cursor = (cx, cy);
        }
    }

    /// Esc open and programmatic Dash open (`Host connection lost`, enter modal, …)
    /// share this path so OS cursor UV can hit Leave / Join (#364).
    pub(in crate::surface::desktop) fn release_look_for_dash(&mut self) {
        self.cancel_garden_laser_grab();
        self.set_look_capture(false);
        self.clear_grab_attach(true);
        self.grab_down = false;
        self.ui.clear_pointer();
    }

    /// Re-assert hide + soft-confine. WSL Confined often reports Ok but still leaks.
    pub(in crate::surface::desktop) fn maintain_look_capture(&mut self) {
        // Host lost / enter modal set `open` without Esc — release like Esc (#364).
        if dash_requires_look_release(self.ui.state.open, self.look_captured) {
            self.release_look_for_dash();
        }
        if self.ui.state.open {
            return;
        }
        // Context open without look-capture: keep OS cursor hidden (board crosshair only).
        if self.context_radial.open && !self.look_captured {
            if let Some(window) = self.window.as_ref() {
                self.apply_hidden_cursor(window);
            }
            return;
        }
        if !self.look_captured {
            return;
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        let _ = window
            .set_cursor_grab(CursorGrabMode::Confined)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::Locked));
        self.apply_hidden_cursor(&window);
        // Warping while Context is open flings the radial pointer (leave-close / aim jump).
        if self.context_radial.open {
            return;
        }
        // Pull back only if drifted; avoid perpetual skip_cursor_warp (kills look).
        let size = window.inner_size();
        let cx = size.width as f64 * 0.5;
        let cy = size.height as f64 * 0.5;
        let (x, y) = self.cursor;
        let dist_sq = (x - cx) * (x - cx) + (y - cy) * (y - cy);
        if dist_sq > 36.0 {
            self.warp_cursor_center(true);
        }
    }

    pub(in crate::surface::desktop) fn set_look_capture(&mut self, capture: bool) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if capture {
            // Confined first: keeps CursorMoved on Linux/WSL. Locked often swallows motion
            // without DeviceEvent::MouseMotion (look appears frozen after "capture on").
            let mode = match window.set_cursor_grab(CursorGrabMode::Confined) {
                Ok(()) => CursorGrabMode::Confined,
                Err(err) => {
                    log::warn!("cursor Confined failed ({err}); trying Locked");
                    match window.set_cursor_grab(CursorGrabMode::Locked) {
                        Ok(()) => CursorGrabMode::Locked,
                        Err(err2) => {
                            log::warn!("cursor Locked failed: {err2}");
                            self.look_captured = false;
                            self.apply_cursor_after_look_release(&window);
                            return;
                        }
                    }
                }
            };
            self.apply_hidden_cursor(&window);
            self.look_captured = true;
            if self.garden_exploration_active() {
                // Clear any uncaptured 2D hover or keyboard focus so it cannot linger under look-capture.
                self.garden.clear_transient();
            }
            self.device_look_active = false;
            self.pending_cursor_look = (0.0, 0.0);
            self.skip_cursor_warp = false;
            self.warp_cursor_center(true);
            log::info!(
                "mouse look capture on ({mode:?}); aim at a box then hold RMB to Grab (wheel: distance, Shift+wheel: scale, Ctrl+wheel: self scale, E+mouse: rotate)"
            );
        } else if self.look_captured {
            self.cancel_garden_laser_grab();
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            self.apply_cursor_after_look_release(&window);
            self.look_captured = false;
            self.device_look_active = false;
            self.pending_cursor_look = (0.0, 0.0);
            self.skip_cursor_warp = false;
            self.last_cursor = None;
            log::info!("mouse look capture off");
        }
    }

    pub(in crate::surface::desktop) fn grab_button_held(&self) -> bool {
        desktop_world_grab_button_held(
            self.grab_down,
            self.lens.is_visible() && self.lens.gizmo.captures_pointer(),
        )
    }

    /// Returns `(highlight_entity, world_hit_distance)` in a single grabbable-box pass.
    pub(in crate::surface::desktop) fn aim_highlight_and_hit(&self) -> (Option<u32>, Option<f32>) {
        if self.garden_exploration_active() {
            return (None, None);
        }
        if let Some(g) = self.held_grab {
            return (Some(g.entity_id), None);
        }
        if !self.look_captured || self.ui.state.open {
            return (None, None);
        }
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let (boxes, defs) = self.grabbable_boxes();
        match pick_grabbable_desktop(ray, &boxes, &defs) {
            Some(hit) => (Some(hit.entity_id), Some(hit.t)),
            None => (None, None),
        }
    }

    /// Computes the Desktop 3D laser beam + tip cursor when `show_lasers_in_desktop_mode` is on (#556).
    pub(in crate::surface::desktop) fn desktop_laser_draw(
        &self,
        world_hit_entity: Option<u32>,
        world_hit_t: Option<f32>,
    ) -> Option<LaserBeamDraw> {
        if self.garden_exploration_active() {
            let (origin, dir) = self.garden_locomotion.look_ray();
            return resolve_garden_desktop_laser_draw(GardenDesktopLaserInput {
                show_in_desktop: self.ui.state.laser.show_lasers_in_desktop_mode,
                laser_grab_allowed: self.garden_input_gate().allows_laser_grab(),
                look_ray: crate::world_hit::Ray { origin, dir },
                feedback: self.garden_laser_feedback,
            });
        }
        let (eye, look) = self.eye_and_look();
        let look_ray = desktop_look_ray(eye, look);
        let context_board = if self.context_radial.open {
            self.context_board
        } else {
            None
        };
        let context_ray = context_board.map(|_| self.context_aim_ray().unwrap_or(look_ray));
        let held_aim = self
            .held_grab
            .map(|held| glam::Vec3::from_array(desktop_grab_world_aim(eye, look, held.look_local)));
        let spatial_lens_hit = if self.lens.is_visible() {
            self.lens.hit_t().map(|t| {
                let smooth_dir = self.lens.smoothed_dir();
                let dir = if smooth_dir.length_squared() > 1e-6 {
                    smooth_dir
                } else {
                    look_ray.dir
                };
                (dir, t, self.lens.cursor_kind())
            })
        } else {
            None
        };
        let world_hit_peer_locked =
            world_hit_entity.is_some_and(|eid| self.shared.is_peer_soft_leased(eid));
        resolve_desktop_laser_draw(DesktopLaserInput {
            show_in_desktop: self.ui.state.laser.show_lasers_in_desktop_mode,
            owns_input: self.owns_input(),
            dash_open: self.ui.state.open,
            look_captured: self.look_captured,
            spatial_lens_visible: self.lens.is_visible(),
            context_open: self.context_radial.open,
            context_hover: self.context_radial.hover.is_some(),
            context_board,
            context_ray,
            held_aim,
            holding_ref_grab: self.lens.is_holding_ref(),
            spatial_lens_hit,
            world_ui_hit: self.world_ui_hit.map(|h| (h.t, h.cursor_kind())),
            world_hit_t,
            world_hit_peer_locked,
            look_ray,
        })
    }

    pub(in crate::surface::desktop) fn on_cursor_moved_look(&mut self, x: f64, y: f64) {
        if !self.look_captured || self.ui.state.open || self.device_look_active {
            self.cursor = (x, y);
            return;
        }
        if self.skip_cursor_warp {
            self.skip_cursor_warp = false;
            self.last_cursor = Some((x, y));
            self.cursor = (x, y);
            return;
        }
        // Accumulate only — DeviceEvent wins; batch-end flush in `about_to_wait` (#327).
        if let Some((lx, ly)) = self.last_cursor {
            let dx = x - lx;
            let dy = y - ly;
            if dx.abs() > 0.5 || dy.abs() > 0.5 {
                self.hud_help.note_activity(std::time::Instant::now());
            }
            self.pending_cursor_look.0 += dx;
            self.pending_cursor_look.1 += dy;
        }
        self.last_cursor = Some((x, y));
        self.cursor = (x, y);
        self.warp_cursor_center(true);
    }

    /// Apply accumulated CursorMoved at batch end when DeviceEvent has not claimed look (#327).
    /// Call only from `about_to_wait` — flushing mid-Redraw can race `CursorMoved → flush → Device`.
    pub(in crate::surface::desktop) fn flush_pending_cursor_look(&mut self) {
        let pending = std::mem::replace(&mut self.pending_cursor_look, (0.0, 0.0));
        // Device owns look for this capture → discard pending (applied live on MouseMotion).
        if !self.look_captured || self.device_look_active {
            return;
        }
        #[cfg(feature = "xr-emulator")]
        if self.forward_emu_input() {
            if let Some(emu) = self.emu.as_ref() {
                if let Ok(mut input) = emu.input.lock() {
                    input.on_mouse_delta(pending.0, pending.1);
                }
            }
            return;
        }
        self.apply_look_delta(pending.0, pending.1);
    }

    pub(in crate::surface::desktop) fn eye_and_look(&self) -> (EntityPose, CameraLook) {
        // Display snap (x0092): Redraw path uses begin_display_frame cache; mid-frame
        // rebuild_intent reuses that cache (or ensure freeze if cache was cleared).
        // s-699: feet-pivot display eye for Grab/look/Lens. s-700: render camera may
        // offset via DesktopPov; this helper stays on the first-person anchor.
        let eye = desktop_display_eye(
            self.shared.user_root_pose(),
            self.shared.user_scale_uniform(),
        );
        let look = self.shared.look.lock().ok().map(|g| *g).unwrap_or_default();
        (eye, look)
    }

    pub(in crate::surface::desktop) fn grabbable_boxes(
        &self,
    ) -> (
        Vec<(u32, EntityPose)>,
        std::sync::Arc<crate::scene::BoxDefs>,
    ) {
        // Display TRS (epoch α twin) so OBB matches mesh/box draw (x0091).
        self.shared.grabbable_display_poses()
    }
}
